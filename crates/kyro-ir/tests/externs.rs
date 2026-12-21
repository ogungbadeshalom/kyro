//! Extern declarations survive lowering: the host function's signature
//! registers in the module (so calls type-check and validate), and the IR
//! evaluator — which cannot execute foreign code — reports the call cleanly.

use kyro_diagnostics::Diagnostic;
use kyro_parser::parse;

/// Lex, parse, check-and-materialize, panic on any diagnostic.
fn materialized(source: &str) -> kyro_ast::Program {
    let lexed = kyro_lexer::lex(source);
    assert!(
        lexed.diagnostics.is_empty(),
        "lexer: {:?}",
        lexed.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>()
    );
    let parsed = parse(&lexed.tokens);
    assert!(
        parsed.diagnostics.is_empty(),
        "parser: {:?}",
        parsed.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>()
    );
    let (diagnostics, program) = kyro_semantics::check_and_lower_program(&parsed.program);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
            .iter()
            .map(|d: &Diagnostic| d.code)
            .collect::<Vec<_>>()
    );
    program
}

#[test]
fn extern_signatures_lower_and_validate() {
    let program = materialized(
        "extern fn kd_version() -> Int\nextern fn kd_set(n: Int, name: String)\nfn main() {\n    print(kd_version())\n}",
    );
    let module = kyro_ir::lower(&program).expect("lower ok");
    assert!(
        kyro_ir::validate(&module).is_empty(),
        "module with externs must validate"
    );
    // The module records the extern signatures for codegen.
    let externs = module.externs();
    assert_eq!(externs.len(), 2);
    let version = externs.iter().find(|e| e.name == "kd_version").unwrap();
    assert!(version.params.is_empty());
    assert_eq!(version.rets, vec![kyro_ir::ValueType::Int]);
    let set = externs.iter().find(|e| e.name == "kd_set").unwrap();
    assert_eq!(
        set.params,
        vec![kyro_ir::ValueType::Int, kyro_ir::ValueType::Str]
    );
    assert_eq!(set.rets, vec![kyro_ir::ValueType::Unit]);
}

#[test]
fn ir_evaluator_reports_extern_calls() {
    // The IR evaluator cannot execute foreign code; it must fail cleanly
    // (error, not panic) when a call targets an extern.
    let program = materialized(
        "extern fn kd_version() -> Int\nfn main() {\n    print(kd_version())\n}",
    );
    let module = kyro_ir::lower(&program).expect("lower ok");
    let ran = kyro_ir::run(&module);
    assert!(
        ran.error.is_some(),
        "extern calls cannot execute in the IR evaluator"
    );
}
