use super::escape::single_line;
use dialoguer::console::{Style, Term, measure_text_width};
use std::env;

#[derive(Clone, Copy)]
pub(super) enum Tone {
    Navigation,
    Success,
    Warning,
    Error,
    Hypothesis,
}

pub(super) struct Design {
    pub width: usize,
    pub height: usize,
    pub dumb: bool,
    color: bool,
    pub(super) unicode: bool,
}

impl Design {
    pub fn detect(term: &Term) -> Self {
        let dumb = env::var("TERM").is_ok_and(|s| s.eq_ignore_ascii_case("dumb"));
        let color = term.is_term()
            && !dumb
            && env::var_os("NO_COLOR").is_none()
            && term.features().colors_supported();
        Self::new(
            term.size_checked(),
            dumb,
            color,
            term.features().wants_emoji(),
        )
    }

    pub(super) fn new(size: Option<(u16, u16)>, dumb: bool, color: bool, unicode: bool) -> Self {
        let (height, columns) = size.unwrap_or((0, 40));
        let color = color && !dumb;
        // Leave the last cell empty so the selector never wraps a row at the right edge.
        Self {
            width: usize::from(columns.saturating_sub(1)).min(119),
            height: usize::from(height),
            dumb,
            color,
            unicode: color && unicode,
        }
    }

    pub(super) fn report(term: &Term) -> Option<Self> {
        if !term.is_term() {
            return None;
        }
        let mut design = Self::detect(term);
        if term.size_checked().is_none() {
            design.width = 79;
        }
        Some(design)
    }

    pub(super) fn accent(&self, tone: Tone, text: &str) -> String {
        self.style(tone).apply_to(text).to_string()
    }

    // Only style trusted labels or already escaped layout cells.
    pub fn paint(&self, tone: Tone, line: &str) -> String {
        self.style(tone).bold().apply_to(line).to_string()
    }

    fn style(&self, tone: Tone) -> Style {
        let style = Style::new().force_styling(self.color);
        match tone {
            Tone::Navigation => style.cyan(),
            Tone::Success => style.green(),
            Tone::Warning => style.yellow(),
            Tone::Error => style.red(),
            Tone::Hypothesis => style.magenta(),
        }
    }

    pub fn panel(&self, title: &str, hint: &str) -> String {
        let title = cell(title, self.width);
        let hint = cell(hint, self.width);
        let space = self
            .width
            .saturating_sub(measure_text_width(&title) + measure_text_width(&hint));
        let heading = self.paint(Tone::Navigation, &title);
        let header = if space >= 2 {
            format!("{heading}{}{hint}", " ".repeat(space))
        } else {
            format!("{heading}\n{hint}")
        };
        let rule = if self.unicode { "─" } else { "-" };
        format!(
            "{header}\n{}",
            self.paint(Tone::Navigation, &rule.repeat(self.width))
        )
    }
}

pub(super) fn table(rows: &[(&str, &str)], width: usize) -> Vec<String> {
    let labels: Vec<_> = rows.iter().map(|(label, _)| cell(label, width)).collect();
    let column = labels
        .iter()
        .map(|s| measure_text_width(s))
        .max()
        .unwrap_or(0)
        + 3;
    labels
        .into_iter()
        .zip(rows)
        .map(|(label, (_, detail))| {
            if width < column + 33 {
                return label;
            }
            let padding = " ".repeat(column - measure_text_width(&label));
            format!("{label}{padding}{}", cell(detail, width - column))
        })
        .collect()
}

pub(super) fn cell(value: &str, width: usize) -> String {
    if value.len() <= width && value.is_ascii() && !value.bytes().any(|b| b.is_ascii_control()) {
        return single_line(value);
    }
    let mut text = String::new();
    let mut cut = 0;
    for (i, ch) in value.chars().enumerate() {
        let escaped = single_line(ch.encode_utf8(&mut [0; 4]));
        text.push_str(&escaped);
        let used = measure_text_width(&text);
        // Also bound input with zero-width characters. Cut only between escaped scalars.
        if i >= width || used > width {
            text.truncate(cut);
            text.push_str(&"..."[..width.min(3)]);
            break;
        }
        if used + 3 <= width {
            cut = text.len();
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use dialoguer::console::strip_ansi_codes;

    #[test]
    fn status_colors_are_optional_and_labels_survive() {
        let styled = Design::new(None, false, true, false);
        for (tone, label, code) in [
            (Tone::Navigation, "HECATE", 36),
            (Tone::Success, "Success", 32),
            (Tone::Warning, "Warning", 33),
            (Tone::Error, "Error", 31),
            (Tone::Hypothesis, "Hypothesis", 35),
        ] {
            let text = styled.paint(tone, label);
            assert!(text.contains(&format!("\x1b[{code}m")));
            assert!(text.contains("\x1b[1m"));
            assert_eq!(strip_ansi_codes(&text), label);
            for plain in [
                Design::new(None, false, false, true),
                Design::new(None, true, true, true),
            ] {
                assert_eq!(plain.paint(tone, label), label);
                assert!(plain.panel(label, "Details").is_ascii());
            }
        }
    }

    #[test]
    fn hostile_cells_are_escaped_before_layout_and_styling() {
        let repo = "owner/\x1b[2Jrepo";
        let issue = "title\r\nSuccess:\u{202e}fake";
        let path = "src/\x1b]8;;url\x07file.rs";
        let design = Design::new(Some((24, 100)), false, true, true);
        let panel = design.panel(repo, issue);
        let safe = strip_ansi_codes(&panel);
        assert_eq!(safe.lines().count(), 2);
        assert!(safe.contains(r"owner/\x1b[2Jrepo"));
        assert!(safe.contains(r"title\r\nSuccess:\u{202e}fake"));
        let rows = table(&[(repo, path), ("界", "one\n\ttwo")], 70);
        assert!(rows[0].contains(r"src/\x1b]8;;url\u{7}file.rs"));
        assert!(rows[1].contains(r"one\n\ttwo"));
        assert!(rows.iter().all(|s| !s.contains(char::is_control)));
        assert_eq!(cell("界\x1b[31m", 5), "界...");
        assert_eq!(cell("a\u{202e}b", 7), "a...");
        for width in 0..30 {
            assert!(measure_text_width(&cell(issue, width)) <= width);
        }
    }
}
