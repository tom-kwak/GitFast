//! Text formatting for display (dates, paths, durations). Dependency-free.

use std::borrow::Cow;
use std::path::Path;
use std::time::Duration;

use gf_core::model::Timestamp;

/// `2024-01-31 09:05` in the timestamp's own UTC offset (as `git log` shows).
pub fn datetime(ts: Timestamp) -> String {
    let local = ts.seconds + i64::from(ts.offset_minutes) * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60
    )
}

/// Days since 1970-01-01 → (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    // Both values are small and non-negative by construction.
    (
        y,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// Compact age for labels: `now`, `45s`, `5m`, `3h`, `2d`, `6w`, `3mo`, `2y`.
pub fn age(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..10 => "now".into(),
        10..60 => format!("{s}s"),
        60..3_600 => format!("{}m", s / 60),
        3_600..86_400 => format!("{}h", s / 3_600),
        86_400..1_209_600 => format!("{}d", s / 86_400),
        1_209_600..5_184_000 => format!("{}w", s / 604_800),
        5_184_000..31_536_000 => format!("{}mo", s / 2_592_000),
        _ => format!("{}y", s / 31_536_000),
    }
}

/// `12ms`, `1.4s`, `2m03s`.
pub fn duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", d.as_secs_f64())
    } else {
        format!("{}m{:02}s", d.as_secs() / 60, d.as_secs() % 60)
    }
}

/// Time spent: `45s`, `12m`, `3h05m`.
pub fn span(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3_600 => format!("{}m", s / 60),
        _ => format!("{}h{:02}m", s / 3_600, s % 3_600 / 60),
    }
}

/// A large count, short: `950`, `12K`, `1.2M`.
pub fn amount(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}K", n / 1_000),
        _ => format!("{}.{}M", n / 1_000_000, n % 1_000_000 / 100_000),
    }
}

/// A path inside the repository as git writes it: `/` between folders on
/// every platform (`Path::join` puts `\` on Windows).
pub fn repo_path(path: &Path) -> String {
    let mut out = String::new();
    for (i, part) in path.components().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(&part.as_os_str().to_string_lossy());
    }
    out
}

/// Replaces the home directory prefix with `~`.
/// `1 commit`, `3 commits`: a count with its noun, no `(s)`.
pub fn count(n: impl Into<u64>, noun: &str) -> String {
    match n.into() {
        1 => format!("1 {noun}"),
        n => format!("{n} {noun}s"),
    }
}

pub fn tilde(path: &Path) -> String {
    if let Some(home) = crate::platform::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display());
    }
    path.display().to_string()
}

/// Expands a leading `~` in user-typed paths (`~/x`; also `~\x` on Windows).
pub fn expand_tilde(input: &str) -> std::path::PathBuf {
    use crate::platform::is_path_sep;
    match (input.strip_prefix('~'), crate::platform::home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(is_path_sep) => {
            home.join(rest.trim_start_matches(is_path_sep))
        }
        _ => input.into(),
    }
}

/// Truncates to `max` characters with a trailing `…`.
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Shortens a path to `max` characters by dropping whole leading folders
/// (`…/gf-worktrees/<branch>`), so the end, which tells paths apart, stays.
pub fn truncate_front(s: &str, max: usize) -> String {
    let len = s.chars().count();
    if len <= max {
        return s.to_owned();
    }
    let keep = max.saturating_sub(1);
    let tail: String = s.chars().skip(len - keep).collect();
    // Start at a separator when there is one, so no folder is cut in half.
    let tail = match tail.find(crate::platform::is_path_sep) {
        Some(at) if at + 1 < tail.len() => &tail[at..],
        _ => tail.as_str(),
    };
    format!("…{tail}")
}

/// Truncates to `max` display columns (wide characters count two) with a
/// trailing `…`, so monospace columns line up.
pub fn truncate_columns(s: &str, max: usize) -> String {
    use crate::widgets::virtual_list::{char_columns, columns};
    if columns(s) <= max {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = char_columns(c);
        if used + w > max.saturating_sub(1) {
            break;
        }
        used += w;
        out.push(c);
    }
    out.push('…');
    out
}

/// [`truncate_columns`] for a proportional font: `width` gives how many
/// columns a letter takes.
pub fn truncate_measured(s: &str, max: f32, width: impl Fn(char) -> f32) -> String {
    if s.chars().map(&width).sum::<f32>() <= max {
        return s.to_owned();
    }
    let room = max - width('…');
    let mut used = 0.0;
    let mut out: String = s
        .chars()
        .take_while(|&c| {
            used += width(c);
            used <= room
        })
        .collect();
    out.push('…');
    out
}

/// A line of file content ready to draw: tabs expanded, the line's own
/// trailing `\r` (CRLF files) dropped, other control characters shown as
/// their Unicode pictures (`␜`, `␍` …).
///
/// Drawn raw, line and paragraph separators (`\r`, `\x1c`–`\x1e`, U+0085,
/// U+2028/9) split one line into several bidi paragraphs, and cosmic-text
/// panics when they differ in direction — a blamed binary file or a
/// right-to-left text file with CRLF endings crashed the whole app.
pub fn code_line(s: &str) -> Cow<'_, str> {
    code_text(s.strip_suffix('\r').unwrap_or(s))
}

/// [`code_line`] for a piece of a line (a highlighted span): keeps `\r`
/// visible wherever it is.
pub fn code_text(s: &str) -> Cow<'_, str> {
    let Some(first) =
        s.find(|c: char| c.is_ascii_control() || matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}'))
    else {
        return Cow::Borrowed(s);
    };
    let mut out = String::with_capacity(s.len());
    out.push_str(&s[..first]);
    for c in s[first..].chars() {
        match c {
            '\t' => out.push_str("    "),
            '\0'..='\x1f' => {
                out.push(char::from_u32(0x2400 + u32::from(c)).unwrap_or('\u{fffd}'));
            }
            '\x7f' => out.push('␡'),
            '\u{85}' | '\u{2028}' | '\u{2029}' => out.push('␤'),
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// `512 bytes`, `12.3 KiB`, `4.0 MiB`.
pub fn bytes(n: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let size = n as f64 / 1024.0;
    if n < 1024 {
        count(n, "byte")
    } else if size < 1024.0 {
        format!("{size:.1} KiB")
    } else {
        format!("{:.1} MiB", size / 1024.0)
    }
}

/// The changed bytes in `a` after removing the common prefix and suffix.
pub fn changed_range(a: &str, b: &str) -> std::ops::Range<usize> {
    let prefix = a
        .chars()
        .zip(b.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let suffix = a[prefix..]
        .chars()
        .rev()
        .zip(b[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    prefix..a.len() - suffix
}

/// `s` with its first letter in upper case: `claude` → `Claude`.
pub fn capitalized(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_was_spent_is_told_short() {
        let of = |s| span(Duration::from_secs(s));
        assert_eq!([of(45), of(725), of(11_100)], ["45s", "12m", "3h05m"]);
        let all = [amount(950), amount(12_900), amount(1_290_000)];
        assert_eq!(all, ["950", "12K", "1.2M"]);
    }

    #[test]
    fn a_name_starts_with_a_capital() {
        assert_eq!(super::capitalized("claude"), "Claude");
        assert_eq!(super::capitalized(""), "");
    }

    #[test]
    fn counts_say_one_or_many() {
        assert_eq!(super::count(1u32, "commit"), "1 commit");
        assert_eq!(super::count(0u32, "worktree"), "0 worktrees");
        assert_eq!(super::count(3usize as u64, "change"), "3 changes");
    }

    use super::*;

    #[test]
    fn inline_change_ranges_respect_utf8_and_empty_sides() {
        let before = "let 한도 = 이전값;";
        let after = "let 한도 = 새값;";
        assert_eq!(&before[changed_range(before, after)], "이전");
        assert_eq!(&after[changed_range(after, before)], "새");
        assert_eq!(changed_range("", "removed"), 0..0);
    }

    #[test]
    fn truncate_columns_counts_wide_characters_twice() {
        assert_eq!(truncate_columns("abcdef", 6), "abcdef");
        assert_eq!(truncate_columns("abcdefg", 6), "abcde…");
        // 한글 is two columns a character: 2 + 2 fit in 5 with the `…`.
        assert_eq!(truncate_columns("한글커밋", 5), "한글…");
        assert_eq!(truncate_columns("한글커밋", 8), "한글커밋");
    }

    #[test]
    fn code_lines_have_no_control_characters() {
        assert_eq!(code_line("a\tb\r"), "a    b");
        assert_eq!(code_line("a\rb\x1c\u{85}\u{2029}\x7f\0"), "a␍b␜␤␤␡␀");
        assert_eq!(code_text("x\r"), "x␍");
        assert_eq!(code_line("한글 שלום"), "한글 שלום");
        assert!(matches!(
            code_line("한글 text\r"),
            Cow::Borrowed("한글 text")
        ));
    }

    /// The text renderer must accept whatever a binary file's bytes decode
    /// to (it asserted on mixed-direction paragraphs before).
    #[test]
    fn binary_looking_lines_render_without_panicking() {
        use iced::advanced::graphics::text::cosmic_text::{
            Attrs, Buffer, FontSystem, Metrics, Shaping,
        };
        let raw = "abc\x1cשלום\x1dxyz\rמה";
        let mut fonts = FontSystem::new();
        let mut buf = Buffer::new(&mut fonts, Metrics::new(14.0, 20.0));
        buf.set_text(
            &mut fonts,
            &code_line(raw),
            &Attrs::new(),
            Shaping::Advanced,
            None,
        );
        buf.shape_until_scroll(&mut fonts, false);
    }

    #[test]
    fn formats_dates_in_their_offset() {
        // 2024-01-01T00:00:00Z
        let utc = Timestamp {
            seconds: 1_704_067_200,
            offset_minutes: 0,
        };
        assert_eq!(datetime(utc), "2024-01-01 00:00");
        let kst = Timestamp {
            seconds: 1_704_067_200,
            offset_minutes: 540,
        };
        assert_eq!(datetime(kst), "2024-01-01 09:00");
        let west = Timestamp {
            seconds: 1_704_067_200,
            offset_minutes: -90,
        };
        assert_eq!(datetime(west), "2023-12-31 22:30");
        // Leap day.
        let leap = Timestamp {
            seconds: 1_709_164_800,
            offset_minutes: 0,
        };
        assert_eq!(datetime(leap), "2024-02-29 00:00");
    }

    #[test]
    fn formats_ages() {
        assert_eq!(age(Duration::from_secs(3)), "now");
        assert_eq!(age(Duration::from_secs(42)), "42s");
        assert_eq!(age(Duration::from_secs(300)), "5m");
        assert_eq!(age(Duration::from_secs(7_200)), "2h");
        assert_eq!(age(Duration::from_secs(3 * 86_400)), "3d");
        assert_eq!(age(Duration::from_secs(30 * 86_400)), "4w");
        assert_eq!(age(Duration::from_secs(59 * 86_400)), "8w");
        assert_eq!(age(Duration::from_secs(90 * 86_400)), "3mo");
        assert_eq!(age(Duration::from_secs(364 * 86_400)), "12mo");
        assert_eq!(age(Duration::from_secs(800 * 86_400)), "2y");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(duration(Duration::from_millis(12)), "12ms");
        assert_eq!(duration(Duration::from_millis(1400)), "1.4s");
        assert_eq!(duration(Duration::from_secs(123)), "2m03s");
    }

    #[test]
    fn long_paths_keep_their_end_on_one_line() {
        assert_eq!(truncate_front("~/src/gf", 40), "~/src/gf");
        let long = "~/claudework/github-desktop-ai/app/static/common/gitignore";
        let short = truncate_front(long, 30);
        assert_eq!(short, "…/app/static/common/gitignore");
        assert!(short.chars().count() <= 30);
    }

    #[test]
    fn truncates_and_expands() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abc", 4), "abc");
        assert_eq!(truncate_front("/a/b", 8), "/a/b");
        assert_eq!(
            truncate_front("/home/me/repo-worktrees/<branch>", 26),
            "…/repo-worktrees/<branch>"
        );
        assert_eq!(truncate_front("abcdefghij", 5), "…ghij");
        if let Some(home) = crate::platform::home_dir() {
            assert_eq!(expand_tilde("~/x"), home.join("x"));
            assert_eq!(expand_tilde("~"), home);
        }
        assert_eq!(expand_tilde("/abs"), Path::new("/abs"));
        assert_eq!(expand_tilde("~user/x"), Path::new("~user/x"));
    }
}
