//! Times as text: ISO 8601 in UTC for the timeline, and the local clock time for the labels of snapshots.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The time now in UTC, as `2026-01-02T03:04:05Z`.
pub fn now() -> String {
    iso(SystemTime::now(), false)
}

/// A time in UTC, as `2026-01-02T03:04:05Z`, or with milliseconds as `2026-01-02T03:04:05.678Z`.
pub fn iso(time: SystemTime, millis: bool) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // The civil date from the days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let clock = format!("{:02}:{:02}:{:02}", rest / 3_600, rest % 3_600 / 60, rest % 60);
    let fraction = if millis { format!(".{:03}", since.subsec_millis()) } else { String::new() };
    format!("{year:04}-{month:02}-{day:02}T{clock}{fraction}Z")
}

/// The time of `2026-01-02T03:04:05Z` (with or without a fraction of a second). `None` for another form.
pub fn parse_iso(text: &str) -> Option<SystemTime> {
    let text = text.strip_suffix('Z')?;
    let (date, clock) = text.split_once('T')?;
    let mut date = date.splitn(3, '-').map(str::parse::<i64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut clock = clock.splitn(3, ':').map(str::parse::<u64>);
    let (hour, minute, second) = (clock.next()?.ok()?, clock.next()?.ok()?, clock.next()?.ok()?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // The days since 1970-01-01 from the civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = u64::try_from(era * 146_097 + doe - 719_468).ok()?;
    let millis = if fraction.is_empty() { 0 } else { format!("{fraction:0<3}")[..3].parse::<u64>().ok()? };
    let secs = days * 86_400 + hour * 3_600 + minute * 60 + second;
    Some(UNIX_EPOCH + Duration::from_secs(secs) + Duration::from_millis(millis))
}

/// The local clock time of `time`, as `14:05:09`. In UTC where the local time zone is not known.
pub fn local_clock(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    #[cfg(unix)]
    {
        let t = secs as libc::time_t;
        // SAFETY: localtime_r reads t and writes only into tm, which lives on this stack frame.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec);
        }
    }
    let rest = secs % 86_400;
    format!("{:02}:{:02}:{:02}", rest / 3_600, rest % 3_600 / 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times_go_both_ways() {
        let t = UNIX_EPOCH + Duration::from_millis(1_798_765_432_123);
        assert_eq!(iso(t, true), "2027-01-01T01:03:52.123Z");
        assert_eq!(iso(t, false), "2027-01-01T01:03:52Z");
        assert_eq!(parse_iso("2027-01-01T01:03:52.123Z"), Some(t));
        assert_eq!(parse_iso("2027-01-01T01:03:52.123456Z"), Some(t));
        assert_eq!(parse_iso("2027-01-01T01:03:52Z"), Some(t - Duration::from_millis(123)));
        assert_eq!(parse_iso("2024-02-29T00:00:00Z").map(|t| iso(t, false)).as_deref(), Some("2024-02-29T00:00:00Z"));
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(UNIX_EPOCH));
        for bad in ["", "2027-01-01T01:03:52", "2027-13-01T00:00:00Z", "2027-01-01 01:43:52Z", "x-1-1T0:0:0Z"] {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_local_clock_has_hours_minutes_and_seconds() {
        let clock = local_clock(SystemTime::now());
        assert_eq!(clock.len(), 8);
        assert_eq!(clock.matches(':').count(), 2);
    }
}
