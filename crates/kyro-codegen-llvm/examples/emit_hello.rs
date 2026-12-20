//! Dumps the LLVM IR text for a small program, for debugging codegen.
//!
//! `cargo run -p kyro-codegen-llvm --example emit_hello`

fn main() {
    let src = "fn main() {\nprint(1 + 2 * 3)\nprint(7 / 2)\nprint(1.5 + 2.5)\n}\n";
    let lexed = kyro_lexer::lex(src);
    let parsed = kyro_parser::parse(&lexed.tokens);
    let module = kyro_ir::lower(&parsed.program).unwrap();
    print!("{}", kyro_codegen_llvm::emit_module(&module));
}
