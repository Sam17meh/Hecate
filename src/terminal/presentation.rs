use super::design::Tone;
use super::escape::{multiline, single_line};
pub(crate) use super::report::{Column, Mark, Report};
use dialoguer::console::Term;

pub(crate) fn section_title(title: &str) {
    heading(Tone::Navigation, title);
}

pub(crate) fn hypothesis_title(title: &str) {
    heading(Tone::Hypothesis, title);
}

fn heading(tone: Tone, title: &str) {
    let title = Report::stdout().map_or_else(
        || section_line(title),
        |r| r.heading(title, matches!(tone, Tone::Hypothesis)),
    );
    println!("\n{title}");
}

fn status(term: &Term, tone: Tone, line: String) -> String {
    let Some(report) = Report::for_term(term) else {
        return line;
    };
    let Some((label, text)) = line.split_once(':') else {
        return line;
    };
    let label = match tone {
        Tone::Error => "HECATE error",
        _ => label,
    };
    let mark = match tone {
        Tone::Navigation => Mark::Info,
        Tone::Warning => Mark::Warning,
        Tone::Error => Mark::Error,
        Tone::Success => Mark::Success,
        Tone::Hypothesis => Mark::Finding,
    };
    report.item(mark, &format!("{label}:"), text.trim_start(), 0)
}

pub(crate) fn line(text: &str) {
    if let Some(report) = Report::stdout() {
        println!("{}", report.line(text));
    } else {
        println!("{}", single_line(text));
    }
}

pub(crate) fn block(text: &str) {
    if let Some(report) = Report::stdout() {
        println!("{}", report.block(text));
    } else {
        println!("{}", multiline(text));
    }
}

pub(crate) fn item(mark: Mark, text: &str) {
    if let Some(report) = Report::stdout() {
        println!("{}", report.item(mark, "", text, 0));
    } else {
        println!("{}", single_line(text));
    }
}

pub(crate) fn information(message: &str) {
    println!(
        "{}",
        status(&Term::stdout(), Tone::Navigation, information_line(message))
    );
}

pub(crate) fn success(message: &str) {
    println!(
        "{}",
        status(&Term::stdout(), Tone::Success, success_line(message))
    );
}

pub(crate) fn warning(message: &str) {
    println!(
        "{}",
        status(&Term::stdout(), Tone::Warning, warning_line(message))
    );
}

pub(crate) fn error(message: &str) {
    eprintln!(
        "{}",
        status(&Term::stderr(), Tone::Error, error_line(message))
    );
}

pub(crate) fn multiline_block(indent: &str, text: &str) {
    let indent = safe_indent(indent);
    for line in multiline(text).split('\n') {
        println!("{indent}{line}");
    }
}

fn safe_indent(indent: &str) -> String {
    single_line(indent)
}

fn section_line(title: &str) -> String {
    single_line(title)
}

fn information_line(message: &str) -> String {
    format!("Info: {}", single_line(message))
}

fn success_line(message: &str) -> String {
    format!("Success: {}", single_line(message))
}

fn warning_line(message: &str) -> String {
    format!("Warning: {}", single_line(message))
}

fn error_line(message: &str) -> String {
    format!("HECATE: {}", single_line(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_plain_text_status_messages_without_ansi() {
        assert_eq!(section_line("Ready"), "Ready");
        assert_eq!(information_line("ready"), "Info: ready");
        assert_eq!(success_line("done"), "Success: done");
        assert_eq!(warning_line("review"), "Warning: review");
        assert_eq!(error_line("failed"), "HECATE: failed");
        assert_eq!(error_line("bad\u{1b}[2J"), "HECATE: bad\\x1b[2J");
        assert_eq!(safe_indent("  \u{1b}[2J\nforged"), "  \\x1b[2J\\nforged");
    }
}
