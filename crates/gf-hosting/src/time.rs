//! The services' timestamps as Unix seconds.

/// Reads an RFC 3339 time (`2026-12-23T09:30:00.123+09:00`). `None` when it
/// is not one.
pub fn unix_seconds(text: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| {
        text.get(range)
            .filter(|part| part.bytes().all(|b| b.is_ascii_digit()))?
            .parse::<i64>()
            .ok()
    };
    let separators = [(4, b'-'), (7, b'-'), (13, b':'), (16, b':')];
    let bytes = text.as_bytes();
    if separators.iter().any(|(i, c)| bytes.get(*i) != Some(c))
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
    {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let zone = text.get(19..)?;
    let zone = zone.strip_prefix('.').map_or(zone, |rest| {
        rest.trim_start_matches(|c: char| c.is_ascii_digit())
    });
    let offset = match zone.as_bytes() {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, rest @ ..] => {
            let digits: Vec<u8> = [*h1, *h2]
                .into_iter()
                .chain(rest.iter().copied().filter(|b| *b != b':'))
                .collect();
            let digits: i64 = std::str::from_utf8(&digits)
                .ok()
                .filter(|d| d.len() == 4 && d.bytes().all(|b| b.is_ascii_digit()))?
                .parse()
                .ok()?;
            let seconds = (digits / 100 * 60 + digits % 100) * 60;
            if *sign == b'-' { -seconds } else { seconds }
        }
        _ => return None,
    };
    // Days since 1970 of a Gregorian date, counting years from March so
    // that the leap day comes last (Howard Hinnant's days_from_civil).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_services_times_are_read() {
        for (text, seconds) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:00:00Z", 951_825_600),
            ("2017-04-29T08:46:00Z", 1_493_455_560),
            ("2017-04-29T17:46:00.123+09:00", 1_493_455_560),
            ("2017-04-29T03:16:00-0530", 1_493_455_560),
        ] {
            assert_eq!(unix_seconds(text), Some(seconds), "{text}");
        }
    }

    #[test]
    fn anything_else_is_not_a_time() {
        for text in [
            "",
            "2017-04-29",
            "2017-13-29T08:46:00Z",
            "2017-04-29T08:46:00",
            "한국어로 쓴 시간이다",
        ] {
            assert_eq!(unix_seconds(text), None, "{text}");
        }
    }
}
