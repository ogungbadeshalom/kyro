//! The `kyro` command-line driver.

use std::path::Path;
use std::process::ExitCode;

use kyro_ast::Program;
use kyro_diagnostics::render;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const EXIT_ERROR: u8 = 1;
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => run_command(&args[1..]),
        Some("check") => check_command(&args[1..]),
        Some("new") => new_command(&args[1..]),
        Some("version") | Some("--version") | Some("-V") => {
            println!("kyro {VERSION}");
            ExitCode::SUCCESS
        }
        Some("help") | Some("--help") | Some("-h") => {
            print_usage();
            ExitCode::SUCCESS
        }
        Some("build") => build_command(&args[1..]),
        Some(verb @ ("test" | "fmt" | "clean")) => {
            eprintln!("kyro: `{verb}` is not implemented yet");
            ExitCode::from(EXIT_USAGE)
        }
        Some(other) => {
            eprintln!("kyro: unknown command `{other}`");
            print_usage();
            ExitCode::from(EXIT_USAGE)
        }
        None => {
            print_usage();
            ExitCode::from(EXIT_USAGE)
        }
    }
}

fn print_usage() {
    eprintln!(
        "\
kyro {VERSION}

usage:
  kyro run <file.kyro>    compile and run a program
  kyro check <file.kyro>  report diagnostics without running
  kyro build <file.kyro>  compile to a native executable
                          (--release optimizes with clang -O2;
                           --profile=P picks debug, release,
                           release-lto, or size)
  kyro new <directory>    create a starter project
  kyro version            print the version
  kyro help               show this message"
    );
}

/// Lex and parse. Prints every diagnostic and returns `None` if any were found.
fn frontend(source: &str, file: &str) -> Option<Program> {
    let lexed = kyro_lexer::lex(source);
    let mut diagnostics = lexed.diagnostics;
    let mut program = None;

    if diagnostics.is_empty() {
        let parsed = kyro_parser::parse(&lexed.tokens);
        diagnostics = parsed.diagnostics;
        if diagnostics.is_empty() {
            diagnostics = kyro_semantics::check(&parsed.program);
            if diagnostics.is_empty() {
                program = Some(parsed.program);
            }
        }
    }

    if diagnostics.is_empty() {
        return program;
    }

    eprintln!();
    for diagnostic in &diagnostics {
        eprint!("{}", render(diagnostic, file, source));
    }
    None
}

fn read_source(path: &str) -> Result<String, ExitCode> {
    std::fs::read_to_string(path).map_err(|error| {
        eprintln!("kyro: cannot read `{path}`: {error}");
        ExitCode::from(EXIT_ERROR)
    })
}

fn run_command(args: &[String]) -> ExitCode {
    let Some(path) = args.first() else {
        eprintln!("kyro: usage: kyro run <file.kyro>");
        return ExitCode::from(EXIT_USAGE);
    };
    let source = match read_source(path) {
        Ok(source) => source,
        Err(code) => return code,
    };
    let Some(program) = frontend(&source, path) else {
        return ExitCode::from(EXIT_ERROR);
    };

    let outcome = kyro_interpreter::run(&program);
    print!("{}", outcome.output);

    if let Some(diagnostic) = outcome.error {
        eprintln!();
        eprint!("{}", render(&diagnostic, path, &source));
        return ExitCode::from(EXIT_ERROR);
    }
    ExitCode::SUCCESS
}

fn check_command(args: &[String]) -> ExitCode {
    let Some(path) = args.first() else {
        eprintln!("kyro: usage: kyro check <file.kyro>");
        return ExitCode::from(EXIT_USAGE);
    };
    let source = match read_source(path) {
        Ok(source) => source,
        Err(code) => return code,
    };
    match frontend(&source, path) {
        Some(_) => ExitCode::SUCCESS,
        None => ExitCode::from(EXIT_ERROR),
    }
}

fn build_command(args: &[String]) -> ExitCode {
    let mut release = false;
    let mut profile: Option<kyro_codegen_llvm::Opt> = None;
    let mut positional: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--release" => release = true,
            other => {
                if let Some(rest) = other.strip_prefix("--profile=") {
                    profile = kyro_codegen_llvm::Opt::from_name(rest);
                    if profile.is_none() {
                        eprintln!(
                            "kyro: unknown profile `{rest}` (debug, release, release-lto, size)"
                        );
                        return ExitCode::from(EXIT_USAGE);
                    }
                } else {
                    positional.push(other);
                }
            }
        }
    }
    let Some(path) = positional.first() else {
        eprintln!(
            "kyro: usage: kyro build [--release] [--profile=debug|release|release-lto|size] <file.kyro>"
        );
        return ExitCode::from(EXIT_USAGE);
    };
    let source = match read_source(path) {
        Ok(source) => source,
        Err(code) => return code,
    };
    let Some(program) = frontend(&source, path) else {
        return ExitCode::from(EXIT_ERROR);
    };

    let module = match kyro_ir::lower(&program) {
        Ok(module) => module,
        Err(diagnostics) => {
            eprintln!();
            for diagnostic in &diagnostics {
                eprint!("{}", render(diagnostic, path, &source));
            }
            return ExitCode::from(EXIT_ERROR);
        }
    };
    let validation = kyro_ir::validate(&module);
    if !validation.is_empty() {
        eprintln!();
        for diagnostic in &validation {
            eprint!("{}", render(diagnostic, path, &source));
        }
        return ExitCode::from(EXIT_ERROR);
    }

    let output = Path::new(path).with_extension("exe");
    let opt = if release {
        kyro_codegen_llvm::Opt::Release
    } else {
        profile.unwrap_or(kyro_codegen_llvm::Opt::Debug)
    };
    if let Err(diagnostic) = kyro_codegen_llvm::compile_with_opt(&module, &output, opt) {
        eprintln!();
        eprint!("{}", render(&diagnostic, path, &source));
        return ExitCode::from(EXIT_ERROR);
    }

    println!("Compiled {}", output.display());
    ExitCode::SUCCESS
}

const STARTER_PROGRAM: &str = "fn main() {\n    print(\"Hello from Kyro!\")\n}\n";

fn new_command(args: &[String]) -> ExitCode {
    let Some(dir) = args.first() else {
        eprintln!("kyro: usage: kyro new <directory>");
        return ExitCode::from(EXIT_USAGE);
    };
    let root = Path::new(dir);
    if root.exists() {
        eprintln!("kyro: `{dir}` already exists");
        return ExitCode::from(EXIT_ERROR);
    }
    if let Err(error) = std::fs::create_dir_all(root) {
        eprintln!("kyro: cannot create `{dir}`: {error}");
        return ExitCode::from(EXIT_ERROR);
    }
    let main_file = root.join("main.kyro");
    if let Err(error) = std::fs::write(&main_file, STARTER_PROGRAM) {
        eprintln!("kyro: cannot write `{}`: {error}", main_file.display());
        return ExitCode::from(EXIT_ERROR);
    }
    println!("Created {dir}/main.kyro");
    println!();
    println!("Run it with:");
    println!("  kyro run {dir}/main.kyro");
    ExitCode::SUCCESS
}
