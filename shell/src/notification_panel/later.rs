//! When a message that is put off comes back.

use chrono::{Days, Local, NaiveTime, TimeZone};
use enzimos_shell::i18n::tr;

const EVENING: u32 = 18;
const MORNING: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum When {
    Hour,
    Evening,
    Tomorrow,
}
impl When {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Hour => tr("shell-notifications-later-hour"),
            Self::Evening => tr("shell-notifications-later-evening"),
            Self::Tomorrow => tr("shell-tomorrow"),
        }
    }
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Evening => "evening",
            Self::Tomorrow => "tomorrow",
        }
    }
    /// The evening is offered while it is more than an hour away.
    pub(super) fn offered() -> impl Iterator<Item = Self> {
        use chrono::Timelike;
        let evening = Local::now().hour() + 1 < EVENING;
        [Self::Hour, Self::Evening, Self::Tomorrow]
            .into_iter()
            .filter(move |when| *when != Self::Evening || evening)
    }
    /// The wall time in milliseconds.
    pub(super) fn at(self) -> Option<u64> {
        let now = Local::now();
        let hour = |date: chrono::NaiveDate, hour| {
            let time = date.and_time(NaiveTime::from_hms_opt(hour, 0, 0)?);
            Local.from_local_datetime(&time).earliest()
        };
        let at = match self {
            Self::Hour => now + chrono::Duration::hours(1),
            Self::Evening => hour(now.date_naive(), EVENING)?,
            Self::Tomorrow => hour(now.date_naive().checked_add_days(Days::new(1))?, MORNING)?,
        };
        u64::try_from(at.timestamp_millis()).ok()
    }
}
