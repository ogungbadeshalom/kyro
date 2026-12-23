//! Dumps the LLVM IR for a program file, for debugging codegen.
//! usage: cargo run -p kyro-codegen-llvm --example dump_ir -- path.kyro
fn main() {
    let path = std::env::args().nth(1).expect("usage: dump_ir <file.kyro>");
    let src = std::fs::read_to_string(path).expect("read failed");
    let lexed = kyro_lexer::lex(&src);
    let parsed = kyro_parser::parse(&lexed.tokens);
    let module = kyro_ir::lower(&parsed.program).unwrap();
    print!("{}", kyro_codegen_llvm::emit_module(&module));
}