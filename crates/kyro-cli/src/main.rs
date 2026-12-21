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

/// Load (following imports), lex, parse, and check. Prints every diagnostic
/// and returns `None` if any were found. On success returns the merged
/// program plus `(path, source)` per span-file index for rendering.
fn frontend(path: &str) -> Option<(Program, Vec<(String, String)>)> {
    // The entry file is read here, not in the loader, so an unreadable entry
    // keeps its long-standing "cannot read" error distinct from a missing
    // import's E0250.
    let entry_source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("kyro: cannot read `{path}`: {error}");
            return None;
        }
    };
    let outcome = kyro_parser::load_entry(Path::new(path), &entry_source);
    // Load-time diagnostics (missing module, cycles, parse errors in imported
    // files) name files by path in their message or help, so message-level
    // rendering without source context covers them — except the entry file's
    // own lex/parse errors, whose source is in hand and which render fully,
    // exactly as they did before modules existed.
    let (program, files) = match outcome {
        Ok(outcome) => (outcome.program, outcome.files),
        Err(diagnostics) => {
            eprintln!();
            for diagnostic in &diagnostics {
                // Only file-0 spans can be rendered against the entry source;
                // diagnostics from other files (or without spans) have no
                // source available at this point.
                if matches!(diagnostic.span, Some(span) if span.file == 0) {
                    eprint!("{}", render(diagnostic, path, &entry_source));
                } else {
                    eprintln!("error[{}]: {}", diagnostic.code, diagnostic.message);
                    if let Some(help) = &diagnostic.help {
                        eprintln!();
                        eprintln!("help: {help}");
                    }
                }
            }
            return None;
        }
    };
    let (diagnostics, program) = kyro_semantics::check_and_lower_program(&program);
    if !diagnostics.is_empty() {
        eprintln!();
        for diagnostic in &diagnostics {
            let (render_file, render_source) =
                file_source(path, diagnostic.span.map(|s| s.file as usize).unwrap_or(0), &files);
            eprint!("{}", render(diagnostic, &render_file, &render_source));
        }
        return None;
    }
    Some((program, files))
}

/// The `(path, source)` for a span file index, defaulting to the entry file's
/// path with empty source when the index is out of range.
fn file_source<'a>(entry: &str, index: usize, files: &'a [(String, String)]) -> (String, &'a str) {
    match files.get(index) {
        Some((path, source)) => (path.clone(), source.as_str()),
        None => (entry.to_string(), ""),
    }
}

fn run_command(args: &[String]) -> ExitCode {
    let Some(path) = args.first() else {
        eprintln!("kyro: usage: kyro run <file.kyro>");
        return ExitCode::from(EXIT_USAGE);
    };
    let Some((program, files)) = frontend(path) else {
        return ExitCode::from(EXIT_ERROR);
    };

    // Externs execute as native code linked by `kyro build`; the tree-walking
    // interpreter has no implementation for them.
    if !program.externs.is_empty() {
        eprintln!(
            "error[E0954]: `{}` uses extern functions, which require `kyro build` — the interpreter cannot execute host code",
            path
        );
        return ExitCode::from(EXIT_ERROR);
    }

    let outcome = kyro_interpreter::run(&program);
    print!("{}", outcome.output);

    if let Some(diagnostic) = outcome.error {
        eprintln!();
        let (render_file, render_source) =
            file_source(path, diagnostic.span.map(|s| s.file as usize).unwrap_or(0), &files);
        eprint!("{}", render(&diagnostic, &render_file, &render_source));
        return ExitCode::from(EXIT_ERROR);
    }
    ExitCode::SUCCESS
}

fn check_command(args: &[String]) -> ExitCode {
    let Some(path) = args.first() else {
        eprintln!("kyro: usage: kyro check <file.kyro>");
        return ExitCode::from(EXIT_USAGE);
    };
    match frontend(path) {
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
    let Some((program, files)) = frontend(path) else {
        return ExitCode::from(EXIT_ERROR);
    };

    let module = match kyro_ir::lower(&program) {
        Ok(module) => module,
        Err(diagnostics) => {
            eprintln!();
            for diagnostic in &diagnostics {
                let (render_file, render_source) = file_source(
                    path,
                    diagnostic.span.map(|s| s.file as usize).unwrap_or(0),
                    &files,
                );
                eprint!("{}", render(diagnostic, &render_file, &render_source));
            }
            return ExitCode::from(EXIT_ERROR);
        }
    };
    let validation = kyro_ir::validate(&module);
    if !validation.is_empty() {
        eprintln!();
        for diagnostic in &validation {
            let (render_file, render_source) = file_source(
                path,
                diagnostic.span.map(|s| s.file as usize).unwrap_or(0),
                &files,
            );
            eprint!("{}", render(diagnostic, &render_file, &render_source));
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
        let (render_file, render_source) =
            file_source(path, diagnostic.span.map(|s| s.file as usize).unwrap_or(0), &files);
        eprint!("{}", render(&diagnostic, &render_file, &render_source));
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
