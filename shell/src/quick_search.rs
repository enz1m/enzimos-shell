mod geometry;
mod launcher;
#[path = "quick_search_launcher_view.rs"]
mod launcher_view;
mod model;
mod providers;
mod query;
#[path = "quick_search_results.rs"]
mod results;
mod support;
mod update;
#[path = "quick_search_view.rs"]
mod view;

pub(crate) use launcher::Event as LauncherEvent;
pub(crate) use model::{Message, State};
pub(crate) use support::{message, source_chord};
