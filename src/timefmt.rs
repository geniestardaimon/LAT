use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn parse(input: &str) -> Result<Duration, String> {
    let mut rest = input.trim();
    if rest.is_empty() {
        return Err("empty duration".to_owned());
    }
    let mut total = Duration::ZERO;
    while !rest.is_empty() {
        let number_len = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .count();
        if number_len == 0 {
            return Err(format!("invalid duration '{input}'"));
        }
        let (number, tail) = rest.split_at(number_len);
        if number.starts_with('.') || number.ends_with('.') || number.matches('.').count() > 1 {
            return Err(format!("invalid duration '{input}'"));
        }
        let value: f64 = number
            .parse()
            .map_err(|_| format!("invalid duration '{input}'"))?;
        if !value.is_finite() || value < 0.0 || value > 1e12 {
            return Err(format!("invalid duration '{input}'"));
        }
        let unit_len = tail.chars().take_while(|c| c.is_ascii_alphabetic()).count();
        let (unit, tail) = tail.split_at(unit_len);
        let seconds = match unit {
            "ns" => value / 1_000_000_000.0,
            "us" => value / 1_000_000.0,
            "ms" => value / 1_000.0,
            "s" | "" => value,
            "m" | "min" => value * 60.0,
            "h" => value * 3_600.0,
            "d" => value * 86_400.0,
            _ => return Err(format!("unknown duration unit '{unit}'")),
        };
        total = total
            .checked_add(Duration::from_secs_f64(seconds))
            .ok_or_else(|| format!("duration '{input}' is too long"))?;
        // The guard still caps ordinary runs at 600 s; --unlimited may ask
        // for a long soak, so the parser ceiling is a week rather than a day.
        if total > Duration::from_secs(7 * 86_400) {
            return Err(format!("duration '{input}' exceeds 7 days"));
        }
        rest = tail.trim_start();
    }
    Ok(total)
}

pub fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs_f64();
    if seconds >= 3_600.0 && seconds % 3_600.0 == 0.0 {
        format!("{}h", seconds / 3_600.0)
    } else if seconds >= 60.0 && seconds % 60.0 == 0.0 {
        format!("{}m", seconds / 60.0)
    } else if seconds.fract() == 0.0 {
        format!("{seconds:.0}s")
    } else if duration.as_millis() == 0 {
        format!("{}us", duration.as_micros())
    } else {
        format!("{}ms", duration.as_millis())
    }
}

pub fn format_rfc3339(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let days = (seconds / 86_400) as i64;
    let rem = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

// sade / days-to-date algorithm by Howard Hinnant, public domain
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_units() {
        assert_eq!(parse("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse("2s").unwrap(), Duration::from_secs(2));
        assert_eq!(parse("1m30s").unwrap(), Duration::from_secs(90));
        assert_eq!(parse("1.5s").unwrap(), Duration::from_millis(1500));
        assert_eq!(parse("10").unwrap(), Duration::from_secs(10));
        assert!(parse("10x").is_err());
        assert!(parse("").is_err());
        assert!(parse("..5s").is_err());
        assert!(parse("5..s").is_err());
        assert!(parse("5s.").is_err());
    }

    #[test]
    fn formats_round_trip_units() {
        assert_eq!(format_duration(Duration::from_secs(10)), "10s");
        assert_eq!(format_duration(Duration::from_secs(3600)), "1h");
        assert_eq!(format_duration(Duration::from_millis(1500)), "1500ms");
        assert_eq!(format_duration(Duration::from_micros(500)), "500us");
        assert!(parse("2d").is_ok());
        assert!(parse("8d").is_err());
    }

    #[test]
    fn rejects_overflowing_duration_sequences() {
        let huge = "1000000000000d".repeat(250);
        assert!(parse(&huge).is_err());
        assert_eq!(parse("1m30s").unwrap(), Duration::from_secs(90));
    }

    #[test]
    fn rfc3339_matches_known_epochs() {
        assert_eq!(format_rfc3339(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_rfc3339(UNIX_EPOCH + Duration::from_secs(1_800_000_000)),
            "2027-01-15T08:00:00Z"
        );
    }
}
