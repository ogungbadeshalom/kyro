//! Modules survive lowering: a multi-file program lowered to IR and evaluated
//! there produces the same output as the AST interpreter.

use std::path::PathBuf;

use kyro_diagnostics::Diagnostic;
use kyro_parser::load;

static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn fixture(files: &[(&str, &str)]) -> PathBuf {
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kyro-ir-modules-{}-{}", std::process::id(), id));
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    for (name, source) in files {
        std::fs::write(dir.join(name), source).expect("write fixture file");
    }
    dir
}

/// Load + check a fixture, panicking with rendered diagnostics on failure.
fn checked(files: &[(&str, &str)]) -> kyro_ast::Program {
    let dir = fixture(files);
    let outcome = load(&dir.join("main.kyro")).expect("load ok");
    let diagnostics = kyro_semantics::check(&outcome.program);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics.iter().map(|d: &Diagnostic| d.code).collect::<Vec<_>>()
    );
    outcome.program
}

#[test]
fn lowered_module_matches_interpreter() {
    let program = checked(&[
        ("main.kyro", "import math_utils\nfn main() { print(double(21)) }\n"),
        (
            "math_utils.kyro",
            "fn double(x: Int) -> Int {\n    return x * 2\n}\n",
        ),
    ]);
    let expected = kyro_interpreter::run(&program);
    assert!(expected.error.is_none());
    assert_eq!(expected.output, "42\n");

    let module = kyro_ir::lower(&program).expect("lower ok");
    assert!(kyro_ir::validate(&module).is_empty());
    let ran = kyro_ir::run(&module);
    assert!(ran.error.is_none(), "{:?}", ran.error);
    assert_eq!(ran.output, "42\n");
}

#[test]
fn imported_struct_with_method_lowers_and_runs() {
    let program = checked(&[
        (
            "main.kyro",
            "import shapes\nfn main() {\n    let p = origin()\n    print(p.distance())\n}\n",
        ),
        (
            "shapes.kyro",
            "struct Point { x: Float, y: Float }\nimpl Point {\n    fn distance(self) -> Float {\n        return 0.0\n    }\n}\nfn origin() -> Point {\n    return Point { x: 0.0, y: 0.0 }\n}\n",
        ),
    ]);
    let expected = kyro_interpreter::run(&program);
    assert!(expected.error.is_none());
    assert_eq!(expected.output, "0\n");

    let module = kyro_ir::lower(&program).expect("lower ok");
    assert!(kyro_ir::validate(&module).is_empty());
    let ran = kyro_ir::run(&module);
    assert!(ran.error.is_none(), "{:?}", ran.error);
    assert_eq!(ran.output, "0\n");
}
