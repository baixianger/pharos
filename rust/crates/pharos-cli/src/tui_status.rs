//! Small, presentation-only status helpers. The caller retains raw diagnostics.
use chrono::{DateTime, FixedOffset, Local, TimeZone};

fn parse(value: &str) -> Option<DateTime<FixedOffset>> {
    // RFC 3339 -00:00 means the sender does not know the offset.
    if value.trim().ends_with("-00:00") {
        return None;
    }
    DateTime::parse_from_rfc3339(value.trim()).ok()
}

/// Recent timestamps use the viewer's time zone. Invalid or offset-unknown input
/// is not silently treated as a local time; the exact input belongs in Details.
pub(crate) fn relative_time(raw: Option<&str>) -> String {
    let Some(value) = raw.and_then(parse) else {
        return "—".into();
    };
    relative_at(value.with_timezone(&Local), Local::now())
}

fn relative_at<T: TimeZone>(value: DateTime<T>, now: DateTime<T>) -> String
where
    T::Offset: std::fmt::Display,
{
    let seconds = (now.timestamp() - value.timestamp()).max(0);
    if value.timestamp() <= now.timestamp() && seconds < 60 {
        return "Just now".into();
    }
    if value.timestamp() <= now.timestamp() && seconds < 3600 {
        return format!("{} min ago", seconds / 60);
    }
    if value.date_naive() == now.date_naive() {
        return format!("Today {}", value.format("%H:%M"));
    }
    if now.date_naive().pred_opt() == Some(value.date_naive()) {
        return format!("Yesterday {}", value.format("%H:%M"));
    }
    value.format("%Y-%m-%d %H:%M").to_string()
}

/// A reset describes a future event, not the age of an observation.
pub(crate) fn reset_time(raw: Option<&str>) -> String {
    let Some(value) = raw.and_then(parse) else {
        return "—".into();
    };
    reset_at(value.with_timezone(&Local), Local::now())
}

fn reset_at<T: TimeZone>(value: DateTime<T>, now: DateTime<T>) -> String
where
    T::Offset: std::fmt::Display,
{
    let day = if value.date_naive() == now.date_naive() {
        format!("Today {}", value.format("%H:%M"))
    } else if now.date_naive().succ_opt() == Some(value.date_naive()) {
        format!("Tomorrow {}", value.format("%H:%M"))
    } else {
        value.format("%Y-%m-%d %H:%M").to_string()
    };
    let seconds = value.timestamp() - now.timestamp();
    if seconds <= 0 {
        return day;
    }
    let mins = (seconds + 59) / 60;
    let remaining = if mins < 60 {
        format!("{mins}m")
    } else if mins < 1440 {
        format!("{}h {}m", mins / 60, mins % 60)
    } else {
        format!("{}d {}h", mins / 1440, (mins % 1440) / 60)
    };
    format!("{day} · in {remaining}")
}

/// Only structured, established kinds are mapped. Unknown errors never imply a
/// particular cause or action, and mutations with unknown outcome are distinct.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ErrorKind {
    Authentication,
    Forbidden,
    NotFound,
    Unsupported,
    Offline,
    TimedOut,
    Stale,
    InvalidResponse,
    OutcomeUnknown,
    Other,
}

pub(crate) fn error_title(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Authentication => "Sign-in required",
        ErrorKind::Forbidden => "Access denied",
        ErrorKind::NotFound => "Not found",
        ErrorKind::Unsupported => "Not available on this Node",
        ErrorKind::Offline => "Connection unavailable",
        ErrorKind::TimedOut => "Request timed out",
        ErrorKind::Stale => "List changed · refresh",
        ErrorKind::InvalidResponse => "Response unavailable",
        ErrorKind::OutcomeUnknown => "Result unknown · check before retrying",
        ErrorKind::Other => "Unable to complete",
    }
}

/// Converts only exact HTTP statuses with established meanings. The caller must
/// pass `uncertain_write` for requests whose effect may have happened already.
pub(crate) fn http_error(status: u16, uncertain_write: bool) -> ErrorKind {
    if uncertain_write {
        return ErrorKind::OutcomeUnknown;
    }
    match status {
        401 => ErrorKind::Authentication,
        403 => ErrorKind::Forbidden,
        404 => ErrorKind::NotFound,
        408 => ErrorKind::TimedOut,
        501 => ErrorKind::Unsupported,
        _ => ErrorKind::Other,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeliveryState {
    Sending,
    Accepted,
    Queued,
    Completed,
    Failed,
    Unknown,
}
pub(crate) fn delivery_title(state: DeliveryState) -> &'static str {
    match state {
        DeliveryState::Sending => "Sending…",
        DeliveryState::Accepted => "Accepted",
        DeliveryState::Queued => "Queued",
        DeliveryState::Completed => "Completed",
        DeliveryState::Failed => "Failed",
        DeliveryState::Unknown => "Result unknown · check before retrying",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(s: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(s).unwrap()
    }
    #[test]
    fn recent_and_reset_are_different_and_use_supplied_local_dates() {
        let now = stamp("2026-12-06T00:10:00+01:00");
        assert_eq!(
            relative_at(stamp("2026-12-06T00:09:30+01:00"), now),
            "Just now"
        );
        assert_eq!(
            relative_at(stamp("2026-12-06T00:05:00+01:00"), now),
            "5 min ago"
        );
        assert_eq!(
            relative_at(stamp("2026-12-05T22:00:00+01:00"), now),
            "Yesterday 22:00"
        );
        assert_eq!(
            reset_at(stamp("2026-12-07T01:10:00+01:00"), now),
            "Tomorrow 01:10 · in 1d 1h"
        );
        assert_eq!(
            reset_at(stamp("2026-12-06T00:11:00+01:00"), now),
            "Today 00:11 · in 1m"
        );
        assert!(parse("2026-12-06T00:00:00-00:00").is_none());
        assert!(parse("not a date").is_none());
    }
    #[test]
    fn unknown_and_queued_are_never_reported_as_success_or_sign_in() {
        assert_eq!(http_error(502, false), ErrorKind::Other);
        assert_eq!(http_error(401, true), ErrorKind::OutcomeUnknown);
        assert_ne!(
            delivery_title(DeliveryState::Queued),
            delivery_title(DeliveryState::Completed)
        );
        assert_ne!(
            error_title(ErrorKind::Other),
            error_title(ErrorKind::Authentication)
        );
    }
}
