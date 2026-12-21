//! Spans carry a file index and diagnostics render against the right file.

use kyro_diagnostics::{render_files, set_file, Span};

#[test]
fn spans_stamp_the_current_file() {
    set_file(42);
    assert_eq!(Span::new(2, 5).file, 42);
    assert_eq!(Span::point(7).file, 42);
    set_file(0);
    assert_eq!(Span::new(1, 2).file, 0);
}

#[test]
fn render_files_picks_the_source_by_span_file() {
    let files = [("a.kyro", "aaaa\n"), ("b.kyro", "bbbb\n")];
    let diag = kyro_diagnostics::Diagnostic::error("E0250", "boom", Span::new(0, 4).with_file(1));
    let text = render_files(&diag, &files);
    assert!(
        text.contains("b.kyro:1:1"),
        "expected b.kyro location, got:\n{text}"
    );
    assert!(text.contains("bbbb"), "got:\n{text}");
}

#[test]
fn render_files_out_of_range_file_falls_back_to_first() {
    let files = [("a.kyro", "aaaa\n")];
    let diag = kyro_diagnostics::Diagnostic::error("E0250", "boom", Span::new(0, 4).with_file(99));
    let text = render_files(&diag, &files);
    assert!(text.contains("a.kyro"), "got:\n{text}");
}

#[test]
fn render_still_works_for_a_single_file() {
    let diag = kyro_diagnostics::Diagnostic::error("E0250", "boom", Span::new(0, 2));
    let text = kyro_diagnostics::render(&diag, "only.kyro", "xx\n");
    assert!(text.contains("only.kyro:1:1"), "got:\n{text}");
}
