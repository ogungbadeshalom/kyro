//! Source spans and compiler diagnostic rendering.
//!
//! Kyro diagnostics are plain text in a fixed shape:
//!
//! ```text
//! error[E0001]: undefined variable `username`
//!
//!  --> main.kyro:4:11
//!   |
//! 4 |     print(username)
//!   |           ^^^^^^^^
//!
//! help: declare `username` with `let` before using it
//! ```

#![forbid(unsafe_code)]

use std::fmt::Write as _;

/// A byte range in a source file. Offsets are always on UTF-8 boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn point(at: usize) -> Self {
        Self { start: at, end: at }
    }

    pub fn merge(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Option<Span>,
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span: Some(span),
            help: None,
        }
    }

    /// For errors that are about the program as a whole, not a source range.
    pub fn global(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            span: None,
            help: None,
        }
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
}

/// A resolved line/column pair, plus the byte range of the whole line.
pub struct LineInfo {
    pub line: usize,
    pub column: usize,
    pub start: usize,
    pub end: usize,
}

/// Map a byte offset to a 1-based line and column.
pub fn locate(text: &str, offset: usize) -> LineInfo {
    let offset = offset.min(text.len());
    let mut line = 1;
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            start = i + 1;
        }
    }
    let end = text[start..]
        .find('\n')
        .map(|i| start + i)
        .unwrap_or(text.len());
    let column = text
        .get(start..offset.min(end))
        .map(|s| s.chars().count())
        .unwrap_or(0)
        + 1;
    LineInfo {
        line,
        column,
        start,
        end,
    }
}

const TAB_WIDTH: usize = 4;

/// Render one diagnostic against the file it came from.
pub fn render(diag: &Diagnostic, file: &str, text: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "error[{}]: {}", diag.code, diag.message);

    if let Some(span) = diag.span {
        let info = locate(text, span.start);
        let _ = writeln!(out);
        let _ = writeln!(out, " --> {}:{}:{}", file, info.line, info.column);

        let gutter = info.line.to_string().len();
        let pad = " ".repeat(gutter);
        let raw_line = text.get(info.start..info.end).unwrap_or("").trim_end_matches('\r');
        let source_line = raw_line.replace('\t', &" ".repeat(TAB_WIDTH));
        let _ = writeln!(out, "{} |", pad);
        let _ = writeln!(out, "{} | {}", info.line, source_line);

        let chars: Vec<char> = raw_line.chars().collect();
        let skip = text
            .get(info.start..span.start.min(info.end))
            .map(|s| s.chars().count())
            .unwrap_or(0);
        let take = text
            .get(span.start.min(info.end)..span.end.min(info.end))
            .map(|s| s.chars().count())
            .unwrap_or(0)
            .max(1);

        let indent: usize = chars
            .iter()
            .take(skip)
            .map(|c| if *c == '\t' { TAB_WIDTH } else { 1 })
            .sum();
        let width: usize = chars
            .iter()
            .skip(skip)
            .take(take)
            .map(|c| if *c == '\t' { TAB_WIDTH } else { 1 })
            .sum::<usize>()
            .max(1);

        let _ = writeln!(
            out,
            "{} | {}{}",
            pad,
            " ".repeat(indent),
            "^".repeat(width)
        );
    }

    if let Some(help) = &diag.help {
        let _ = writeln!(out);
        let _ = writeln!(out, "help: {}", help);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "fn main() {\n    print(username)\n}\n";

    #[test]
    fn locate_reports_line_and_column() {
        let offset = SRC.find("username").unwrap();
        let info = locate(SRC, offset);
        assert_eq!(info.line, 2);
        assert_eq!(info.column, 11);
    }

    #[test]
    fn locate_clamps_past_end() {
        let info = locate(SRC, SRC.len() + 100);
        assert_eq!(info.line, 4);
    }

    #[test]
    fn renders_the_documented_shape() {
        let offset = SRC.find("username").unwrap();
        let diag = Diagnostic::error(
            "E0001",
            "undefined variable `username`",
            Span::new(offset, offset + "username".len()),
        )
        .with_help("declare `username` with `let` before using it");

        let rendered = render(&diag, "main.kyro", SRC);
        let expected = "\
error[E0001]: undefined variable `username`

 --> main.kyro:2:11
  |
2 |     print(username)
  |           ^^^^^^^^

help: declare `username` with `let` before using it
";
        assert_eq!(rendered, expected);
    }

    #[test]
    fn expands_tabs_so_carets_line_up() {
        let src = "fn main() {\n\tprint(x)\n}\n";
        let offset = src.find('x').unwrap();
        let diag = Diagnostic::error("E0001", "undefined variable `x`", Span::point(offset));
        let rendered = render(&diag, "t.kyro", src);
        let caret_line = rendered
            .lines()
            .find(|l| l.contains('^'))
            .expect("caret line");
        let source_line = rendered
            .lines()
            .find(|l| l.contains("print(x)"))
            .expect("source line");
        assert_eq!(
            caret_line.chars().position(|c| c == '^'),
            source_line.chars().position(|c| c == 'x')
        );
    }

    #[test]
    fn global_diagnostics_have_no_snippet() {
        let diag = Diagnostic::global("E0500", "no `main` function");
        let rendered = render(&diag, "main.kyro", SRC);
        assert_eq!(rendered, "error[E0500]: no `main` function\n");
    }
}
