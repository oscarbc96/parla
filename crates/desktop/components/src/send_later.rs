//! Send later: the presets menu and its computed times.

use i18n::{Localizer, t};
use jiff::ZonedDateTime;
use jiff::tz::TimeZone;
use settings::Clock;

/// What the menu needs from settings and the provider.
#[derive(Clone, Debug)]
pub struct SendLaterConfig {
    /// `send_later.presets` (see `domain::parse_preset`).
    pub presets: Vec<String>,
    /// The zone times are read and shown in.
    pub zone: TimeZone,
    pub clock: Clock,
    /// The provider can schedule a message itself.
    pub server: bool,
}

/// One preset with its time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendChoice {
    pub preset: String,
    /// Unix seconds.
    pub at: i64,
}

/// The presets that parse and lie ahead, in the given order, without repeats.
pub fn preset_choices(presets: &[String], now: &ZonedDateTime) -> Vec<SendChoice> {
    let mut out: Vec<SendChoice> = Vec::new();
    for p in presets {
        let Some(t) = domain::parse_preset(p, now) else {
            continue;
        };
        let at = t.as_second();
        // "tomorrow" and "monday" can name the same moment: list it once.
        if !out.iter().any(|c| c.at == at) {
            out.push(SendChoice {
                preset: p.clone(),
                at,
            });
        }
    }
    out
}

/// Files, or a provider that cannot schedule, keep the message in Parla.
pub fn needs_local(has_files: bool, server: bool) -> bool {
    has_files || !server
}

/// One row of the Send later menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendLaterRow {
    pub label: String,
    /// Clock for a time, calendar for a day (the board's row icons).
    pub icon: crate::icon::IconName,
    /// The date at the right of a relative label.
    pub detail: Option<String>,
    /// Unix seconds; `None` for "Custom...".
    pub at: Option<i64>,
    /// Why the row cannot be chosen (too far ahead).
    pub disabled: Option<String>,
}

/// The row's label for `preset`, which falls at `at`: "Tomorrow at 09:00",
/// "Monday at 09:00", "In 2 hours", with the time in the locale's format.
pub fn preset_label(preset: &str, at: i64, cfg: &SendLaterConfig, l: &Localizer) -> String {
    let lower = preset.trim().to_ascii_lowercase();
    let mut words = lower.split_whitespace();
    let (head, arg) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    if head == "in" {
        let unit = arg.chars().last().unwrap_or(' ');
        let count: i64 = arg.trim_end_matches(unit).parse().unwrap_or(0);
        return match unit {
            'm' => t!(l, "send-later-in-minutes", count = count),
            'h' => t!(l, "send-later-in-hours", count = count),
            _ => t!(l, "send-later-in-days", count = count),
        }
        .into_owned();
    }
    let time = match jiff::Timestamp::from_second(at) {
        Ok(t) => l.time(t, &cfg.zone, crate::message_row::hour_cycle(cfg.clock)),
        Err(_) => String::new(),
    };
    match head {
        "today" => t!(l, "send-later-today", time = time),
        "tomorrow" => t!(l, "send-later-tomorrow", time = time),
        // `parse_preset` accepted it, so it is a weekday ("monday" or "mon").
        day => t!(
            l,
            "send-later-weekday",
            day = day.get(..3).unwrap_or(day),
            time = time
        ),
    }
    .into_owned()
}

/// Clock for a preset that names a time today or ahead, calendar for a day.
pub fn preset_icon(preset: &str) -> crate::icon::IconName {
    match preset.split_whitespace().next().unwrap_or("") {
        "monday" | "tuesday" | "wednesday" | "thursday" | "friday" | "saturday" | "sunday" => {
            crate::icon::IconName::Calendar
        }
        _ => crate::icon::IconName::Clock,
    }
}

/// Whether the preset names a time of day (`tomorrow 09:00`) rather than only
/// an offset from now (`in 2h`).
pub fn preset_names_time(preset: &str) -> bool {
    !preset.trim().starts_with("in ")
}

/// The date and time of `at` (unix seconds) in the schedule zone.
pub fn time_label(at: i64, cfg: &SendLaterConfig, l: &Localizer) -> String {
    match jiff::Timestamp::from_second(at) {
        Ok(t) => l.date_time(t, &cfg.zone, crate::message_row::hour_cycle(cfg.clock)),
        Err(_) => String::new(),
    }
}

/// The date of `at` (unix seconds) in the schedule zone, for the right of a
/// preset row.
pub fn date_label(at: i64, cfg: &SendLaterConfig, l: &Localizer) -> Option<String> {
    jiff::Timestamp::from_second(at)
        .ok()
        .map(|t| l.date(t, &cfg.zone))
}
