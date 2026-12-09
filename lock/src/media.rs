//! What plays in the session, for the lock screen's media card.

use enzui_shell::media::{self, Player, Status};
use iced::widget::image;
use std::path::{Path, PathBuf};

// Album art is drawn at 56 logical pixels; twice that covers 2x outputs.
const ART_PIXELS: u32 = 112;

#[derive(Clone, Debug)]
pub(crate) struct NowPlaying {
    pub player: Player,
    pub art: Option<image::Handle>,
}

impl NowPlaying {
    /// The card's title and second line. A player that names neither title
    /// nor artist shows its own name once.
    pub(crate) fn lines(&self) -> (&str, Option<&str>) {
        let player = &self.player;
        let title = [&player.title, &player.identity]
            .into_iter()
            .find(|words| !words.is_empty())
            .map_or("", String::as_str);
        let subtitle = [&player.artist, &player.identity]
            .into_iter()
            .find(|words| !words.is_empty())
            .map(String::as_str)
            .filter(|words| *words != title);
        (title, subtitle)
    }
}

// The player the card follows: one that starts playing while locked or was
// playing at lock time, kept through a pause so pausing does not hide it.
fn follow<'a>(players: &'a [Player], shown: Option<&str>) -> Option<&'a Player> {
    players
        .iter()
        .find(|p| Some(p.bus.as_str()) == shown && p.status != Status::Stopped)
        .or_else(|| media::active(players, None).filter(|p| p.status == Status::Playing))
}

fn thumbnail(path: &Path) -> Option<image::Handle> {
    let mut reader = raster::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = raster::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 << 20);
    reader.limits(limits);
    let art = reader
        .decode()
        .ok()?
        .resize_to_fill(
            ART_PIXELS,
            ART_PIXELS,
            raster::imageops::FilterType::Triangle,
        )
        .into_rgba8();
    Some(image::Handle::from_rgba(
        art.width(),
        art.height(),
        art.into_raw(),
    ))
}

/// Reports the card's player after every MPRIS change until the session bus
/// goes away for good. Blocking.
pub(crate) fn run(report: &dyn Fn(Option<NowPlaying>)) {
    use iced::futures::StreamExt;
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    runtime.block_on(async {
        let mut changes = std::pin::pin!(media::changes());
        let mut shown: Option<String> = None;
        let mut art: Option<(PathBuf, Option<image::Handle>)> = None;
        let mut last = None;
        while let Some(players) = changes.next().await {
            let player = follow(&players, shown.as_deref()).cloned();
            shown = player.as_ref().map(|p| p.bus.clone());
            let handle = player
                .as_ref()
                .and_then(|p| p.art.clone())
                .and_then(|path| {
                    if art.as_ref().is_none_or(|(known, _)| *known != path) {
                        let decoded = thumbnail(&path);
                        art = Some((path, decoded));
                    }
                    art.as_ref().and_then(|(_, handle)| handle.clone())
                });
            if player != last {
                report(player.clone().map(|player| NowPlaying {
                    player,
                    art: handle,
                }));
                last = player;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(bus: &str, status: Status) -> Player {
        Player {
            bus: bus.into(),
            title: "Song".into(),
            status,
            ..Player::default()
        }
    }

    #[test]
    fn the_card_appears_for_playback_and_stays_through_a_pause() {
        let paused = [player("org.mpris.MediaPlayer2.a", Status::Paused)];
        assert!(follow(&paused, None).is_none());
        let playing = [player("org.mpris.MediaPlayer2.a", Status::Playing)];
        let shown = follow(&playing, None).map(|p| p.bus.clone());
        assert_eq!(shown.as_deref(), Some("org.mpris.MediaPlayer2.a"));
        assert!(follow(&paused, shown.as_deref()).is_some());
        let stopped = [player("org.mpris.MediaPlayer2.a", Status::Stopped)];
        assert!(follow(&stopped, shown.as_deref()).is_none());
        assert!(follow(&[], shown.as_deref()).is_none());
    }

    #[test]
    fn a_player_without_track_details_is_named_once() {
        let now = |title: &str, artist: &str| NowPlaying {
            player: Player {
                identity: "Radio".into(),
                title: title.into(),
                artist: artist.into(),
                ..Player::default()
            },
            art: None,
        };
        assert_eq!(now("Song", "Band").lines(), ("Song", Some("Band")));
        assert_eq!(now("Song", "").lines(), ("Song", Some("Radio")));
        assert_eq!(now("", "").lines(), ("Radio", None));
    }

    #[test]
    fn another_player_starting_takes_over_a_stopped_card() {
        let players = [
            player("org.mpris.MediaPlayer2.a", Status::Stopped),
            player("org.mpris.MediaPlayer2.b", Status::Playing),
        ];
        assert_eq!(
            follow(&players, Some("org.mpris.MediaPlayer2.a")).map(|p| p.bus.as_str()),
            Some("org.mpris.MediaPlayer2.b")
        );
    }

    #[test]
    fn album_art_is_decoded_into_a_small_square() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.png");
        raster::RgbaImage::from_pixel(640, 480, raster::Rgba([200, 40, 40, 255]))
            .save(&path)
            .unwrap();
        let Some(image::Handle::Rgba { width, height, .. }) = thumbnail(&path) else {
            panic!("no thumbnail");
        };
        assert_eq!((width, height), (ART_PIXELS, ART_PIXELS));
        std::fs::write(&path, b"not an image").unwrap();
        assert!(thumbnail(&path).is_none());
    }
}
