//! The spacing scale: every gap and padding is one of these, or a hairline
//! of 0 or 1. [`super::Tokens::pad`] and [`super::Tokens::gap`] add what a
//! look adds on top.

/// Pieces that read as one.
pub const XXS: f32 = 2.0;
/// A count beside a count, a label above its field.
pub const XS: f32 = 4.0;
/// An icon beside its label, the things of one row.
pub const S: f32 = 6.0;
/// Groups on one line, the room inside a control.
pub const M: f32 = 8.0;
/// Rows of a form, the room inside a card.
pub const L: f32 = 12.0;
/// The room inside a dialog.
pub const XL: f32 = 16.0;
/// Between sections.
pub const XXL: f32 = 24.0;
/// Between the parts of a page.
pub const XXXL: f32 = 32.0;
/// The side margins of a full-window page.
pub const PAGE: f32 = 48.0;

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// A number of 2 or more written where a spacing goes.
    fn off_scale(line: &str) -> bool {
        const CALLS: [&str; 4] = [".spacing(", ".padding(", ".padding([", "Padding::from(["];
        CALLS.iter().any(|call| {
            line.match_indices(call).any(|(at, _)| {
                let args = &line[at + call.len()..];
                let end = args.find([')', ']']).unwrap_or(args.len());
                // A call as the argument (`t.pad(..)`) is the look's own.
                !args[..end].contains('(')
                    && args[..end]
                        .split(',')
                        .filter_map(|arg| arg.trim().parse::<f32>().ok())
                        .any(|n| n > 1.0)
            })
        })
    }

    fn check(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("source folder") {
            let path = entry.expect("source entry").path();
            if path.is_dir() {
                check(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("space.rs") {
                let source = std::fs::read_to_string(&path).expect("source file");
                for (i, line) in source.lines().enumerate() {
                    if off_scale(line) {
                        found.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
                    }
                }
            }
        }
    }

    #[test]
    fn spacing_comes_from_the_scale() {
        assert!(off_scale("row![a].spacing(6)"));
        assert!(off_scale(".padding(Padding::from([1, 5]))"));
        assert!(!off_scale(".padding([0.0, space::M])"));
        assert!(!off_scale(".padding(t.pad(2.0, 8.0))"));
        let mut found = Vec::new();
        check(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.is_empty(), "use theme::space:\n{}", found.join("\n"));
    }
}
