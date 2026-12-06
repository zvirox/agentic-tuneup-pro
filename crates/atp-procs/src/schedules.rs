//! Natural-language maintenance scheduling.
//!
//! Turns "clean my caches every Sunday at 2am" into a systemd `OnCalendar`
//! specification, which is what a systemd timer needs. The parser is a pure
//! function over the phrase, so every accepted and rejected form is tested
//! without touching systemd.
//!
//! Only the spec is produced. Writing the timer is a privileged action routed
//! through the helper, and the phrasing is deliberately narrow: anything not
//! understood is an error rather than a guessed schedule, because a wrong timer
//! that silently does nothing is worse than no timer at all.

use serde::{Deserialize, Serialize};

/// A parsed maintenance schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceSchedule {
    /// systemd `OnCalendar` value, e.g. `Sun *-*-* 02:00:00`.
    pub on_calendar: String,
    /// The phrase it came from, for the review screen.
    pub source_phrase: String,
    /// Shown back to the user, so they can confirm what was understood.
    pub human_summary: String,
}

/// Parses a natural-language maintenance phrase into a systemd schedule.
///
/// `Err` carries a reason in the user's terms, listing what is accepted.
pub fn parse_schedule(phrase: &str) -> Result<MaintenanceSchedule, String> {
    let raw = phrase.trim();
    if raw.is_empty() {
        return Err("Tell me when, for example \"every Sunday at 2am\".".into());
    }
    let lowered = format!("{} ", raw.to_lowercase());

    let time = parse_time(&lowered).ok_or_else(|| {
        "I could not find a time. Say it like \"at 2am\", \"at 07:30\" or \"every 6 hours\"."
            .to_string()
    })?;

    let recurrence = parse_recurrence(&lowered)?;

    let on_calendar = recurrence.on_calendar(&time);
    let human_summary = recurrence.summary(&time);

    Ok(MaintenanceSchedule {
        on_calendar,
        source_phrase: raw.to_string(),
        human_summary,
    })
}

/// The time part of the phrase: a daily clock time or an interval.
#[derive(Debug, Clone, PartialEq, Eq)]
enum When {
    /// A wall-clock time, rendered as `HH:MM:SS`.
    Clock(u8, u8),
    /// A repeating interval in hours, rendered as `00/N:00:00`.
    EveryHours(u32),
    /// A repeating interval in minutes, rendered as `*:0/N:00`.
    EveryMinutes(u32),
}

impl When {
    /// The time portion of an `OnCalendar` spec.
    fn calendar_time(&self) -> String {
        match self {
            Self::Clock(h, m) => format!("{h:02}:{m:02}:00"),
            Self::EveryHours(n) => format!("00/{n:02}:00:00"),
            Self::EveryMinutes(n) => format!("*:0/{n:02}:00"),
        }
    }

    /// What to show the user.
    fn describe(&self) -> String {
        match self {
            Self::Clock(h, m) => format!("at {h:02}:{m:02}"),
            Self::EveryHours(n) => format!("every {n} hours"),
            Self::EveryMinutes(n) => format!("every {n} minutes"),
        }
    }
}

/// How often the schedule repeats.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Recurrence {
    /// Every day, or every N days (`*-*-*` / `*-*-1/N`).
    EveryDays(u32),
    /// Named weekdays, which systemd accepts as `Mon`, `Tue`, …
    Weekdays(Vec<&'static str>),
    /// Every hour/minute-of-the-clock, which the time part already encodes.
    Interval,
}

impl Recurrence {
    fn on_calendar(&self, when: &When) -> String {
        let time = when.calendar_time();
        match self {
            Self::EveryDays(n) if *n <= 1 => format!("*-*-* {time}"),
            Self::EveryDays(n) => format!("*-*-01/{n:02} {time}"),
            Self::Weekdays(days) => format!("{} *-*-* {time}", days.join(",")),
            // The interval lives in the time component itself.
            Self::Interval => format!("*-*-* {time}"),
        }
    }

    fn summary(&self, when: &When) -> String {
        let time_desc = when.describe();
        match self {
            Self::EveryDays(n) if *n <= 1 => format!("every day {time_desc}"),
            Self::EveryDays(n) => format!("every {n} days {time_desc}"),
            Self::Weekdays(days) => {
                format!("every {} {time_desc}", join_names(days))
            }
            Self::Interval => time_desc,
        }
    }
}

fn join_names(days: &[&str]) -> String {
    match days.len() {
        1 => days[0].to_string(),
        2 => format!("{} and {}", days[0], days[1]),
        _ => {
            let (last, rest) = days.split_last().expect("non-empty");
            format!("{} and {last}", rest.join(", "))
        }
    }
}

/// Weekday words systemd understands, mapped to their spec form.
const WEEKDAYS: &[(&str, &str)] = &[
    ("monday", "Mon"),
    ("mon", "Mon"),
    ("tuesday", "Tue"),
    ("tue", "Tue"),
    ("tues", "Tue"),
    ("wednesday", "Wed"),
    ("wed", "Wed"),
    ("thursday", "Thu"),
    ("thu", "Thu"),
    ("thurs", "Thu"),
    ("friday", "Fri"),
    ("fri", "Fri"),
    ("saturday", "Sat"),
    ("sat", "Sat"),
    ("sunday", "Sun"),
    ("sun", "Sun"),
    ("weekend", "Sat,Sun"),
];

fn weekday_spec(word: &str) -> Option<&'static str> {
    // Accept both the singular and the everyday plural: "monday" and "mondays".
    let singular = word.strip_suffix('s').unwrap_or(word);
    WEEKDAYS
        .iter()
        .find(|(name, _)| *name == singular)
        .map(|(_, spec)| *spec)
}

/// Reads a time out of the phrase: "at 2am", "at 07:30", "every 6 hours".
fn parse_time(phrase: &str) -> Option<When> {
    // An interval is the clearest form and is checked first, because "every 6
    // hours" also contains other numbers.
    if let Some((n, unit)) = capture_interval(phrase) {
        // A day count is a recurrence, not a time; the clock time is parsed
        // below. An interval of zero is refused rather than becoming 00/00.
        match unit {
            "hours" if n > 0 => return Some(When::EveryHours(n)),
            "minutes" if n > 0 => return Some(When::EveryMinutes(n)),
            _ => {}
        }
    }

    // A named moment of day, which has no digits at all.
    for (word, h, m) in [("midnight", 0u8, 0u8), ("noon", 12, 0)] {
        if phrase.contains(word) {
            return Some(When::Clock(h, m));
        }
    }

    if let Some(after_at) = capture_after(phrase, "at ") {
        if let Some(clock) = parse_clock(&after_at) {
            return Some(clock);
        }
    }

    // A bare clock time with no preposition: "2am", "07:30".
    parse_clock(phrase.trim())
}

/// Parses "2am", "2pm", "07:30", "19:00", "2:30pm".
fn parse_clock(text: &str) -> Option<When> {
    let text = text.trim();

    // HH:MM, optionally with an am/pm marker.
    let (time_part, meridiem) = match text.strip_suffix("am") {
        Some(t) => (t.trim(), 0u8),
        None => match text.strip_suffix("pm") {
            Some(t) => (t.trim(), 12u8),
            None => (text, 0u8),
        },
    };
    let is_twelve_hour = meridiem != 0 || text.ends_with("am") || text.ends_with("pm");

    if let Some((h, m)) = time_part.split_once(':') {
        let mut hour: u8 = h.trim().parse().ok()?;
        let minute: u8 = m.trim().parse().ok()?;
        if minute > 59 {
            return None;
        }
        if is_twelve_hour {
            if hour == 0 || hour > 12 {
                return None;
            }
            hour = hour % 12 + meridiem;
        } else if hour > 23 {
            return None;
        }
        return Some(When::Clock(hour, minute));
    }

    // A bare hour: "2am", "8pm".
    if let Ok(mut hour) = time_part.parse::<u8>() {
        if is_twelve_hour {
            if hour == 0 || hour > 12 {
                return None;
            }
            hour = hour % 12 + meridiem;
        } else if hour > 23 {
            return None;
        } else {
            return Some(When::Clock(hour, 0));
        }
        return Some(When::Clock(hour, 0));
    }

    None
}

/// Reads how the schedule repeats out of the phrase.
fn parse_recurrence(phrase: &str) -> Result<Recurrence, String> {
    // An interval in hours or minutes lives in the time component itself, so
    // there is nothing further to decide about how often it repeats.
    if let Some((_, unit)) = capture_interval(phrase) {
        if unit == "hours" || unit == "minutes" {
            return Ok(Recurrence::Interval);
        }
    }

    // Named days: "on sundays", "every monday", "mondays at 8am".
    let mut days: Vec<&'static str> = Vec::new();
    for word in phrase.split(|c: char| !c.is_ascii_alphabetic()) {
        if let Some(spec) = weekday_spec(word) {
            if !days.contains(&spec) {
                days.push(spec);
            }
        }
    }
    if !days.is_empty() {
        return Ok(Recurrence::Weekdays(days));
    }

    // "every N days", otherwise daily.
    if let Some((n, unit)) = capture_interval(phrase) {
        if unit == "days" {
            return Ok(Recurrence::EveryDays(n.max(1)));
        }
    }

    if phrase.contains("daily") || phrase.contains("every day") || phrase.contains("nightly") {
        return Ok(Recurrence::EveryDays(1));
    }
    if phrase.contains("weekly") || phrase.contains("every week") {
        return Ok(Recurrence::Weekdays(vec!["Mon"]));
    }
    if phrase.contains("monthly") || phrase.contains("every month") {
        return Ok(Recurrence::EveryDays(30));
    }

    // A bare clock time with no other cue means daily.
    Ok(Recurrence::EveryDays(1))
}

/// Finds the first "every <number> <unit>" in the phrase.
///
/// Returns the number and which unit family it was in, so the caller can treat
/// days (a recurrence) separately from hours and minutes (a time).
fn capture_interval(phrase: &str) -> Option<(u32, &'static str)> {
    let words: Vec<&str> = phrase.split_whitespace().collect();
    for w in 0..words.len().saturating_sub(2) {
        if words[w] != "every" {
            continue;
        }
        let Ok(n) = words[w + 1].parse::<u32>() else {
            continue;
        };
        let unit = words.get(w + 2).copied().unwrap_or("");
        if unit == "day" || unit == "days" {
            return Some((n, "days"));
        }
        if unit == "hour" || unit == "hours" {
            return Some((n, "hours"));
        }
        if unit == "minute" || unit == "minutes" {
            return Some((n, "minutes"));
        }
    }
    None
}

/// The text after `marker`, up to the next sentence-ish boundary.
fn capture_after(phrase: &str, marker: &str) -> Option<String> {
    let idx = phrase.find(marker)?;
    let rest = &phrase[idx + marker.len()..];
    // Stop at the next preposition or comma, which ends the time expression.
    let end = rest
        .find(',')
        .or_else(|| rest.find(" on "))
        .unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(phrase: &str) -> MaintenanceSchedule {
        parse_schedule(phrase).unwrap_or_else(|e| panic!("{phrase:?} should parse: {e}"))
    }

    fn expect_err(phrase: &str) -> String {
        parse_schedule(phrase).expect_err(&format!("{phrase:?} should be refused"))
    }

    #[test]
    fn test_daily_clock_time() {
        let s = parse("every day at 2am");
        assert_eq!(s.on_calendar, "*-*-* 02:00:00");
        assert_eq!(s.human_summary, "every day at 02:00");
    }

    #[test]
    fn test_bare_clock_time_defaults_to_daily() {
        assert_eq!(parse("at 7:30").on_calendar, "*-*-* 07:30:00");
        assert_eq!(parse("19:00").on_calendar, "*-*-* 19:00:00");
    }

    #[test]
    fn test_pm_and_am_are_converted() {
        // 12-hour input must become systemd's 24-hour form.
        assert_eq!(parse("at 2pm").on_calendar, "*-*-* 14:00:00");
        assert_eq!(parse("at 12am").on_calendar, "*-*-* 00:00:00");
        assert_eq!(parse("at 12pm").on_calendar, "*-*-* 12:00:00");
        assert_eq!(parse("at 9:15 pm").on_calendar, "*-*-* 21:15:00");
    }

    #[test]
    fn test_invalid_times_are_refused() {
        // A wrong time must not become a wrong timer.
        expect_err("at 25:00");
        expect_err("at 99am");
        expect_err("at 5:70");
        expect_err("at 13pm");
        expect_err("every 0 hours");
        expect_err("some time tomorrow");
        expect_err("");
    }

    #[test]
    fn test_named_weekday() {
        let s = parse("every Sunday at 2am");
        assert_eq!(s.on_calendar, "Sun *-*-* 02:00:00");
        assert_eq!(s.human_summary, "every Sun at 02:00");
    }

    #[test]
    fn test_multiple_weekdays() {
        let s = parse("mondays and fridays at 8am");
        assert_eq!(s.on_calendar, "Mon,Fri *-*-* 08:00:00");
        assert_eq!(s.human_summary, "every Mon and Fri at 08:00");
    }

    #[test]
    fn test_weekend_shortcut() {
        assert_eq!(
            parse("every weekend at 3am").on_calendar,
            "Sat,Sun *-*-* 03:00:00"
        );
    }

    #[test]
    fn test_hour_interval() {
        let s = parse("every 6 hours");
        assert_eq!(s.on_calendar, "*-*-* 00/06:00:00");
        assert_eq!(s.human_summary, "every 6 hours");
    }

    #[test]
    fn test_minute_interval() {
        let s = parse("every 30 minutes");
        assert_eq!(s.on_calendar, "*-*-* *:0/30:00");
        assert_eq!(s.human_summary, "every 30 minutes");
    }

    #[test]
    fn test_interval_wins_over_a_weekday_word() {
        // "every 6 hours" contains "every" and a number but must not read as a
        // weekday or a day count.
        let s = parse("every 6 hours");
        assert_eq!(s.on_calendar, "*-*-* 00/06:00:00");
    }

    #[test]
    fn test_every_n_days() {
        assert_eq!(
            parse("every 3 days at 4am").on_calendar,
            "*-*-01/03 04:00:00"
        );
        assert_eq!(parse("every day at 1am").on_calendar, "*-*-* 01:00:00");
    }

    #[test]
    fn test_weekly_and_monthly_words() {
        assert_eq!(parse("weekly at 3am").on_calendar, "Mon *-*-* 03:00:00");
        assert_eq!(parse("monthly at 3am").on_calendar, "*-*-01/30 03:00:00");
    }

    #[test]
    fn test_source_phrase_is_kept() {
        let s = parse("  Every Sunday at 2am  ");
        assert_eq!(s.source_phrase, "Every Sunday at 2am");
    }

    #[test]
    fn test_realistic_maintenance_phrases() {
        let cases = [
            ("clean my caches every Sunday at 2am", "Sun *-*-* 02:00:00"),
            ("scan for junk daily at 6:30", "*-*-* 06:30:00"),
            ("purge orphans every monday at 9am", "Mon *-*-* 09:00:00"),
            ("refresh package lists every 6 hours", "*-*-* 00/06:00:00"),
            ("run a health check every day at midnight", "*-*-* 00:00:00"),
        ];
        for (phrase, want) in cases {
            assert_eq!(parse(phrase).on_calendar, want, "phrase: {phrase}");
        }
    }
}
