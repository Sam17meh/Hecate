use super::*;
use dialoguer::console::strip_ansi_codes;

#[test]
fn hard_wrap_keeps_visible_escapes_whole_at_each_boundary() {
    for escape in [
        r"\n",
        r"\r",
        r"\t",
        r"\x1b",
        r"\x20",
        r"\xAF",
        r"\u{7}",
        r"\u{202e}",
        r"\u{10ffff}",
        r"\\",
        "\\\"",
    ] {
        for remaining in 1..=escape.len() + 1 {
            let prefix = "a".repeat(12 - remaining);
            let lines = wrap(&format!("{prefix}{escape}XY"), 12);
            let expected = if remaining < escape.len() {
                vec![prefix, format!("{escape}XY")]
            } else if remaining == escape.len() {
                vec![format!("{prefix}{escape}"), "XY".into()]
            } else {
                vec![format!("{prefix}{escape}X"), "Y".into()]
            };
            assert_eq!(lines, expected, "{escape} with {remaining} cells left");
        }
    }
}

#[test]
fn hard_wrap_handles_adjacent_overlapping_and_oversized_escapes() {
    assert_eq!(
        wrap(&single_line("界\x1b\r\tZ"), 5),
        ["界", r"\x1b", r"\r\tZ"]
    );
    assert_eq!(
        wrap(&single_line("abcd\\\x1bZ"), 5),
        ["abcd", r"\\x1b", "Z"]
    );
    assert_eq!(wrap(&single_line("\\\x1bZ"), 4), [r"\", r"\x1b", "Z"]);
    for width in 1..10 {
        let lines = wrap(r"\u{10ffff}Z", width);
        if width == 1 {
            assert_eq!(lines, ["…", "Z"]);
        } else {
            assert_eq!(lines, ["…Z"]);
        }
    }
    assert_eq!(wrap(r"a\x1b\r\u{202e}Z", 2), ["a…", r"\r", "…Z"]);
}

#[test]
fn adjacent_controls_omit_only_escapes_wider_than_the_line() {
    let text = single_line("\x1b\u{202e}Z");
    let expected: &[&[&str]] = &[
        &["…", "…", "Z"],
        &["……", "Z"],
        &["……Z"],
        &[r"\x1b", "…Z"],
        &[r"\x1b…", "Z"],
        &[r"\x1b…Z"],
        &[r"\x1b…Z"],
        &[r"\x1b", r"\u{202e}", "Z"],
        &[r"\x1b", r"\u{202e}Z"],
        &[r"\x1b", r"\u{202e}Z"],
    ];
    for (index, lines) in expected.iter().enumerate() {
        let width = index + 1;
        assert_eq!(wrap(&text, width), *lines, "width {width}");
    }
}

#[test]
fn malformed_escapes_remain_ordinary_text() {
    for text in [
        r"\",
        r"\x",
        r"\x0",
        r"\xZZ",
        r"\u{}",
        r"\u{1",
        r"\u{d800}",
        r"\u{110000}",
        r"\u{0000000}",
        r"\u{é}",
        r"\q",
    ] {
        assert_eq!(
            wrap(text, 1),
            text.chars().map(|c| c.to_string()).collect::<Vec<_>>()
        );
    }
}

fn fits(text: &str, columns: u16) {
    for line in text.lines() {
        assert!(
            cells(&strip_ansi_codes(line)) < columns as usize,
            "{columns} columns: {line:?}"
        );
    }
}

#[test]
fn markers_labels_and_inline_references_survive_without_colour() {
    let color = Report::sample(80, true, false);
    let plain = Report::sample(80, false, true);
    for (kind, label, code) in [
        (Mark::Info, "Info", 36),
        (Mark::Next, "Next", 36),
        (Mark::Success, "Verified", 32),
        (Mark::Error, "Blocked", 31),
        (Mark::Uncertain, "Uncertain", 33),
        (Mark::Warning, "Warning", 33),
        (Mark::Finding, "Evidence", 35),
    ] {
        let text = "Read src/cache.rs and refresh_cache before step 2";
        let output = color.item(kind, label, text, 0);
        assert!(output.contains(&format!("\x1b[{code}m")));
        assert!(output.matches("\x1b[36m").count() >= 3);
        let ascii = plain.item(kind, label, text, 0);
        assert!(ascii.is_ascii() && !ascii.contains('\x1b') && ascii.contains(label));
        assert_eq!(strip_ansi_codes(&output), ascii);
    }
}

#[test]
fn fields_align_and_review_keeps_the_entire_approval_hash() {
    let r = Report::sample(80, true, true);
    let fields = r.fields(&[
        ("File", "src/cache.rs".into()),
        ("Count", "12".into()),
        ("Missing", String::new()),
    ]);
    let plain = strip_ansi_codes(&fields);
    let positions = plain
        .lines()
        .map(|l| {
            l.split_whitespace()
                .nth(1)
                .map(|v| l.find(v).unwrap())
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert!(positions.windows(2).all(|pair| pair[0] == pair[1]));
    assert!(plain.ends_with('-'));
    let hash = format!("Patch SHA-256: {}", "a".repeat(64));
    let review = Report::sample(32, true, true).review(&format!("Review\n{hash}\nRead the diff"));
    assert_eq!(review.lines().nth(1), Some(hash.as_str()));
}

#[test]
fn hanging_lists_and_long_references_are_lossless() {
    let reference =
        "https://github.com/example/a-very-long-repository-name/src/路径/cache.rs#L192".repeat(3);
    for columns in [20, 32, 40, 80, 100, 120, 180] {
        let report = Report::sample(columns, true, true);
        let item = report.item(Mark::Finding, "File", &reference, 2);
        fits(&item, columns);
        let raw = strip_ansi_codes(&item);
        let indent = cells("  ◆ File ");
        assert!(
            raw.lines()
                .skip(1)
                .all(|s| s.starts_with(&" ".repeat(indent)))
        );
        assert_eq!(
            raw.split_whitespace().skip(2).collect::<String>(),
            reference
        );
        fits(
            &report.heading("A long heading for an issue with a very long title", false),
            columns,
        );
        let body = report.block(
            "  - first\n    - a second level with nested text that continues on another line",
        );
        fits(&body, columns);
        assert!(strip_ansi_codes(&body).contains("\n  • a second"));
    }
}

#[test]
fn tables_align_by_display_cells_with_unicode_and_missing_values() {
    let columns = [
        ("File", Column::Code),
        ("Count", Column::Count),
        ("Status", Column::State),
    ];
    let rows = [
        ["界.rs".into(), "12".into(), "Supported".into()],
        ["e\u{301}.rs".into(), "2".into(), "Partial".into()],
        [String::new(), "0".into(), "Unsupported".into()],
    ];
    for width in [80, 100, 120] {
        let r = Report::sample(width, true, true);
        assert!(r.table(columns, &[]).is_empty());
        let output = r.table(columns, &rows);
        fits(&output, width);
        assert!(output.contains("\x1b[32m") && output.contains("\x1b[33m"));
        let raw = strip_ansi_codes(&output);
        let lines: Vec<_> = raw.lines().collect();
        let start = cells(lines[0].split_once("Status").unwrap().0);
        for (line, row) in lines[2..].iter().zip(&rows) {
            assert_eq!(cells(line.split_once(row[2].as_str()).unwrap().0), start);
        }
        assert!(lines[4].starts_with('-'));
    }
}

#[test]
fn narrow_tables_stack_and_escape_controls_before_layout() {
    let cols = [
        ("Repository", Column::Code),
        ("Classification", Column::State),
        ("Comment", Column::Text),
    ];
    let rows = [[
        "a/long/path/with/子目录".into(),
        "Reference".into(),
        "hostile\x1b[2J\r\n\u{202e}text".into(),
    ]];
    for width in [8, 16, 25, 40, 80, 100, 120] {
        let r = Report::sample(width, false, false);
        let table = r.table(cols, &rows);
        fits(&table, width);
        assert!(!table.contains(['\r', '\x1b', '\u{202e}']));
        if width == 25 {
            assert!(table.contains("Repository:") && table.contains("Classification:"));
            assert!(
                table.ends_with(concat!(
                    r"Comment: hostile\x1b[2J",
                    "\n",
                    r"         \r\n\u{202e}tex",
                    "\n",
                    "         t"
                )),
                "{table}"
            );
        }
    }
}
