//! Holds a window's place on the desktop while its app is open on the phone.
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::system_dialog;
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration};
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button, enz_disabled_button};
use enzui_widgets::icon::enz_icon;
use enzui_widgets::text::{TextSize, enz_text};
use iced::widget::{column, container, image, responsive, stack};
use iced::{
    Alignment, Color, ContentFit, Element, Length, Size, Subscription, Task, Theme, window,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::Mutex;

const FADE: Duration = Duration::from_millis(200);
/// How strongly the mode's background covers the blurred picture.
const COVER: f32 = 0.72;
/// The blurred picture is this much smaller than the window; scaling it up smooths it further.
const BLUR_SCALE: u32 = 6;
const BLUR_SIGMA: f32 = 4.0;
const SPACING: f32 = 12.0;
const ICON: f32 = 32.0;
const MARGIN: f32 = 16.0;

#[derive(Clone)]
struct Target {
    socket: PathBuf,
    token: String,
    pid: i32,
    background: u32,
}
#[derive(Debug)]
struct Connection {
    stream: Option<BufReader<UnixStream>>,
}
/// The window's last picture, as it was and blurred.
#[derive(Debug, Clone)]
struct Picture {
    sharp: image::Handle,
    blurred: image::Handle,
}
#[derive(Debug, Clone)]
struct Prepared {
    connection: Arc<Mutex<Connection>>,
    picture: Picture,
    app: String,
    width: f32,
    height: f32,
}

#[derive(Debug, Clone)]
enum Message {
    Prepared(Result<Prepared, String>),
    Uploaded(Vec<image::Allocation>),
    Tick,
    Frame(Instant),
    Restore,
    Status(Result<Value, String>),
    Window(window::Id, window::Event),
    Theme(Box<ThemeEvent>),
    Abandoned,
}

/// The change from the sharp picture to the covered one.
#[derive(Clone, Copy, PartialEq)]
enum Fade {
    Waiting,
    Running(Option<Instant>, f32),
    Done,
}

/// What fits in a window of some height, from the button up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Room {
    Button,
    Text,
    Icon,
}

impl Room {
    fn for_size(size: Size, text_scale: f32) -> Self {
        if size.width < 220.0 * text_scale || size.height < 104.0 * text_scale {
            Self::Button
        } else if size.height < 168.0 * text_scale {
            Self::Text
        } else {
            Self::Icon
        }
    }
}

struct Placeholder {
    themes: ThemeIntegration,
    prepared: Option<Prepared>,
    window: Option<window::Id>,
    uploaded: Vec<image::Allocation>,
    /// A frame with both pictures has been drawn.
    shown: bool,
    fade: Fade,
    busy: bool,
    restoring: bool,
    /// The app is back below this window, which the compositor fades out and closes.
    returned: bool,
}

impl Connection {
    async fn request(&mut self, request: Value) -> Result<Value, String> {
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            let stream = self
                .stream
                .as_mut()
                .ok_or_else(|| tr("shell-control-connection-is-closed"))?;
            let mut encoded =
                serde_json::to_vec(&request).map_err(|_| tr("shell-invalid-request"))?;
            encoded.push(b'\n');
            stream
                .get_mut()
                .write_all(&encoded)
                .await
                .map_err(|_| tr("shell-control-write-failed"))?;
            let mut line = Vec::new();
            loop {
                let buffer = stream
                    .fill_buf()
                    .await
                    .map_err(|_| tr("shell-control-read-failed"))?;
                if buffer.is_empty() {
                    return Err(tr("shell-desktop-controller-closed").to_owned());
                }
                let end = buffer.iter().position(|byte| *byte == b'\n');
                let length = end.map_or(buffer.len(), |offset| offset + 1);
                if line.len() + length > 16_384 {
                    return Err(tr("shell-control-reply-exceeds-bound").into());
                }
                line.extend_from_slice(&buffer[..length]);
                stream.consume(length);
                if end.is_some() {
                    break;
                }
            }
            let reply: Value =
                serde_json::from_slice(&line).map_err(|_| tr("shell-invalid-control-reply"))?;
            if reply.get("ok").and_then(Value::as_bool) != Some(true) {
                return Err(tr("shell-desktop-rejected-placeholder-control").into());
            }
            Ok(reply)
        })
        .await
        .unwrap_or_else(|_| Err(tr("shell-desktop-controller-timed-out").into()));
        if result.is_err() {
            self.stream.take();
        }
        result
    }
}

async fn prepare(target: Target) -> Result<Prepared, String> {
    let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(target.socket))
        .await
        .map_err(|_| tr("shell-desktop-connection-timed-out"))?
        .map_err(|_| tr("shell-desktop-control-is-unavailable"))?;
    if stream
        .peer_cred()
        .map_err(|_| "Cannot verify desktop peer")?
        .pid()
        != Some(target.pid)
    {
        return Err(tr("shell-desktop-controller-identity-changed").into());
    }
    let mut connection = Connection {
        stream: Some(BufReader::new(stream)),
    };
    let description = connection
        .request(json!({
            "v":1,"op":"ui_attach","token":target.token,"background":target.background
        }))
        .await?;
    let width = dimension(&description, "desktop_width")?;
    let height = dimension(&description, "desktop_height")?;
    let path = PathBuf::from(
        description
            .get("snapshot_path")
            .and_then(Value::as_str)
            .ok_or_else(|| tr("shell-snapshot-path-is-missing"))?,
    );
    if !path.is_absolute() {
        return Err(tr("shell-snapshot-path-must-be-absolute").into());
    }
    let metadata = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(|_| tr("shell-snapshot-is-unavailable"))?;
    if !metadata.is_file() || metadata.len() > 128 * 1024 * 1024 {
        return Err(tr("shell-snapshot-exceeds-its-bound").into());
    }
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|_| tr("shell-snapshot-read-failed"))?;
    let text = |name| {
        description
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let (app_id, title) = (text("app_id"), text("title"));
    let (picture, app) = tokio::task::spawn_blocking(move || {
        let app = enzimos_shell::search::catalogue::name_for_app_id(&app_id)
            .or_else(|| [title, app_id].into_iter().find(|name| !name.is_empty()))
            .unwrap_or_default();
        decode_snapshot(&bytes).map(|picture| (picture, app))
    })
    .await
    .map_err(|_| tr("shell-snapshot-decode-failed"))??;
    Ok(Prepared {
        connection: Arc::new(Mutex::new(connection)),
        picture,
        app,
        width,
        height,
    })
}

fn dimension(value: &Value, name: &str) -> Result<f32, String> {
    let number = value
        .get(name)
        .and_then(Value::as_f64)
        .ok_or_else(|| tr("shell-missing-desktop-geometry"))?;
    if !number.is_finite() || !(1.0..=8192.0).contains(&number) {
        return Err(tr("shell-invalid-desktop-geometry").into());
    }
    Ok(number as f32)
}

fn decode_snapshot(bytes: &[u8]) -> Result<Picture, String> {
    if bytes.len() < 24 || bytes[..8] != *b"\x89PNG\r\n\x1a\n" {
        return Err(tr("shell-snapshot-is-not-png").into());
    }
    let width = u32::from_be_bytes(
        bytes[16..20]
            .try_into()
            .map_err(|_| tr("shell-invalid-png-header"))?,
    );
    let height = u32::from_be_bytes(
        bytes[20..24]
            .try_into()
            .map_err(|_| tr("shell-invalid-png-header"))?,
    );
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > 32 * 1024 * 1024
    {
        return Err(tr("shell-snapshot-dimensions-exceed-their-bound").into());
    }
    let decoded = raster::load_from_memory_with_format(bytes, raster::ImageFormat::Png)
        .map_err(|_| tr("shell-invalid-snapshot-png"))?
        .into_rgba8();
    let handle = |pixels: raster::RgbaImage| {
        image::Handle::from_rgba(pixels.width(), pixels.height(), pixels.into_raw())
    };
    Ok(Picture {
        blurred: handle(blur(&decoded)),
        sharp: handle(decoded),
    })
}

/// Blurs colours only where the window drew something, so its clear edges do not darken them.
fn blur(picture: &raster::RgbaImage) -> raster::RgbaImage {
    let mut weighted = picture.clone();
    for raster::Rgba([red, green, blue, alpha]) in weighted.pixels_mut() {
        for channel in [red, green, blue] {
            *channel = (u16::from(*channel) * u16::from(*alpha) / 255) as u8;
        }
    }
    let small = raster::imageops::thumbnail(
        &weighted,
        picture.width().div_ceil(BLUR_SCALE),
        picture.height().div_ceil(BLUR_SCALE),
    );
    let mut blurred = raster::imageops::blur(&small, BLUR_SIGMA);
    for raster::Rgba([red, green, blue, alpha]) in blurred.pixels_mut() {
        for channel in [red, green, blue] {
            *channel = (u32::from(*channel) * 255 / u32::from(*alpha).max(1)).min(255) as u8;
        }
        *alpha = 255;
    }
    blurred
}

fn rgb(color: Color) -> u32 {
    let [red, green, blue, _] = color.into_rgba8();
    u32::from_be_bytes([0, red, green, blue])
}

impl Placeholder {
    fn new(mut target: Target) -> (Self, Task<Message>) {
        let (themes, boot) = system_dialog::themes();
        target.background = rgb(themes.theme().palette.background);
        (
            Self {
                themes,
                prepared: None,
                window: None,
                uploaded: Vec::new(),
                shown: false,
                fade: Fade::Waiting,
                busy: false,
                restoring: false,
                returned: false,
            },
            Task::batch([
                boot.map(|event| Message::Theme(Box::new(event))),
                Task::perform(prepare(target), Message::Prepared),
            ]),
        )
    }

    fn request(&mut self) -> Task<Message> {
        if self.busy || self.returned {
            return Task::none();
        }
        let Some(prepared) = &self.prepared else {
            return Task::none();
        };
        self.busy = true;
        let connection = Arc::clone(&prepared.connection);
        let request = json!({
            "v":1,
            "op":if self.restoring {"restore"} else {"status"},
            "shown":self.shown,
            "background":rgb(self.themes.theme().palette.background),
        });
        Task::perform(
            async move { connection.lock().await.request(request).await },
            Message::Status,
        )
    }

    /// Keeps the last frame for the compositor to fade out, which then closes this window.
    fn leave(&mut self) -> Task<Message> {
        if std::mem::replace(&mut self.returned, true) {
            return Task::none();
        }
        Task::future(tokio::time::sleep(FADE * 2)).map(|()| Message::Abandoned)
    }

    fn cover(&mut self) {
        if self.fade == Fade::Waiting {
            self.fade = if self.themes.theme().motion.reduced_motion {
                Fade::Done
            } else {
                Fade::Running(None, 0.0)
            };
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Prepared(Ok(prepared)) => {
                let settings = window::Settings {
                    size: Size::new(prepared.width, prepared.height),
                    resizable: true,
                    decorations: false,
                    transparent: false,
                    exit_on_close_request: false,
                    platform_specific: window::settings::PlatformSpecific {
                        application_id: "dev.enzim.RemotePlaceholder".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let pictures = [
                    prepared.picture.sharp.clone(),
                    prepared.picture.blurred.clone(),
                ];
                self.prepared = Some(prepared);
                let (id, open) = window::open(settings);
                self.window = Some(id);
                open.then(move |id| {
                    Task::batch(
                        pictures
                            .clone()
                            .map(|picture| image::allocate_in(id, picture)),
                    )
                    .collect()
                    .map(|uploads| {
                        Message::Uploaded(uploads.into_iter().filter_map(Result::ok).collect())
                    })
                })
            }
            Message::Prepared(Err(error)) => {
                eprintln!("remote-placeholder: {error}");
                iced::exit()
            }
            // The lease ends as soon as the app is back, often before the next status request.
            Message::Status(Err(error)) => {
                if self.fade == Fade::Waiting {
                    eprintln!("remote-placeholder: {error}");
                    return iced::exit();
                }
                self.leave()
            }
            Message::Uploaded(pictures) => {
                self.uploaded = pictures;
                Task::none()
            }
            Message::Frame(now) => {
                if !self.shown && !self.uploaded.is_empty() {
                    self.shown = true;
                    return self.request();
                }
                if let Fade::Running(start, _) = self.fade {
                    let start = start.unwrap_or(now);
                    let part =
                        now.saturating_duration_since(start).as_secs_f32() / FADE.as_secs_f32();
                    self.fade = if part < 1.0 {
                        Fade::Running(Some(start), part * part * (3.0 - 2.0 * part))
                    } else {
                        Fade::Done
                    };
                }
                Task::none()
            }
            Message::Restore => {
                self.restoring = true;
                self.request()
            }
            Message::Tick => self.request(),
            Message::Status(Ok(status)) => {
                self.busy = false;
                match status.get("phase").and_then(Value::as_str) {
                    Some("restored" | "closed" | "failed") => {
                        return self.leave();
                    }
                    Some("restoring") => {
                        self.restoring = true;
                        self.cover();
                    }
                    Some("configuring" | "active") => self.cover(),
                    _ => {}
                }
                Task::none()
            }
            Message::Window(id, window::Event::CloseRequested) if Some(id) == self.window => {
                if self.returned {
                    return iced::exit();
                }
                self.restoring = true;
                self.request()
            }
            Message::Window(id, window::Event::Closed) if Some(id) == self.window => iced::exit(),
            Message::Window(_, _) => Task::none(),
            Message::Theme(event) => system_dialog::change_theme(&mut self.themes, *event)
                .map(|event| Message::Theme(Box::new(event))),
            Message::Abandoned => iced::exit(),
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let poll = if self.fade == Fade::Waiting || self.restoring {
            Duration::from_millis(32)
        } else {
            Duration::from_millis(200)
        };
        let drawing =
            (!self.shown && !self.uploaded.is_empty()) || matches!(self.fade, Fade::Running(..));
        Subscription::batch([
            if self.returned {
                Subscription::none()
            } else {
                iced::time::every(poll).map(|_| Message::Tick)
            },
            if drawing {
                window::frames().map(Message::Frame)
            } else {
                Subscription::none()
            },
            window::events().map(|(id, event)| Message::Window(id, event)),
            system_dialog::theme_changes(&self.themes, true)
                .map(|event| Message::Theme(Box::new(event))),
        ])
    }

    fn view(&self, _: window::Id) -> Element<'_, Message> {
        i18n::localizer().view(|| {
            let Some(prepared) = &self.prepared else {
                return container("").into();
            };
            let fill = |picture: &image::Handle, opacity: f32| {
                image(picture.clone())
                    .content_fit(ContentFit::Fill)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .opacity(opacity)
            };
            let mut layers = stack![fill(&prepared.picture.blurred, 1.0), self.covered()];
            let sharp = match self.fade {
                Fade::Waiting => 1.0,
                Fade::Running(_, part) => 1.0 - part,
                Fade::Done => 0.0,
            };
            if sharp > 0.0 {
                layers = layers.push(fill(&prepared.picture.sharp, sharp));
            }
            layers.into()
        })
    }

    fn covered(&self) -> Element<'_, Message> {
        let theme = self.themes.theme();
        let text_scale = theme.text_scale().factor();
        let background = theme.palette.background;
        let foreground = theme.palette.text;
        let content = responsive(move |size| {
            let room = Room::for_size(size, text_scale);
            let app = self
                .prepared
                .as_ref()
                .map_or("", |prepared| prepared.app.as_str());
            let label = tr("shell-bring-it-back");
            let button = if self.restoring {
                enz_disabled_button(label, ButtonKind::Primary, ButtonSize::Lg)
            } else {
                enz_button(label, Message::Restore)
                    .size(ButtonSize::Lg)
                    .into_element()
            };
            let mut content = column![].spacing(SPACING).align_x(Alignment::Center);
            if room == Room::Icon {
                content = content.push(
                    enz_icon("smartphone")
                        .size(ICON * text_scale)
                        .tint(foreground)
                        .into_element(),
                );
            }
            if room != Room::Button {
                let text = if self.restoring {
                    enzimos_shell::tr!("shell-bringing-app-back", "app" => app)
                } else {
                    enzimos_shell::tr!("shell-app-is-on-your-phone", "app" => app)
                };
                content = content.push(
                    enz_text(text)
                        .size(TextSize::Title3)
                        .single_line_elided()
                        .color(foreground)
                        .into_element(),
                );
            }
            container(content.push(button))
                .center(Length::Fill)
                .padding([0.0, MARGIN])
        });
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(background.scale_alpha(COVER).into()),
                ..Default::default()
            })
            .into()
    }
}

fn main() -> iced::Result {
    i18n::initialize();
    let target = (|| {
        let socket = PathBuf::from(
            std::env::var_os("ENZUI_REMOTE_SOCKET")
                .ok_or_else(|| tr("shell-missing-control-endpoint"))?,
        );
        if !socket.is_absolute() {
            return Err(tr("shell-control-endpoint-must-be-absolute"));
        }
        let token = std::env::var("ENZUI_REMOTE_TOKEN")
            .map_err(|_| tr("shell-missing-placeholder-capability"))?;
        if token.len() != 32 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(tr("shell-invalid-placeholder-capability"));
        }
        let pid = std::env::var("ENZUI_REMOTE_COMPOSITOR_PID")
            .map_err(|_| tr("shell-missing-desktop-identity"))?
            .parse::<i32>()
            .map_err(|_| tr("shell-invalid-desktop-identity"))?;
        if pid <= 1 {
            return Err(tr("shell-invalid-desktop-identity"));
        }
        Ok(Target {
            socket,
            token,
            pid,
            background: 0,
        })
    })()
    .unwrap_or_else(|error: &str| {
        eprintln!("remote-placeholder: {error}");
        std::process::exit(2);
    });
    enzui_widgets::app_setup::run_with_services(
        iced::daemon(
            move || Placeholder::new(target.clone()),
            Placeholder::update,
            Placeholder::view,
        )
        .title(|app: &Placeholder, _| {
            let app = app
                .prepared
                .as_ref()
                .map_or("", |prepared| prepared.app.as_str());
            enzimos_shell::tr!("shell-app-is-on-your-phone", "app" => app)
        })
        .theme(|app: &Placeholder, _| -> Theme { app.themes.theme().iced_theme() })
        .subscription(Placeholder::subscription),
        enzui_widgets::app_setup::AppServices::default()
            .localizer(enzimos_shell::i18n::localizer().clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_windows_drop_the_icon_and_then_the_text() {
        let room = |width, height, scale| Room::for_size(Size::new(width, height), scale);
        assert_eq!(room(900.0, 600.0, 1.0), Room::Icon);
        assert_eq!(room(900.0, 140.0, 1.0), Room::Text);
        assert_eq!(room(900.0, 80.0, 1.0), Room::Button);
        assert_eq!(room(180.0, 600.0, 1.0), Room::Button);
        assert_eq!(room(900.0, 180.0, 1.5), Room::Text);
    }
}
