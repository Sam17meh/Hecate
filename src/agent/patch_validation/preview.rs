//! Contextual, terminal-safe diff of the exact validated strings.
use super::{PatchValidationError, append_escaped_body, append_preview, escape_terminal_text};
use std::ops::Range;

const CONTEXT: usize = 3;
type Edit = (Range<usize>, Range<usize>);

pub(super) fn file(
    out: &mut String,
    path: &str,
    before: Option<&str>,
    after: Option<&str>,
) -> Result<(), PatchValidationError> {
    let path = escape_terminal_text(&path.replace('\\', "\\\\"))?;
    let old_name = before.map_or_else(|| "/dev/null".into(), |_| format!("a/{path}"));
    let new_name = after.map_or_else(|| "/dev/null".into(), |_| format!("b/{path}"));
    append_preview(out, &format!("--- {old_name}\n+++ {new_name}\n"))?;
    let old: Vec<_> = before.unwrap_or_default().split_inclusive('\n').collect();
    let new: Vec<_> = after.unwrap_or_default().split_inclusive('\n').collect();
    let edits = changes(&old, &new);
    let mut rest = &edits[..];
    while let Some((a, b)) = rest.first() {
        let end = rest
            .windows(2)
            .position(|w| w[1].0.start - w[0].0.end > CONTEXT * 2)
            .map_or(rest.len(), |i| i + 1);
        let (group, next) = rest.split_at(end);
        rest = next;
        let (last_a, last_b) = &group[end - 1];
        let left = a.start.saturating_sub(CONTEXT)..(last_a.end + CONTEXT).min(old.len());
        let right = b.start.saturating_sub(CONTEXT)..(last_b.end + CONTEXT).min(new.len());
        let start = |r: &Range<usize>| r.start + usize::from(!r.is_empty());
        append_preview(
            out,
            &format!(
                "@@ -{},{} +{},{} @@\n",
                start(&left),
                left.len(),
                start(&right),
                right.len()
            ),
        )?;
        let mut cursor = left.start;
        for (removed, added) in group {
            lines(out, " ", &old[cursor..removed.start])?;
            lines(out, "-", &old[removed.clone()])?;
            lines(out, "+", &new[added.clone()])?;
            cursor = removed.end;
        }
        lines(out, " ", &old[cursor..left.end])?;
    }
    Ok(())
}

fn lines(out: &mut String, marker: &str, lines: &[&str]) -> Result<(), PatchValidationError> {
    for line in lines {
        append_preview(out, marker)?;
        let body = line.strip_suffix('\n').unwrap_or(line);
        // Literal escape sequences must be distinguishable from actual controls.
        append_escaped_body(out, &body.replace('\\', "\\\\"))?;
        append_preview(out, "\n")?;
        if !line.ends_with('\n') {
            append_preview(out, "\\ No newline at end of file\n")?;
        }
    }
    Ok(())
}

// Myers frontier indexed by the number of deletions. Follow the same predecessor
// on the forward and reverse passes, preferring deletion on equal reach.
fn deletion(prev: &[(usize, usize)], i: usize) -> bool {
    i > 0 && (i == prev.len() || prev[i - 1].0 >= prev[i].0)
}

fn changes(old: &[&str], new: &[&str]) -> Vec<Edit> {
    let first = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[first..]
        .iter()
        .rev()
        .zip(new[first..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (m, n) = (old.len() - suffix, new.len() - suffix);
    if first == m && first == n {
        return vec![];
    }
    // Bound work on untrusted inputs. If alignment gets expensive, replace the
    // entire unmatched middle exactly, retaining common prefix/suffix context.
    if first != m && first != n && m.abs_diff(n) <= 512 {
        let mut trace = vec![vec![(first, first)]];
        let mut budget = 4_000_000usize;
        'search: for d in 1..=512 {
            let prev = &trace[d - 1];
            let mut row = Vec::with_capacity(d + 1);
            for i in 0..=d {
                let del = deletion(prev, i);
                let (mut x, mut y) = prev[i - usize::from(del)];
                if del {
                    x += 1;
                } else {
                    y += 1;
                }
                while x < m && y < n && old[x] == new[y] {
                    if budget == 0 {
                        break 'search;
                    }
                    budget -= 1;
                    x += 1;
                    y += 1;
                }
                if x == m && y == n {
                    return backtrack(&trace, i);
                }
                row.push((x, y));
            }
            trace.push(row);
        }
    }
    vec![(first..m, first..n)]
}

fn backtrack(trace: &[Vec<(usize, usize)>], mut i: usize) -> Vec<Edit> {
    let mut edits: Vec<Edit> = Vec::new();
    for prev in trace.iter().rev() {
        let del = deletion(prev, i);
        i -= usize::from(del);
        let (x, y) = prev[i];
        let (end_x, end_y) = (x + usize::from(del), y + usize::from(!del));
        if let Some((a, b)) = edits.last_mut()
            && (a.start, b.start) == (end_x, end_y)
        {
            a.start = x;
            b.start = y;
        } else {
            edits.push((x..end_x, y..end_y));
        }
    }
    edits.reverse();
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    fn render(old: Option<&str>, new: Option<&str>) -> String {
        let mut out = String::new();
        file(&mut out, "test.rs", old, new).unwrap();
        out
    }

    #[test]
    fn distant_edits_have_separate_context_and_shifted_coordinates() {
        let old = (1..=1000)
            .map(|i| format!("line {i}\n"))
            .collect::<String>();
        let new = old.replace("line 500\n", "new\nextra\n");
        let first = render(Some(&old), Some(&new));
        assert_eq!(
            first,
            "--- a/test.rs\n+++ b/test.rs\n@@ -497,7 +497,8 @@\n line 497\n line 498\n line 499\n-line 500\n+new\n+extra\n line 501\n line 502\n line 503\n"
        );
        let both = render(Some(&old), Some(&new.replace("line 900\n", "")));
        assert!(both.starts_with(&first));
        assert!(both.contains("@@ -897,7 +898,6 @@"));
        assert!(both.contains("-line 900\n"));
        assert_eq!(both.lines().count(), 20);
    }

    #[test]
    fn file_boundaries_and_controls_are_unambiguous() {
        assert_eq!(render(None, Some("")), "--- /dev/null\n+++ b/test.rs\n");
        assert_eq!(render(Some(""), None), "--- a/test.rs\n+++ /dev/null\n");
        assert!(render(Some("old\n"), None).ends_with("@@ -1,1 +0,0 @@\n-old\n"));
        assert!(render(Some("x\n"), Some("")).contains("+++ b/test.rs\n@@ -1,1 +0,0 @@"));
        assert!(render(Some(""), Some("x\n")).ends_with("@@ -0,0 +1,1 @@\n+x\n"));
        let shown = render(Some("é\r\n\\r\n"), Some("é\n\x1b\t"));
        assert!(
            shown.ends_with("-é\\r\n-\\\\r\n+é\n+\\x1b\\t\n\\ No newline at end of file\n"),
            "{shown}"
        );
        assert!(render(Some("a"), Some("a\n")).ends_with("-a\n\\ No newline at end of file\n+a\n"));
    }

    #[test]
    fn invisible_edits_are_visible_and_distinct_from_literal_escapes() {
        for ch in ['\u{ad}', '\u{34f}', '\u{fe0f}', '\u{e0061}'] {
            let escape = format!("\\u{{{:x}}}", ch as u32);
            let actual = render(Some("ab\n"), Some(&format!("a{ch}b\n")));
            assert!(actual.contains(&format!("+a{escape}b\n")), "{actual:?}");
            assert_ne!(actual, render(Some("ab\n"), Some(&format!("a{escape}b\n"))));
        }
    }

    #[test]
    fn bounded_alignment_and_preview_fail_closed_on_overflow() {
        let large = render(Some(&"x\n".repeat(2000)), Some(&"y\n".repeat(2000)));
        assert_eq!(large.lines().count(), 4003);
        let limit = super::super::MAX_PREVIEW_BYTES;
        let mut out = " ".repeat(limit - render(None, Some("x\n")).len());
        file(&mut out, "test.rs", None, Some("x\n")).unwrap();
        assert_eq!(out.len(), limit);
        assert!(file(&mut out, "test.rs", None, Some("")).is_err());
    }

    #[test]
    fn replay_displayed_hunks_over_repeated_lines() {
        // Apply the displayed line operations without consulting the alignment.
        for i in 1u32..128 {
            let seq = |n: u32| {
                (0..n.ilog2())
                    .map(|bit| if n & (1 << bit) == 0 { "a\n" } else { "b\n" })
                    .collect::<String>()
            };
            let old = seq(i);
            let original: Vec<_> = old.lines().collect();
            for j in 1..128 {
                let new = seq(j);
                let text = render(Some(&old), Some(&new));
                // Independent shortest edit cost via dynamic programming.
                let target: Vec<_> = new.lines().collect();
                let mut cost: Vec<_> = (0..=target.len()).collect();
                for (index, a) in original.iter().enumerate() {
                    let mut diagonal = cost[0];
                    cost[0] = index + 1;
                    for (k, b) in target.iter().enumerate() {
                        let next = if a == b {
                            diagonal
                        } else {
                            1 + cost[k].min(cost[k + 1])
                        };
                        diagonal = std::mem::replace(&mut cost[k + 1], next);
                    }
                }
                let edits = text
                    .lines()
                    .skip(2)
                    .filter(|s| s.starts_with(['+', '-']))
                    .count();
                assert_eq!(edits, cost[target.len()], "{text}");
                let mut cursor = 0;
                let mut result = String::new();
                for line in text.lines().skip(2) {
                    if line.starts_with("@@") {
                        let start = line[4..]
                            .split(',')
                            .next()
                            .unwrap()
                            .parse::<usize>()
                            .unwrap()
                            .saturating_sub(1);
                        for s in &original[cursor..start] {
                            result.push_str(s);
                            result.push('\n');
                        }
                        cursor = start;
                        continue;
                    }
                    if !line.starts_with('+') {
                        assert_eq!(original[cursor], &line[1..]);
                        cursor += 1;
                    }
                    if !line.starts_with('-') {
                        result.push_str(&line[1..]);
                        result.push('\n');
                    }
                }
                for s in &original[cursor..] {
                    result.push_str(s);
                    result.push('\n');
                }
                assert_eq!(result, new, "{text}");
            }
        }
    }
}
