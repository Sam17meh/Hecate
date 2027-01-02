//! Report layout works in display cells. Escape first, wrap plain text, then add styling.
#[cfg(test)]
mod tests;
use super::{
    design::{Design, Tone},
    escape::single_line,
};
use dialoguer::console::{Term, measure_text_width as cells};

#[derive(Clone, Copy)]
pub(crate) enum Mark {
    Info,
    RecoveryPath,
    Success,
    Warning,
    Error,
    Uncertain,
    Finding,
    Next,
}

#[derive(Clone, Copy)]
pub(crate) enum Column {
    Text,
    Code,
    Count,
    State,
}

pub(crate) struct Report(Design);

fn escape_len(text: &str) -> Option<usize> {
    match text.as_bytes() {
        [b'\\', b'n' | b'r' | b't' | b'"' | b'\\', ..] => Some(2),
        [b'\\', b'x', a, b, ..] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => Some(4),
        [b'\\', b'u', b'{', rest @ ..] => {
            let end = rest.iter().take(7).position(|b| !b.is_ascii_hexdigit())?;
            if rest[end] != b'}' {
                return None;
            }
            char::from_u32(u32::from_str_radix(&text[3..3 + end], 16).ok()?)?;
            Some(4 + end)
        }
        _ => None,
    }
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    wrap_words(text, width, false)
}

fn wrap_words(text: &str, width: usize, doubled_backslashes: bool) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        let len = cells(word.trim_end_matches(' '));
        if used > 0 && used + len > width {
            lines.push(current.trim_end_matches(' ').to_string());
            current.clear();
            used = 0;
        }
        if len > width {
            let mut rest = word;
            while let Some(ch) = rest.chars().next() {
                let mut len = escape_len(rest);
                // Recovery doubles literal backslashes, so each pair is already a
                // complete unit. Elsewhere a literal slash can precede a control.
                if !doubled_backslashes
                    && rest.starts_with(r"\\")
                    && !rest.starts_with(r"\\\")
                    && let Some(next) = escape_len(&rest[1..])
                {
                    len = (next < width).then_some(next + 1);
                }
                let (unit, tail) = rest.split_at(len.unwrap_or(ch.len_utf8()));
                rest = tail;
                let unit = if len.is_some_and(|n| n > width) {
                    "…"
                } else {
                    unit
                };
                let w = cells(unit);
                if used > 0 && used + w > width {
                    lines.push(std::mem::take(&mut current));
                    used = 0;
                }
                if unit != " " || used > 0 {
                    current.push_str(unit);
                    used += w;
                }
            }
        } else {
            current.push_str(word);
            used += len + usize::from(word.ends_with(' '));
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current.trim_end_matches(' ').to_owned());
    }
    lines
}

impl Report {
    #[cfg(test)]
    pub(crate) fn sample(columns: u16, color: bool, unicode: bool) -> Self {
        Self(Design::new(Some((25, columns)), false, color, unicode))
    }

    pub fn stdout() -> Option<Self> {
        Self::for_term(&Term::stdout())
    }
    pub fn for_term(term: &Term) -> Option<Self> {
        Design::report(term).map(Self)
    }

    pub fn heading(&self, title: &str, hypothesis: bool) -> String {
        let tone = if hypothesis {
            Tone::Hypothesis
        } else {
            Tone::Navigation
        };
        let mut title = single_line(title);
        if !self.0.unicode {
            title = title.replace(" — ", " - ");
        }
        let width = self.0.width;
        let mut text = wrap(&title, width).join("\n");
        let space = width.saturating_sub(cells(&title) + 2);
        if space >= 6 {
            text.push_str("  ");
            text.push_str(&if self.0.unicode { "─" } else { "-" }.repeat(space));
        }
        self.0.paint(tone, &text)
    }

    fn inline(&self, text: &str) -> String {
        let mut result = String::new();
        for word in text.split_inclusive(' ') {
            let token = word.trim_end_matches(' ');
            let value = token.trim_matches(['(', ')', ',', '.', ';', ':']);
            let tone = if value.starts_with('#')
                || (!value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()))
                || value.contains('/')
                || value.contains('\\')
                || value.contains("::")
                || value.starts_with('`')
                || value.starts_with("--")
                || value == "hecate"
                || value.contains('_')
                || value.ends_with(".rs")
            {
                Some(Tone::Navigation)
            } else {
                None
            };
            if let Some(t) = tone {
                result.push_str(&self.0.accent(t, token));
                result.push_str(&word[token.len()..]);
            } else {
                result.push_str(word);
            }
        }
        result
    }

    pub fn field(&self, mark: Mark, label: &str, text: &str) -> String {
        let label = if self.0.width >= 44 {
            format!("{label:<9}")
        } else {
            label.to_string()
        };
        self.item(mark, &label, text, 0)
    }

    fn hanging(
        &self,
        prefix: &str,
        tone: Tone,
        text: &str,
        indent: usize,
        doubled_backslashes: bool,
    ) -> String {
        let width = self.0.width.clamp(1, 96);
        let indent = indent.min(width / 4);
        let pad = " ".repeat(indent);
        let lead = indent + cells(prefix) + 1;
        let mut lines = Vec::new();
        let stack = lead + 10 > width;
        if stack {
            for s in wrap(prefix, width - indent) {
                lines.push(format!("{pad}{}", self.0.paint(tone, &s)));
            }
        }
        let offset = if stack { indent } else { lead };
        let body = wrap_words(text, width - offset, doubled_backslashes);
        for (i, line) in body.into_iter().enumerate() {
            let content = self.inline(&line);
            if i == 0 && !stack {
                lines.push(format!("{pad}{} {content}", self.0.paint(tone, prefix)));
            } else {
                lines.push(format!("{}{content}", " ".repeat(offset)));
            }
        }
        lines.join("\n")
    }

    pub fn item(&self, mark: Mark, label: &str, text: &str, indent: usize) -> String {
        let (tone, ascii, unicode) = match mark {
            Mark::Info | Mark::RecoveryPath => (Tone::Navigation, "-", "•"),
            Mark::Success => (Tone::Success, "+", "✓"),
            Mark::Warning => (Tone::Warning, "!", "!"),
            Mark::Error => (Tone::Error, "x", "×"),
            Mark::Uncertain => (Tone::Warning, "?", "?"),
            Mark::Finding => (Tone::Hypothesis, "*", "◆"),
            Mark::Next => (Tone::Navigation, ">", "→"),
        };
        let mut prefix = (if self.0.unicode { unicode } else { ascii }).to_owned();
        if !label.is_empty() {
            prefix.push(' ');
            prefix.push_str(&single_line(label));
        }
        self.hanging(
            &prefix,
            tone,
            &single_line(text),
            indent,
            matches!(mark, Mark::RecoveryPath),
        )
    }

    pub fn line(&self, text: &str) -> String {
        let safe = single_line(text);
        let body = safe.trim_start_matches(' ');
        if body.is_empty() {
            return String::new();
        }
        let depth = safe.len() - body.len();
        let indent = depth.saturating_sub(2).min(10);
        let body = body.strip_prefix("- ").unwrap_or(body);
        if let Some((label, value)) = body.split_once(": ")
            && label.len() <= 40
            && !label.contains(['/', '\\'])
        {
            let tone = match label {
                "Limit" | "Uncertainty" | "Warning" | "Open questions" => Tone::Warning,
                "Evidence" | "Relationship" | "Observed" | "Hypothesis" => Tone::Hypothesis,
                _ => Tone::Navigation,
            };
            return self.hanging(&format!("{label}:"), tone, value, indent, false);
        }
        if body.ends_with(':') {
            return self
                .0
                .paint(Tone::Navigation, &wrap(body, self.0.width).join("\n"));
        }
        let mark = if body.starts_with("Next") || body.starts_with("Consider ") {
            Mark::Next
        } else if body.starts_with("Candidate index ") || body.starts_with("Hypothesis ") {
            Mark::Finding
        } else {
            Mark::Info
        };
        self.item(mark, "", body, indent)
    }

    pub fn fields(&self, rows: &[(&str, String)]) -> String {
        let longest = rows.iter().map(|(k, _)| cells(k)).max().unwrap_or(0);
        rows.iter()
            .map(|(k, v)| {
                let pad = if self.0.width >= 60 {
                    longest.saturating_sub(cells(k))
                } else {
                    0
                };
                let label = format!("{}:{} ", single_line(k), " ".repeat(pad));
                let value = if v.is_empty() {
                    "-".to_owned()
                } else {
                    single_line(v)
                };
                self.hanging(&label, Tone::Navigation, &value, 0, false)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn review(&self, text: &str) -> String {
        text.lines()
            .enumerate()
            .map(|(i, line)| {
                if i == 0 {
                    self.heading(line, false)
                } else if line.contains("SHA-256: ") {
                    single_line(line)
                } else {
                    self.line(line)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn block(&self, text: &str) -> String {
        text.split('\n')
            .map(|line| self.line(line))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn value(&self, kind: Column, text: &str) -> String {
        match kind {
            Column::Text => text.into(),
            Column::Code | Column::Count => self.0.accent(Tone::Navigation, text),
            Column::State => self.0.paint(
                match text {
                    "Supported" | "Verified" | "Complete" | "Clean" => Tone::Success,
                    "Failed" | "Blocked" | "Active" => Tone::Error,
                    "Partial" | "Unsupported" | "Unknown" | "Reference" => Tone::Warning,
                    _ => Tone::Hypothesis,
                },
                text,
            ),
        }
    }

    pub fn table<const N: usize>(
        &self,
        columns: [(&str, Column); N],
        rows: &[[String; N]],
    ) -> String {
        if rows.is_empty() || N == 0 {
            return String::new();
        }
        let headings = columns.map(|(name, _)| single_line(name));
        let mut widths = headings.each_ref().map(|h| cells(h));
        let rows: Vec<_> = rows
            .iter()
            .map(|row| {
                row.each_ref().map(|v| {
                    if v.is_empty() {
                        "-".to_string()
                    } else {
                        single_line(v)
                    }
                })
            })
            .collect();
        for row in &rows {
            for (w, v) in widths.iter_mut().zip(row) {
                *w = (*w).max(cells(v).min(self.0.width));
            }
        }
        let min: [usize; N] = std::array::from_fn(|i| cells(&headings[i]).max(widths[i].min(12)));
        let room = self.0.width.saturating_sub(2 * (N - 1));
        if min.iter().sum::<usize>() > room {
            return rows
                .iter()
                .map(|row| {
                    row.iter()
                        .enumerate()
                        .map(|(i, v)| {
                            self.hanging(
                                &format!("{}:", headings[i]),
                                Tone::Navigation,
                                v,
                                0,
                                false,
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .collect::<Vec<_>>()
                .join("\n\n");
        }
        while widths.iter().sum::<usize>() > room {
            let i = (0..N)
                .filter(|i| widths[*i] > min[*i])
                .max_by_key(|i| widths[*i])
                .unwrap();
            widths[i] -= 1;
        }
        let mut lines = Vec::new();
        let mut add = |row: &[String; N], header: bool| {
            let parts: [Vec<String>; N] = std::array::from_fn(|i| wrap(&row[i], widths[i]));
            for line in 0..parts.iter().map(Vec::len).max().unwrap_or(0) {
                let mut fields = Vec::new();
                for i in 0..N {
                    let raw = parts[i].get(line).map_or("", String::as_str);
                    let pad = " ".repeat(widths[i].saturating_sub(cells(raw)));
                    let field = if raw.is_empty() {
                        String::new()
                    } else if header {
                        self.0.paint(Tone::Navigation, raw)
                    } else {
                        self.value(columns[i].1, raw)
                    };
                    fields.push(if matches!(columns[i].1, Column::Count) {
                        format!("{pad}{field}")
                    } else {
                        format!("{field}{pad}")
                    });
                }
                lines.push(fields.join("  ").trim_end().to_string());
            }
        };
        add(&headings, true);
        let rule = widths.map(|w| if self.0.unicode { "─" } else { "-" }.repeat(w));
        add(&rule, true);
        for row in &rows {
            add(row, false);
        }
        lines.join("\n")
    }
}
