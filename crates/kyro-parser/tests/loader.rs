//! The multi-file loader: imports resolve to files, cycle and missing-module
//! errors fire, and merged programs pass through semantics.

use std::path::PathBuf;

use kyro_diagnostics::Diagnostic;
use kyro_parser::load;
use kyro_semantics::check;

static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Write `files` into a fresh temp directory and return its path.
fn fixture(files: &[(&str, &str)]) -> PathBuf {
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kyro-loader-test-{}-{}", std::process::id(), id));
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    for (name, source) in files {
        std::fs::write(dir.join(name), source).expect("write fixture file");
    }
    dir
}

fn codes(diagnostics: &[Diagnostic]) -> Vec<&'static str> {
    diagnostics.iter().map(|d| d.code).collect()
}

#[test]
fn two_files_merge_and_check_clean() {
    let dir = fixture(&[
        (
            "main.kyro",
            "import math_utils\nfn main() { print(double(21)) }\n",
        ),
        (
            "math_utils.kyro",
            "fn double(x: Int) -> Int {\n    return x * 2\n}\n",
        ),
    ]);
    let output = load(&dir.join("main.kyro")).expect("load ok");
    assert_eq!(output.files.len(), 2);
    assert_eq!(output.files[0].0, dir.join("main.kyro").to_string_lossy());
    assert_eq!(
        output.files[1].0,
        dir.join("math_utils.kyro").to_string_lossy()
    );
    assert!(check(&output.program).is_empty(), "expected clean check");
}

#[test]
fn transitive_imports_are_visible() {
    let dir = fixture(&[
        ("main.kyro", "import a\nfn main() { print(avalue() + bvalue()) }\n"),
        ("a.kyro", "import b\nfn avalue() -> Int {\n    return 1\n}\n"),
        ("b.kyro", "fn bvalue() -> Int {\n    return 2\n}\n"),
    ]);
    let output = load(&dir.join("main.kyro")).expect("load ok");
    assert_eq!(output.files.len(), 3);
    assert!(check(&output.program).is_empty());
}

#[test]
fn diamond_imports_load_once() {
    let dir = fixture(&[
        (
            "main.kyro",
            "import a\nimport b\nfn main() { print(af() + bf() + cf()) }\n",
        ),
        ("a.kyro", "import c\nfn af() -> Int {\n    return 1\n}\n"),
        ("b.kyro", "import c\nfn bf() -> Int {\n    return 2\n}\n"),
        ("c.kyro", "fn cf() -> Int {\n    return 3\n}\n"),
    ]);
    let output = load(&dir.join("main.kyro")).expect("load ok");
    assert_eq!(output.files.len(), 4, "c must load once");
    assert!(check(&output.program).is_empty());
}

#[test]
fn missing_module_reports_e0250() {
    let dir = fixture(&[("main.kyro", "import nope\nfn main() {}\n")]);
    let errors = load(&dir.join("main.kyro")).expect_err("missing module");
    assert_eq!(codes(&errors), vec!["E0250"]);
    let message = &errors[0].message;
    assert!(message.contains("nope"), "message: {message}");
    let help = errors[0].help.as_deref().unwrap_or("");
    assert!(help.contains("nope.kyro"), "help: {help}");
}

#[test]
fn import_cycle_reports_e0251() {
    let dir = fixture(&[
        ("main.kyro", "import b\nfn main() {}\n"),
        ("b.kyro", "import main\nfn bonly() -> Int {\n    return 1\n}\n"),
    ]);
    let errors = load(&dir.join("main.kyro")).expect_err("cycle");
    assert_eq!(codes(&errors), vec!["E0251"]);
}

#[test]
fn self_import_is_a_cycle() {
    let dir = fixture(&[
        ("main.kyro", "import b\nfn main() {}\n"),
        ("b.kyro", "import b\nfn bonly() -> Int {\n    return 1\n}\n"),
    ]);
    let errors = load(&dir.join("main.kyro")).expect_err("self cycle");
    assert_eq!(codes(&errors), vec!["E0251"]);
}

#[test]
fn cycle_not_through_the_entry_is_detected() {
    // main -> b -> c -> b: the cycle never touches the entry file.
    let dir = fixture(&[
        ("main.kyro", "import b\nfn main() {}\n"),
        ("b.kyro", "import c\nfn bonly() -> Int {\n    return 1\n}\n"),
        ("c.kyro", "import b\nfn conly() -> Int {\n    return 2\n}\n"),
    ]);
    let errors = load(&dir.join("main.kyro")).expect_err("indirect cycle");
    assert_eq!(codes(&errors), vec!["E0251"]);
}

#[test]
fn duplicate_across_files_reaches_e0302() {
    let dir = fixture(&[
        (
            "main.kyro",
            "import other\nfn main() { print(f()) }\nfn f() -> Int {\n    return 1\n}\n",
        ),
        ("other.kyro", "fn f() -> Int {\n    return 2\n}\n"),
    ]);
    let output = load(&dir.join("main.kyro")).expect("load ok");
    let codes_seen = codes(&check(&output.program));
    assert!(codes_seen.contains(&"E0302"), "codes: {codes_seen:?}");
}

#[test]
fn parse_error_in_imported_file_surfaces() {
    let dir = fixture(&[
        ("main.kyro", "import broken\nfn main() {}\n"),
        ("broken.kyro", "fn oops( {}\n"),
    ]);
    let errors = load(&dir.join("main.kyro")).expect_err("broken import");
    // A broken param list produces a short cascade; what matters is that the
    // imported file's parse diagnostics, not the entry file's, come back.
    assert!(
        codes(&errors).contains(&"E0200"),
        "codes: {:?}",
        codes(&errors)
    );
}
