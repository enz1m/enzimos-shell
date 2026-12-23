//! The clock settings and background of the lock screen or of one login screen account.

use crate::background::{self, Backdrop};
use enzimos_shell::desktop_preferences::{Wallpaper, WallpaperKind};
use enzimos_shell::session_preferences::LockClock;
use enzimos_shell::settings::{PublishedBackground, Settings, read_published_login_appearance};
use std::sync::Arc;

#[derive(Clone)]
enum Still {
    Wallpaper(Wallpaper),
    Published(Arc<[u8]>),
}

#[derive(Clone)]
pub(crate) struct Look {
    pub clock: LockClock,
    pub clock_24h: bool,
    pub reduced_motion: bool,
    /// The desktop's light mode, where it is known.
    pub light: Option<bool>,
    /// The wallpaper to animate over the still one.
    pub live: Option<Wallpaper>,
    still: Still,
}

impl Look {
    pub(crate) fn new(settings: &Settings, reduced_motion: bool, greeter: bool) -> Self {
        let clock = settings.session.lock_clock.clone();
        Self {
            still: Still::Wallpaper(background::selected(
                &settings.wallpaper,
                &clock,
                settings.light,
            )),
            // The login screen's own default stays still.
            live: (!greeter || settings.wallpaper.kind != WallpaperKind::Default)
                .then(|| settings.wallpaper.clone()),
            clock,
            light: (!greeter).then_some(settings.light),
            clock_24h: settings.session.clock_24h,
            reduced_motion: reduced_motion || !settings.compositor.animations,
        }
    }

    /// The appearance an account shares, or this one. Reads the published copy.
    fn shared_by(&self, uid: u32, name: &str) -> Self {
        let mut look = self.clone();
        let Some(published) = read_published_login_appearance(uid, name) else {
            return look;
        };
        look.clock = published.clock;
        look.clock_24h = published.clock_24h;
        look.light = published.light;
        look.reduced_motion |= published.reduced_motion;
        let wallpaper = match published.background {
            PublishedBackground::Default => return look,
            PublishedBackground::Image(bytes) => {
                look.live = None;
                look.still = Still::Published(bytes.into());
                return look;
            }
            PublishedBackground::Bundled(name) => {
                let Some(picture) = background::bundled(&name) else {
                    return look;
                };
                Wallpaper {
                    kind: WallpaperKind::Image,
                    image: Some(picture),
                    ..Wallpaper::default()
                }
            }
            PublishedBackground::Color(color) => Wallpaper {
                kind: WallpaperKind::Color,
                color,
                ..Wallpaper::default()
            },
            PublishedBackground::Scene(id) => Wallpaper {
                kind: WallpaperKind::Live,
                scene: Some(id),
                ..Wallpaper::default()
            },
        };
        look.live = (wallpaper.kind == WallpaperKind::Live).then(|| wallpaper.clone());
        look.still = Still::Wallpaper(wallpaper);
        look
    }

    fn backdrop(&self, width: u32, height: u32) -> Backdrop {
        match &self.still {
            Still::Wallpaper(wallpaper) => background::load(wallpaper, width, height),
            Still::Published(png) => background::published(png, width, height)
                .unwrap_or_else(|| background::load(&Wallpaper::default(), width, height)),
        }
    }
}

/// Where the current look comes from. Resolving it can read and decode a large file, so that
/// happens on the thread that prepares its backdrops.
#[derive(Clone)]
pub(crate) struct Source {
    pub defaults: Look,
    /// The account shown on the login screen, by UID and name.
    pub account: Option<(u32, String)>,
    pub generation: u64,
}

/// A look with its backdrops, by surface index and size.
pub(crate) struct Prepared {
    pub generation: u64,
    pub look: Look,
    pub backdrops: Vec<(usize, (u32, u32), Backdrop)>,
}

impl Source {
    pub(crate) fn prepare(&self, surfaces: &[(usize, (u32, u32))]) -> Prepared {
        let look = match &self.account {
            Some((uid, name)) => self.defaults.shared_by(*uid, name),
            None => self.defaults.clone(),
        };
        Prepared {
            generation: self.generation,
            backdrops: surfaces
                .iter()
                .map(|&(index, size)| (index, size, look.backdrop(size.0, size.1)))
                .collect(),
            look,
        }
    }
}
