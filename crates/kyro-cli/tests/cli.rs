use std::path::PathBuf;
use std::process::{Command, Output};

fn kyro(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kyro"))
        .args(args)
        .output()
        .expect("failed to run kyro")
}

fn example(name: &str) -> String {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.pop(); // crates
    path.pop(); // repository root
    path.push("examples");
    path.push(name);
    path.push("main.kyro");
    path.to_string_lossy().into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn runs_hello_world() {
    let output = kyro(&["run", &example("hello_world")]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "Hello from Kyro!\n");
}

#[test]
fn runs_variables_example() {
    let output = kyro(&["run", &example("variables")]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "Kyro\n25\n98.5\n99.5\n");
}

#[test]
fn runs_functions_example() {
    let output = kyro(&["run", &example("functions")]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "30\n3628800\n");
}

#[test]
fn runs_control_flow_example() {
    let output = kyro(&["run", &example("control_flow")]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "Adult\nMinor\n1\n3\n5\n7\n",
        "classify results and odd numbers 1..8"
    );
}

#[test]
fn check_accepts_a_valid_program_silently() {
    let output = kyro(&["check", &example("control_flow")]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert_eq!(stderr(&output), "");
}

#[test]
fn check_reports_undefined_variable_in_the_documented_format() {
    let source = "fn main() {\n    print(username)\n}\n";
    let dir = std::env::temp_dir().join(format!("kyro-cli-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("undefined.kyro");
    std::fs::write(&file, source).unwrap();

    let output = kyro(&["check", file.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("error[E0001]: undefined variable `username`"), "stderr: {err}");
    assert!(err.contains("--> "), "stderr: {err}");
    assert!(err.contains("2 |     print(username)"), "stderr: {err}");
    assert!(err.contains("^^^^^^^^"), "stderr: {err}");
    assert!(err.contains("help: declare `username` with `let` before using it"), "stderr: {err}");
}

#[test]
fn check_reports_type_errors_before_running() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-type-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("typed.kyro");
    std::fs::write(&file, "fn main() {\n    print(\"before\")\n    print(1 + 2.0)\n}\n").unwrap();

    let output = kyro(&["check", file.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("error[E0400]"), "stderr: {}", stderr(&output));
}

#[test]
fn run_does_not_execute_a_program_that_fails_type_checking() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-norun-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("typed.kyro");
    std::fs::write(&file, "fn main() {\n    print(\"before\")\n    print(1 + 2.0)\n}\n").unwrap();

    let output = kyro(&["run", file.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("error[E0400]"));
}

#[test]
fn check_reports_syntax_errors_without_running() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-syntax-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bad.kyro");
    std::fs::write(&file, "fn main( {\n}\n").unwrap();

    let output = kyro(&["check", file.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("error[E0200]"), "stderr: {}", stderr(&output));
    // The source snippet and caret must survive the multi-file frontend.
    assert!(stderr(&output).contains("bad.kyro:1"), "stderr: {}", stderr(&output));
    assert!(stderr(&output).contains("fn main( {"), "stderr: {}", stderr(&output));
}

#[test]
fn run_reports_a_runtime_error_and_exits_nonzero() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-runtime-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("divzero.kyro");
    std::fs::write(&file, "fn main() {\n    print(1 / 0)\n}\n").unwrap();

    let output = kyro(&["run", file.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("error[E0401]: division by zero"));
}

#[test]
fn missing_file_is_reported() {
    let output = kyro(&["run", "does-not-exist.kyro"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("cannot read `does-not-exist.kyro`"));
}

#[test]
fn run_fails_cleanly_on_extern_programs() {
    // The interpreter cannot execute host (C ABI) code; `kyro build` can.
    let dir = std::env::temp_dir().join(format!("kyro-cli-extern-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("extern.kyro");
    std::fs::write(&file, "extern fn kd_version() -> Int\n\nfn main() {\n    print(kd_version())\n}\n").unwrap();

    let output = kyro(&["run", file.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    let err = stderr(&output);
    assert!(err.contains("E0954"), "stderr: {err}");
    assert!(err.contains("`kyro build`"), "stderr: {err}");
}

#[test]
fn version_prints_the_crate_version() {
    let output = kyro(&["version"]);
    assert!(output.status.success());
    assert_eq!(stdout(&output), format!("kyro {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_command_is_a_usage_error() {
    let output = kyro(&["frobnicate"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("unknown command `frobnicate`"));
}

#[test]
fn dev_without_a_file_is_a_usage_error() {
    let output = kyro(&["dev"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("kyro dev <file.kyro>"));
}

#[test]
fn dev_relies_on_a_missing_source() {
    // A source that vanishes ends the watch loop cleanly; a missing one
    // is an error up front.
    let output = kyro(&["dev", "no/such/file.kyro"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("cannot read"));
}

#[test]
fn unimplemented_commands_say_so_instead_of_pretending() {
    for verb in ["test", "fmt", "clean"] {
        let output = kyro(&[verb]);
        assert_eq!(output.status.code(), Some(2), "{verb}");
        assert!(
            stderr(&output).contains("is not implemented yet"),
            "{verb}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn build_produces_a_running_native_executable() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("adder.kyro");
    std::fs::write(
        &file,
        "fn add(a: Int, b: Int) -> Int {\n    return a + b\n}\n\nfn main() {\n    print(add(20, 22))\n}\n",
    )
    .unwrap();

    let built = kyro(&["build", file.to_str().unwrap()]);
    assert!(built.status.success(), "stderr: {}", stderr(&built));
    assert!(
        stdout(&built).contains("Compiled"),
        "stdout: {}",
        stdout(&built)
    );

    let exe = dir.join("adder.exe");
    assert!(exe.exists(), "executable missing: {}", exe.display());
    let ran = Command::new(&exe).output().expect("failed to run exe");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&ran.stdout).replace("\r\n", "\n"), "42\n");
}

#[test]
fn build_release_produces_an_optimized_executable() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-build-rel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("adder.kyro");
    std::fs::write(&file, "fn main() {\n    print(6 * 7)\n}\n").unwrap();

    let built = kyro(&["build", "--release", file.to_str().unwrap()]);
    assert!(built.status.success(), "stderr: {}", stderr(&built));
    assert!(
        stdout(&built).contains("Compiled"),
        "stdout: {}",
        stdout(&built)
    );

    let exe = dir.join("adder.exe");
    assert!(exe.exists(), "executable missing: {}", exe.display());
    let ran = Command::new(&exe).output().expect("failed to run exe");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&ran.stdout).replace("\r\n", "\n"), "42\n");
}

#[test]
fn build_profiles_produce_running_executables() {
    for profile in ["debug", "release", "release-lto", "size"] {
        let dir = std::env::temp_dir().join(format!(
            "kyro-cli-build-prof-{profile}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("adder.kyro");
        std::fs::write(&file, "fn main() {\n    print(6 * 7)\n}\n").unwrap();

        let flag = format!("--profile={profile}");
        let built = kyro(&["build", &flag, file.to_str().unwrap()]);
        assert!(built.status.success(), "{profile}: stderr: {}", stderr(&built));

        let exe = dir.join("adder.exe");
        assert!(exe.exists(), "{profile}: executable missing");
        let ran = Command::new(&exe).output().expect("failed to run exe");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            String::from_utf8_lossy(&ran.stdout).replace("\r\n", "\n"),
            "42\n",
            "{profile} output"
        );
    }
}

#[test]
fn build_rejects_unknown_profile() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-build-badprof-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("adder.kyro");
    std::fs::write(&file, "fn main() {\n    print(1)\n}\n").unwrap();

    let built = kyro(&["build", "--profile=turbo", file.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!built.status.success());
    assert!(stderr(&built).contains("unknown profile"));
}

#[test]
fn build_reports_semantic_errors_without_compiling() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-build-err-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bad.kyro");
    std::fs::write(&file, "fn main() {\n    print(1 + 2.0)\n}\n").unwrap();

    let built = kyro(&["build", file.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(built.status.code(), Some(1));
    assert!(stderr(&built).contains("error[E0400]"), "stderr: {}", stderr(&built));
}

#[test]
fn new_creates_a_runnable_project() {
    let dir = std::env::temp_dir().join(format!("kyro-cli-new-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_arg = dir.to_str().unwrap();

    let created = kyro(&["new", dir_arg]);
    assert!(created.status.success(), "stderr: {}", stderr(&created));
    let main_file = dir.join("main.kyro");
    assert!(main_file.exists());

    let ran = kyro(&["run", main_file.to_str().unwrap()]);
    assert!(ran.status.success(), "stderr: {}", stderr(&ran));
    assert_eq!(stdout(&ran), "Hello from Kyro!\n");

    let again = kyro(&["new", dir_arg]);
    assert_eq!(again.status.code(), Some(1));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_desktop_creates_a_checkable_project() {
    // Phase 8: `kyro new --desktop` scaffolds a kd_* app. The checker
    // must accept it (extern decls + the draw loop), no build needed.
    let dir = std::env::temp_dir().join(format!("kyro-cli-new-desktop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_arg = dir.to_str().unwrap();

    let created = kyro(&["new", "--desktop", dir_arg]);
    assert!(created.status.success(), "stderr: {}", stderr(&created));
    let main_file = dir.join("main.kyro");
    assert!(main_file.exists());

    let checked = kyro(&["check", main_file.to_str().unwrap()]);
    assert!(checked.status.success(), "stderr: {}", stderr(&checked));

    let again = kyro(&["new", dir_arg]);
    assert_eq!(again.status.code(), Some(1));

    let _ = std::fs::remove_dir_all(&dir);
}

static MULTI_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn multi_fixture(files: &[(&str, &str)]) -> PathBuf {
    let id = MULTI_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("kyro-cli-multi-{}-{}", std::process::id(), id));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, source) in files {
        std::fs::write(dir.join(name), source).unwrap();
    }
    dir
}

#[test]
fn runs_multi_file_program() {
    let dir = multi_fixture(&[
        ("main.kyro", "import helper\nfn main() { print(twice(21)) }\n"),
        ("helper.kyro", "fn twice(x: Int) -> Int {\n    return x * 2\n}\n"),
    ]);
    let ran = kyro(&["run", dir.join("main.kyro").to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ran.status.success(), "stderr: {}", stderr(&ran));
    assert_eq!(stdout(&ran), "42\n");
}

#[test]
fn checks_multi_file_program_and_points_at_the_imported_file() {
    let dir = multi_fixture(&[
        ("main.kyro", "import helper\nfn main() { print(twice(21)) }\n"),
        // Type error inside the imported file: Int + Float.
        ("helper.kyro", "fn twice(x: Int) -> Int {\n    return x + 1.5\n}\n"),
    ]);
    let ran = kyro(&["check", dir.join("main.kyro").to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(ran.status.code(), Some(1));
    assert!(
        stderr(&ran).contains("helper.kyro"),
        "diagnostic should point at the imported file: {}",
        stderr(&ran)
    );
}

#[test]
fn builds_multi_file_program() {
    let dir = multi_fixture(&[
        ("main.kyro", "import helper\nfn main() { print(twice(21)) }\n"),
        ("helper.kyro", "fn twice(x: Int) -> Int {\n    return x * 2\n}\n"),
    ]);
    let main_file = dir.join("main.kyro");
    let built = kyro(&["build", main_file.to_str().unwrap()]);
    assert!(built.status.success(), "stderr: {}", stderr(&built));

    let exe = dir.join("main.exe");
    assert!(exe.exists(), "executable missing");
    let ran = Command::new(&exe).output().expect("failed to run exe");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&ran.stdout).replace("\r\n", "\n"), "42\n");
}

#[test]
fn missing_module_reports_e0250() {
    let dir = multi_fixture(&[("main.kyro", "import nope\nfn main() {}\n")]);
    let ran = kyro(&["run", dir.join("main.kyro").to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(ran.status.code(), Some(1));
    assert!(stderr(&ran).contains("E0250"), "stderr: {}", stderr(&ran));
}
