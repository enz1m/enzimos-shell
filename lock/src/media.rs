//! What plays in the session, for the lock screen's media card.

use enzimos_shell::media::{self, Art, Player, Status};
use iced::widget::image;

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

fn thumbnail(art: &Art) -> Option<image::Handle> {
    let art = media::cover(art, ART_PIXELS)?;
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
        let mut art: Option<(Art, Option<image::Handle>)> = None;
        let mut last = None;
        while let Some(players) = changes.next().await {
            let player = follow(&players, shown.as_deref()).cloned();
            shown = player.as_ref().map(|p| p.bus.clone());
            let handle = player
                .as_ref()
                .and_then(|p| p.art.clone())
                .and_then(|source| {
                    if art.as_ref().is_none_or(|(known, _)| *known != source) {
                        let decoded = thumbnail(&source);
                        art = Some((source, decoded));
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
