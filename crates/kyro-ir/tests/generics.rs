//! Generics survive materialization: a generic program, once checked and
//! materialized to concrete declarations, lowers to IR and evaluates there
//! with the same output as the AST interpreter.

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
        diagnostics.iter().map(|d: &Diagnostic| d.code).collect::<Vec<_>>()
    );
    program
}

/// Assert AST-interpreter and IR-evaluator outputs match `expected`.
fn assert_same_output(source: &str, expected: &str) {
    let program = materialized(source);
    let ast_ran = kyro_interpreter::run(&program);
    assert!(ast_ran.error.is_none(), "{:?}", ast_ran.error);
    assert_eq!(ast_ran.output, expected);

    let module = kyro_ir::lower(&program).expect("lower ok");
    assert!(kyro_ir::validate(&module).is_empty());
    let ran = kyro_ir::run(&module);
    assert!(ran.error.is_none(), "{:?}", ran.error);
    assert_eq!(ran.output, expected);
}

#[test]
fn generic_identity_over_int_and_string() {
    assert_same_output(
        "fn id<T>(x: T) -> T {\n    return x\n}\nfn main() {\n    print(id(41))\n    print(id(\"hi\"))\n}",
        "41\nhi\n",
    );
}

#[test]
fn generic_struct_with_printed_fields() {
    assert_same_output(
        "struct Pair<A, B> { first: A, second: B }\nfn main() {\n    let p = Pair { first: 1, second: \"s\" }\n    print(p.first)\n    print(p.second)\n}",
        "1\ns\n",
    );
}

#[test]
fn generic_enum_option_match() {
    assert_same_output(
        "enum Option<T> {\n    Some(T),\n    None\n}\nfn main() {\n    let o = Some(5)\n    match o {\n        Some(v) => print(v),\n        None => print(0)\n    }\n}",
        "5\n",
    );
}

#[test]
fn generic_recursive_function() {
    assert_same_output(
        "fn fact<T>(n: Int, acc: T) -> T {\n    if n <= 0 {\n        return acc\n    }\n    return fact(n - 1, acc)\n}\nfn main() {\n    print(fact(5, 7))\n}",
        "7\n",
    );
}

#[test]
fn two_instantiations_of_one_generic_enum() {
    // Q3 ruling: two instantiations of the same generic enum must coexist —
    // each value routes to its own enum's layout and variant namespace.
    assert_same_output(
        "enum Option<T> {\n    Some(T),\n    None\n}\nfn main() {\n    let a = Some(5)\n    let b = Some(\"s\")\n    match a {\n        Some(v) => print(v),\n        None => print(0)\n    }\n    match b {\n        Some(w) => print(w),\n        None => print(0)\n    }\n}",
        "5\ns\n",
    );
}
