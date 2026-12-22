//! Prints the lowered IR of an example, for debugging lowering problems.
//!
//! `cargo run -p kyro-ir --example dump -- control_flow`

use kyro_ir::lower;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let name = args.get(1).map(String::as_str).unwrap_or("control_flow");
    let source = if name == "shadowing" {
        "\
fn main() {
    let x = 1
    if true {
        let x = 2
        print(x)
    }
    print(x)
}"
        .to_string()
    } else if name.ends_with(".kyro") {
        std::fs::read_to_string(name).expect("file exists")
    } else {
        let mut path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        path.pop();
        path.pop();
        path.push("examples");
        path.push(name);
        path.push("main.kyro");
        std::fs::read_to_string(&path).expect("example exists")
    };

    let lexed = kyro_lexer::lex(&source);
    let parsed = kyro_parser::parse(&lexed.tokens);
    let diagnostics = kyro_semantics::check(&parsed.program);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let module = lower(&parsed.program).expect("lowering failed");
    let validation = kyro_ir::validate(&module);
    if !validation.is_empty() {
        for diagnostic in &validation {
            eprintln!("{}", kyro_diagnostics::render(diagnostic, name, &source));
        }
    }

    for function in &module.functions {
        println!("fn {} -> {:?}", function.name, function.rets);
        for (index, slot) in function.slots.iter().enumerate() {
            println!(
                "  slot {}: {} : {} (mutable={})",
                index,
                slot.name,
                slot.ty.name(),
                slot.mutable
            );
        }
        for (block_index, block) in function.blocks.iter().enumerate() {
            println!("  block {block_index}:");
            for instruction in &block.instructions {
                println!("    {instruction:?}");
            }
            println!("    {:?}", block.terminator);
        }
    }
}
