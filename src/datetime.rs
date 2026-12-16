//! Pure-Rust UTC date and time native module (`import datetime`).
//!
//! Uses exact proleptic Gregorian calendar conversions (Howard Hinnant's civil
//! calendar formulas) with zero external crate dependencies.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::interpreter::RuntimeError;
use crate::value::Value;

const SECS_PER_DAY: i64 = 86_400;

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as f64)
        .unwrap_or(0.0)
}

pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

pub fn now_iso() -> String {
    format_iso_from_secs(now_secs() as i64)
}

/// Converts a civil UTC date `(year, month 1..=12, day 1..=31)` to days since 1970-01-01.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64; // [0, 399]
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe as i64 - 719_468
}

/// Converts days since 1970-01-01 to civil UTC `(year, month 1..=12, day 1..=31)`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn weekday_name(days_since_epoch: i64) -> &'static str {
    // 1970-01-01 was a Thursday (index 4 where Sun=0..Sat=6)
    let idx = (days_since_epoch + 4).rem_euclid(7);
    match idx {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    }
}

fn split_timestamp(unix_secs: i64) -> (i64, u32, u32, u32, u32, u32, &'static str) {
    let days = unix_secs.div_euclid(SECS_PER_DAY);
    let rem = unix_secs.rem_euclid(SECS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let hour = (rem / 3600) as u32;
    let minute = ((rem % 3600) / 60) as u32;
    let second = (rem % 60) as u32;
    let weekday = weekday_name(days);
    (year, month, day, hour, minute, second, weekday)
}

pub fn format_iso_from_secs(unix_secs: i64) -> String {
    let (y, m, d, hh, mm, ss, _) = split_timestamp(unix_secs);
    if y < 0 {
        format!(
            "-{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            -y, m, d, hh, mm, ss
        )
    } else {
        format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, m, d, hh, mm, ss)
    }
}

pub fn parts_value(unix_secs: i64) -> Value {
    let (y, m, d, hh, mm, ss, wd) = split_timestamp(unix_secs);
    Value::new_dict(vec![
        ("year".to_string(), Value::Number(y as f64)),
        ("month".to_string(), Value::Number(m as f64)),
        ("day".to_string(), Value::Number(d as f64)),
        ("hour".to_string(), Value::Number(hh as f64)),
        ("minute".to_string(), Value::Number(mm as f64)),
        ("second".to_string(), Value::Number(ss as f64)),
        ("weekday".to_string(), Value::String(wd.to_string())),
    ])
}

#[allow(clippy::too_many_arguments)]
pub fn from_parts(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    line: usize,
    column: usize,
) -> Result<i64, RuntimeError> {
    let err = |msg: String| RuntimeError {
        message: msg,
        line,
        column,
    };
    if !(1..=12).contains(&month) {
        return Err(err(format!(
            "datetime.from_parts() month must be 1..=12, got {}.",
            month
        )));
    }
    let max_day = days_in_month(year, month as u32) as i64;
    if !(1..=max_day).contains(&day) {
        return Err(err(format!(
            "datetime.from_parts() day {} is out of range 1..={} for {:04}-{:02}.",
            day, max_day, year, month
        )));
    }
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=59).contains(&second) {
        return Err(err(format!(
            "datetime.from_parts() invalid time {:02}:{:02}:{:02}.",
            hour, minute, second
        )));
    }
    let days = days_from_civil(year, month as u32, day as u32);
    Ok(days * SECS_PER_DAY + hour * 3600 + minute * 60 + second)
}

/// Parses ISO-8601 UTC / offset strings:
/// - `"YYYY-MM-DD"`
/// - `"YYYY-MM-DDTHH:MM:SSZ"` or `"YYYY-MM-DD HH:MM:SS"`
/// - `"YYYY-MM-DDTHH:MM:SS+HH:MM"` / `"-HH:MM"`
pub fn parse_iso(raw: &str, line: usize, column: usize) -> Result<i64, RuntimeError> {
    let err = |msg: &str| RuntimeError {
        message: format!("datetime.parse_iso('{}') failed: {}", raw, msg),
        line,
        column,
    };
    let s = raw.trim();
    if s.len() < 10 {
        return Err(err("expected at least 'YYYY-MM-DD'."));
    }

    let (date_part, rest) = match s.find(['T', 't', ' ']) {
        Some(idx) => (&s[..idx], Some(&s[idx + 1..])),
        None => (s, None),
    };

    let d_parts: Vec<&str> = date_part.split('-').collect();
    if d_parts.len() != 3 {
        return Err(err("invalid date format (expected YYYY-MM-DD)."));
    }
    let year = d_parts[0]
        .parse::<i64>()
        .map_err(|_| err("invalid year."))?;
    let month = d_parts[1]
        .parse::<i64>()
        .map_err(|_| err("invalid month."))?;
    let day = d_parts[2].parse::<i64>().map_err(|_| err("invalid day."))?;

    let (hour, minute, second, tz_offset_secs) = if let Some(time_raw) = rest {
        let mut t = time_raw.trim();
        let mut tz_secs: i64 = 0;

        if let Some(stripped) = t.strip_suffix(['Z', 'z']) {
            t = stripped;
        } else if let Some(sign_idx) = t.rfind(['+', '-']) {
            let sign = if t.as_bytes()[sign_idx] == b'+' {
                1
            } else {
                -1
            };
            let off_str = &t[sign_idx + 1..];
            let (oh, om) = match off_str.split_once(':') {
                Some((h, m)) => (
                    h.parse::<i64>()
                        .map_err(|_| err("invalid timezone offset hour."))?,
                    m.parse::<i64>()
                        .map_err(|_| err("invalid timezone offset minute."))?,
                ),
                None if off_str.len() == 4 => (
                    off_str[..2]
                        .parse::<i64>()
                        .map_err(|_| err("invalid timezone offset hour."))?,
                    off_str[2..]
                        .parse::<i64>()
                        .map_err(|_| err("invalid timezone offset minute."))?,
                ),
                _ => return Err(err("invalid timezone offset (expected +HH:MM or -HH:MM).")),
            };
            if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
                return Err(err("timezone offset out of range."));
            }
            tz_secs = sign * (oh * 3600 + om * 60);
            t = &t[..sign_idx];
        }

        // Strip optional fractional seconds (e.g. `.123`)
        let t_no_frac = t.split('.').next().unwrap_or(t);
        let t_parts: Vec<&str> = t_no_frac.split(':').collect();
        if t_parts.len() != 3 {
            return Err(err("invalid time format (expected HH:MM:SS)."));
        }
        let hh = t_parts[0]
            .parse::<i64>()
            .map_err(|_| err("invalid hour."))?;
        let mm = t_parts[1]
            .parse::<i64>()
            .map_err(|_| err("invalid minute."))?;
        let ss = t_parts[2]
            .parse::<i64>()
            .map_err(|_| err("invalid second."))?;
        (hh, mm, ss, tz_secs)
    } else {
        (0, 0, 0, 0)
    };

    let utc_secs = from_parts(year, month, day, hour, minute, second, line, column)?;
    Ok(utc_secs - tz_offset_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_iso_and_leap_years() {
        assert_eq!(format_iso_from_secs(0), "1970-01-01T00:00:00Z");
        let ts = parse_iso("2024-02-29T12:34:56Z", 1, 1).unwrap();
        assert_eq!(format_iso_from_secs(ts), "2024-02-29T12:34:56Z");

        // Offset +08:00 (Manila) converts accurately to UTC
        let manila = parse_iso("2026-12-15T20:00:00+08:00", 1, 1).unwrap();
        assert_eq!(format_iso_from_secs(manila), "2026-12-15T12:00:00Z");

        // Invalid non-leap Feb 29 rejected
        assert!(parse_iso("2025-02-29", 1, 1).is_err());
    }
}
