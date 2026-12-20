//! M5 benchmarks: AST interpreter vs native (clang -O0 and -O2).
//!
//! Run with `cargo run -p kyro-codegen-llvm --example bench --release`.
//! `shortcut: wall-clock timings with std Instant, no statistics; indicative
//! numbers only.`

use std::time::Instant;

use kyro_codegen_llvm::{compile_with_opt, Opt};
use kyro_ir::{lower, validate};

const SOURCE: &str = "\
fn work(n: Int) -> Int {
    var total = 0
    var i = 0
    while i < n {
        total = total + i * 2 - 1
        i = i + 1
    }
    return total
}

fn main() {
    print(work(3000000))
}
";

fn interpreter_output() {
    let lexed = kyro_lexer::lex(SOURCE);
    let parsed = kyro_parser::parse(&lexed.tokens);
    assert!(kyro_semantics::check(&parsed.program).is_empty());
    let started = Instant::now();
    let outcome = kyro_interpreter::run(&parsed.program);
    let elapsed = started.elapsed();
    assert!(outcome.error.is_none());
    println!("interpreter : {:>10.1?}  {}", elapsed, outcome.output.trim());
}

fn native(opt: Opt, label: &str) {
    let lexed = kyro_lexer::lex(SOURCE);
    let parsed = kyro_parser::parse(&lexed.tokens);
    assert!(kyro_semantics::check(&parsed.program).is_empty());
    let module = lower(&parsed.program).unwrap();
    assert!(validate(&module).is_empty());

    let exe = std::env::temp_dir()
        .join("kyro-bench")
        .join(match opt {
            Opt::Debug => "bench_o0.exe",
            Opt::Release => "bench_o2.exe",
        });
    let _ = std::fs::create_dir_all(exe.parent().unwrap());

    let compile_started = Instant::now();
    compile_with_opt(&module, &exe, opt).expect("native build succeeds");
    let compile_elapsed = compile_started.elapsed();

    let run_started = Instant::now();
    let output = std::process::Command::new(&exe).output().expect("exe runs");
    let run_elapsed = run_started.elapsed();

    println!(
        "{label:<11}: {:>10.1?}  {}  (compile {compile_elapsed:.1?})",
        run_elapsed,
        String::from_utf8_lossy(&output.stdout).trim()
    );
}

fn main() {
    println!("Kyro benchmark: work(3_000_000), 1 run each");
    interpreter_output();
    native(Opt::Debug, "native -O0");
    native(Opt::Release, "native -O2");
}
