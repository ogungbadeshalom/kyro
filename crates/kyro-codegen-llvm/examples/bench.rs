//! M5 benchmarks: AST interpreter vs native profiles, reproducible.
//!
//! Run with `cargo run -p kyro-codegen-llvm --example bench --release`.
//! Methodology: N runs per configuration, median reported (single runs are
//! noise-prone); suite sources are fixed in this file so results are
//! comparable across commits; the interpreter and native paths run
//! identical algorithms. `shortcut: wall-clock std::time::Instant, median
//! of N runs, no warm-up statistics beyond that; indicative numbers only.`

use std::process::Command;
use std::time::Instant;

use kyro_codegen_llvm::{compile_with_opt, Opt};
use kyro_ir::{lower, validate};

/// One benchmark suite: a name and the Kyro source that exercises it.
struct Suite {
    name: &'static str,
    source: &'static str,
}

const SUITES: &[Suite] = &[
    Suite {
        name: "arith-loop",
        source: "\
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
",
    },
    Suite {
        name: "fib-recursion",
        source: "\
fn fib(n: Int) -> Int {
    if n < 2 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}

fn main() {
    print(fib(25))
}
",
    },
    Suite {
        name: "branching",
        source: "\
fn classify(n: Int) -> String {
    if n < 0 {
        return \"negative\"
    } else if n == 0 {
        return \"zero\"
    } else {
        return \"positive\"
    }
}

fn main() {
    var i = -50000
    var seen = 0
    while i < 50000 {
        if len(classify(i)) > 3 {
            seen = seen + 1
        }
        i = i + 1
    }
    print(seen)
}
",
    },
    Suite {
        name: "structs",
        source: "\
struct Point { x: Int, y: Int }

fn sum(p: Point) -> Int {
    return p.x + p.y
}

fn make(x: Int, y: Int) -> Point {
    return Point { x: x, y: y }
}

fn main() {
    var total = 0
    var i = 0
    while i < 300000 {
        let p = make(i, i + 1)
        total = total + sum(p)
        i = i + 1
    }
    print(total)
}
",
    },
    Suite {
        name: "string-pass",
        // ADR-0005 read-copy cost probe: every call to `consume` copies its
        // String argument (M35a boundary copies). Median wall-clock vs the
        // int-heavy suites shows whether copies dominate and borrow
        // ergonomics (read-only borrows) are worth designing.
        source: "\
fn consume(s: String) -> Int {
    return len(s) + code_at(s, 0)
}

fn main() {
    var total = 0
    var i = 0
    while i < 300000 {
        total = total + consume(\"abcdefgh\") + consume(\"ijklmnop\")
        i = i + 1
    }
    print(total)
}
",
    },
    Suite {
        name: "array-pass",
        // M35c unique-handle copy cost probe: passing an Array<Str> to a
        // function copies the table (shallow) at the call site.
        source: "\
fn head(items: Array<String>) -> Int {
    return len(items[0])
}

fn main() {
    var total = 0
    var i = 0
    while i < 300000 {
        let xs = [\"aa\", \"bb\", \"cc\", \"dd\"]
        total = total + head(xs) + head(xs)
        i = i + 1
    }
    print(total)
}
",
    },
];

const RUNS: usize = 5;

fn checked_program(source: &str) -> kyro_ast::Program {
    let lexed = kyro_lexer::lex(source);
    let parsed = kyro_parser::parse(&lexed.tokens);
    assert!(
        kyro_semantics::check(&parsed.program).is_empty(),
        "benchmark source must be valid"
    );
    parsed.program
}

fn median(mut times: Vec<std::time::Duration>) -> std::time::Duration {
    times.sort();
    times[times.len() / 2]
}

fn interpreter(source: &str, name: &'static str) {
    let program = checked_program(source);
    let mut times = Vec::new();
    let mut output = String::new();
    for _ in 0..RUNS {
        let started = Instant::now();
        let outcome = kyro_interpreter::run(&program);
        times.push(started.elapsed());
        assert!(outcome.error.is_none());
        output = outcome.output.trim().to_string();
    }
    println!(
        "  {:<14} interpreter {:<9} {:>10.1?}  -> {}",
        name,
        "",
        median(times),
        output
    );
}

fn suite_name(source: &str) -> &'static str {
    SUITES
        .iter()
        .find(|suite| suite.source == source)
        .map(|suite| suite.name)
        .unwrap_or("?")
}

fn native(source: &str, opt: Opt) {
    let program = checked_program(source);
    let module = lower(&program).expect("lowering");
    assert!(validate(&module).is_empty(), "validation");

    let exe = std::env::temp_dir().join(format!(
        "kyro-bench-{}-{}.exe",
        opt.name(),
        suite_name(source)
    ));
    let compile_started = Instant::now();
    compile_with_opt(&module, &exe, opt).expect("native build");
    let compile_elapsed = compile_started.elapsed();

    let mut times = Vec::new();
    let mut output = String::new();
    for _ in 0..RUNS {
        let started = Instant::now();
        let result = std::process::Command::new(&exe).output().expect("exe runs");
        times.push(started.elapsed());
        output = String::from_utf8_lossy(&result.stdout).trim().to_string();
    }
    println!(
        "  {:<14} native {:<9} {:>10.1?}  -> {}  (compile {compile_elapsed:.1?})",
        suite_name(source),
        opt.name(),
        median(times),
        output
    );
}

fn find_clang_path() -> Option<std::path::PathBuf> {
    let candidates = [
        std::path::PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe"),
        std::path::PathBuf::from("clang"),
    ];
    candidates
        .into_iter()
        .find(|path| match Command::new(path).arg("--version").output() {
            Ok(output) => output.status.success(),
            Err(_) => false,
        })
}

fn main() {
    println!(
        "Kyro benchmarks: {} suites, median of {RUNS} runs",
        SUITES.len()
    );
    println!("Machine/versions are printed below for reproducibility.");
    println!(
        "  os: {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    match find_clang_path() {
        Some(clang) => {
            let output = Command::new(clang).arg("--version").output().expect("version");
            let first = String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            println!("  clang: {first}");
        }
        None => println!("  clang: not found"),
    }
    println!();
    for suite in SUITES {
        println!("{}", suite.name);
        interpreter(suite.source, suite.name);
        for opt in [Opt::Debug, Opt::Release, Opt::ReleaseLto, Opt::Size] {
            native(suite.source, opt);
        }
        println!();
    }
}
