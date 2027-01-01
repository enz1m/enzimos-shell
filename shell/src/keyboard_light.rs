use crate::{bus, commands::Command};
use iced::futures::{SinkExt, StreamExt};
use iced::{Subscription, Task};
use tokio::sync::Mutex;

#[derive(Clone, Copy, Debug)]
pub struct Light {
    pub level: i32,
    pub max: i32,
}

impl Light {
    pub fn slider<M: Clone + 'static>(
        self,
        message: fn(Message) -> M,
    ) -> enzui_widgets::slider::EnzSlider<'static, M> {
        enzui_widgets::slider::enz_slider(0.0..=self.max as f32, self.level as f32, move |v| {
            message(Message::Set(v.round() as i32))
        })
        .step(1.0)
        .step_marks(false)
        .aria_label(crate::i18n::tr("shell-keyboard-backlight"))
        .value_format(move |v| {
            format!(
                "{}%",
                Light {
                    level: v.round() as i32,
                    ..self
                }
                .percent()
            )
        })
    }

    pub fn percent(self) -> u8 {
        ((i64::from(self.level) * 100 + i64::from(self.max) / 2) / i64::from(self.max)) as u8
    }
}

async fn proxy() -> Option<zbus::Proxy<'static>> {
    zbus::Proxy::new(
        &bus::system().await?,
        "org.freedesktop.UPower",
        "/org/freedesktop/UPower/KbdBacklight",
        "org.freedesktop.UPower.KbdBacklight",
    )
    .await
    .ok()
}

async fn read(light: &zbus::Proxy<'_>) -> Option<Light> {
    let max: i32 = light.call("GetMaxBrightness", &()).await.ok()?;
    let level: i32 = light.call("GetBrightness", &()).await.ok()?;
    (max > 0 && (0..=max).contains(&level)).then_some(Light { level, max })
}

async fn write(light: &zbus::Proxy<'_>, level: i32) -> Option<()> {
    light.call("SetBrightness", &(level,)).await.ok()
}

// A repeated key reads the result of the preceding write.
static SERIAL: Mutex<()> = Mutex::const_new(());

pub async fn change(command: Command) -> Option<u8> {
    bus::bounded(async {
        let _guard = SERIAL.lock().await;
        let light = proxy().await?;
        let current = read(&light).await?;
        let level = next_level(command, current.level, current.max)?;
        if level != current.level {
            write(&light, level).await?;
        }
        Some(Light { level, ..current }.percent())
    })
    .await
    .flatten()
}

#[derive(Clone, Copy, Debug)]
pub enum Message {
    Observed(Option<Light>),
    Set(i32),
    Written(Option<Light>),
}

pub fn subscription() -> Subscription<Message> {
    Subscription::run(|| {
        iced::stream::channel(
            4,
            |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
                let Some(light) = bus::bounded(proxy()).await.flatten() else {
                    return;
                };
                let Some(Ok(mut signals)) =
                    bus::bounded(light.receive_signal("BrightnessChanged")).await
                else {
                    return;
                };
                let current = bus::bounded(read(&light)).await.flatten();
                if out.send(Message::Observed(current)).await.is_err() {
                    return;
                }
                let Some(mut value) = current else { return };
                while let Some(signal) = signals.next().await {
                    if let Ok(level) = signal.body().deserialize::<i32>()
                        && (0..=value.max).contains(&level)
                    {
                        value.level = level;
                        if out.send(Message::Observed(Some(value))).await.is_err() {
                            break;
                        }
                    }
                }
            },
        )
    })
}

#[derive(Default)]
pub struct State {
    pub value: Option<Light>,
    writing: bool,
    pending: Option<i32>,
}

impl State {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        let level = match message {
            Message::Observed(value) => {
                if !self.writing {
                    self.value = value;
                }
                return Task::none();
            }
            Message::Written(value) => {
                self.writing = false;
                let Some(level) = self.pending.take() else {
                    self.value = value;
                    return Task::none();
                };
                level
            }
            Message::Set(level) => level,
        };
        let Some(value) = self.value.as_mut() else {
            return Task::none();
        };
        value.level = level.clamp(0, value.max);
        // Keep only the latest drag position while UPower is busy.
        if self.writing {
            self.pending = Some(value.level);
            return Task::none();
        }
        self.writing = true;
        let target = value.level;
        Task::perform(
            async move {
                bus::bounded(async {
                    let _guard = SERIAL.lock().await;
                    let light = proxy().await?;
                    let _ = write(&light, target).await;
                    read(&light).await
                })
                .await
                .flatten()
            },
            Message::Written,
        )
    }
}

fn next_level(command: Command, current: i32, max: i32) -> Option<i32> {
    if !(0..=max).contains(&current) {
        return None;
    }
    let step = (max / 20).max(1);
    Some(match command {
        Command::KeyboardLightUp => current.saturating_add(step).min(max),
        Command::KeyboardLightDown => (current - step).max(0),
        Command::KeyboardLightToggle if current == max => 0,
        Command::KeyboardLightToggle if max <= 3 => current + 1,
        Command::KeyboardLightToggle if current < max / 2 => max / 2,
        Command::KeyboardLightToggle => max,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_levels_follow_the_hardware_range() {
        for (max, cycle) in [
            (1, &[1, 0][..]),
            (2, &[1, 2, 0]),
            (3, &[1, 2, 3, 0]),
            (100, &[50, 100, 0]),
        ] {
            let mut level = 0;
            for expected in cycle {
                level = next_level(Command::KeyboardLightToggle, level, max).unwrap();
                assert_eq!(level, *expected);
            }
            assert_eq!(next_level(Command::KeyboardLightUp, max, max), Some(max));
            assert_eq!(next_level(Command::KeyboardLightDown, 0, max), Some(0));
        }
    }
}
