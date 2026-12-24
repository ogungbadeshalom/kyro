//! Native code generation: Kyro IR -> textual LLVM IR -> machine code.
//!
//! Strategy (ADR-0001 amendment): instead of linking the llvm-sys C++ static
//! libraries (which the official LLVM Windows installer does not ship), the
//! backend emits LLVM IR as text and drives the installed `clang.exe` to
//! assemble and link a native executable. Same LLVM optimization and code
//! generation pipeline, no fragile build-time linking.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use kyro_ast::{BinaryOp, UnaryOp};
use kyro_diagnostics::Diagnostic;
use kyro_ir::{
    BlockId, Constant, Function, Instruction, Module, SlotId, Terminator, ValueId,
};

/// Optimization profile for native builds (optimization-strategy.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opt {
    /// Fast compile, no optimization: `clang -O0`.
    Debug,
    /// Optimized: `clang -O2`.
    Release,
    /// Optimized plus link-time optimization: `clang -O2 -flto`.
    ReleaseLto,
    /// Small binaries: `clang -Oz`.
    Size,
}

impl Opt {
    /// Parse a `--profile` name. `None` for unknown names.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "debug" => Some(Opt::Debug),
            "release" => Some(Opt::Release),
            "release-lto" => Some(Opt::ReleaseLto),
            "size" => Some(Opt::Size),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Opt::Debug => "debug",
            Opt::Release => "release",
            Opt::ReleaseLto => "release-lto",
            Opt::Size => "size",
        }
    }

    fn flags(self) -> &'static [&'static str] {
        match self {
            Opt::Debug => &["-O0"],
            Opt::Release => &["-O2"],
            Opt::ReleaseLto => &["-O2", "-flto"],
            Opt::Size => &["-Oz"],
        }
    }
}

/// Compile a module to a native executable at `output`.
pub fn compile(module: &Module, output: &Path) -> Result<(), Diagnostic> {
    compile_with_opt(module, output, Opt::Debug)
}

/// Compile with an explicit optimization level.
pub fn compile_with_opt(module: &Module, output: &Path, opt: Opt) -> Result<(), Diagnostic> {
    let ir = emit_module(module);
    let temp = temp_dir();
    // Unique names so parallel builds do not clobber each other. A global
    // counter removes the (observed) collision risk of nanosecond timestamps
    // grabbed in the same tick by racing test threads.
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as u64
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
        ^ (std::process::id() as u64) << 16;
    let ll_path = temp.join(format!("kyro_program_{unique}.ll"));
    let obj_path = temp.join(format!("kyro_program_{unique}.o"));
    std::fs::write(&ll_path, ir).map_err(|error| {
        Diagnostic::error(
            "E0800",
            format!("cannot write LLVM IR file: {error}"),
            crate_span(module),
        )
    })?;

    let clang = find_clang().ok_or_else(|| {
        Diagnostic::error(
            "E0801",
            "clang not found; install LLVM from https://releases.llvm.org to use `kyro build`",
            crate_span(module),
        )
    })?;

    // Compile .ll -> object, then link the object + Kyro runtime -> exe.
    let clang_output = Command::new(&clang)
        .arg(&ll_path)
        .args(opt.flags())
        .arg("-c")
        .arg("-o")
        .arg(&obj_path)
        .output()
        .map_err(|error| {
            Diagnostic::error(
                "E0800",
                format!("cannot run clang: {error}"),
                crate_span(module),
            )
        })?;
    if !clang_output.status.success() {
        return Err(Diagnostic::error(
            "E0800",
            format!(
                "clang failed to compile the generated LLVM IR: {}",
                String::from_utf8_lossy(&clang_output.stderr)
            ),
            crate_span(module),
        ));
    }

    let mut link = Command::new(&clang);
    link.arg(&obj_path).arg("-o").arg(output);
    // Extern (host C ABI) symbols resolve from the kyro-desktop static
    // library; pass it as a link input when the program uses any.
    if !module.externs.is_empty() {
        let lib = host_library_path(opt).ok_or_else(|| {
            Diagnostic::error(
                "E0802",
                "host library kyro_desktop.lib not found — build kyro-desktop or set KYRO_DESKTOP_LIB",
                crate_span(module),
            )
        })?;
        link.arg(&lib);
        // The Rust-std objects inside the static library reference the
        // Windows API sets they were built with; link those too or the
        // linker sees unresolved __imp_* symbols (sockets, Nt*,
        // WakeByAddress*, user profile).
        link.arg("-lws2_32").arg("-lntdll").arg("-lsynchronization").arg("-luserenv");
    }
    // LTO objects (LLVM bitcode) need the flag and an LTO-aware linker at
    // link time; the default MSVC linker cannot consume bitcode objects.
    // lld-link links the dynamic CRT by default, so no /MD is needed there.
    // On Linux the system lld handles ELF bitcode; on macOS the default
    // ld64 already links bitcode — passing -fuse-ld at all breaks it
    // (there is no `lld` binary on macOS runners).
    if opt == Opt::ReleaseLto {
        link.arg("-flto");
        if cfg!(target_os = "windows") {
            link.arg("-fuse-ld=lld-link");
        } else if cfg!(target_os = "linux") {
            link.arg("-fuse-ld=lld");
        }
    }
    #[cfg(target_os = "windows")]
    if opt != Opt::ReleaseLto {
        // Link against the dynamic CRT so printf resolves.
        link.arg("-Wl,/MD");
    }
    #[cfg(not(target_os = "windows"))]
    {
        // Ubuntu's clang links PIE executables by default; the generated
        // IR is not position-independent (absolute globals), so the link
        // fails with R_X86_64_32S relocations. Build non-PIE like Windows.
        link.arg("-no-pie");
        // libm is separate on Linux; the math intrinsics (pow, sqrt, ...)
        // lower to calls the linker must find (Windows links it implicitly).
        link.arg("-lm");
    }
    let link_output = link.output().map_err(|error| {
        Diagnostic::error(
            "E0800",
            format!("cannot run clang (link): {error}"),
            crate_span(module),
        )
    })?;
    if !link_output.status.success() {
        return Err(Diagnostic::error(
            "E0800",
            format!(
                "clang failed to link the executable: {}",
                String::from_utf8_lossy(&link_output.stderr),
            ),
            crate_span(module),
        ));
    }
    Ok(())
}
fn crate_span(module: &Module) -> kyro_diagnostics::Span {
    module
        .functions
        .first()
        .map(|f| f.name_span)
        .unwrap_or(kyro_diagnostics::Span::point(0))
}

/// Where the kyro-desktop host static library lives: `KYRO_DESKTOP_LIB` if
/// set, else the sibling checkout's build output matching the optimization
/// profile.
fn host_library_path(opt: Opt) -> Option<PathBuf> {
    if let Ok(path) = std::env::var("KYRO_DESKTOP_LIB") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let profile = match opt {
        Opt::Debug => "debug",
        Opt::Release | Opt::Size | Opt::ReleaseLto => "release",
    };
    let current = std::env::current_dir().ok()?;
    // Walk up from the current directory (cwd may be the repo root, a
    // crate dir, or deeper); kyro-desktop is a sibling of the kyro repo.
    let mut candidates = Vec::new();
    let mut dir = Some(current.as_path());
    while let Some(ancestor) = dir {
        candidates.push(
            ancestor
                .join("kyro-desktop/target")
                .join(profile)
                .join("kyro_desktop.lib"),
        );
        candidates.push(
            ancestor
                .parent()
                .map(|parent| {
                    parent
                        .join("kyro-desktop/target")
                        .join(profile)
                        .join("kyro_desktop.lib")
                })
                .unwrap_or_default(),
        );
        dir = ancestor.parent();
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("kyro-build");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn find_clang() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe"),
        PathBuf::from("clang"),
    ];
    candidates
        .into_iter()
        .find(|path| path.is_file() || which_works(path))
}

fn which_works(path: &Path) -> bool {
    // For bare "clang", trust PATH lookup at command time.
    path == Path::new("clang")
}

/// The Kyro runtime: `kyro_print` helpers write one line to stdout, and the
/// generated `main` calls `kyro_main` and exits 0.
const RUNTIME_LL: &str = r#"
declare i32 @printf(ptr, ...)

@fmt_int = private unnamed_addr constant [6 x i8] c"%lld\0A\00"
@fmt_float = private unnamed_addr constant [7 x i8] c"%.17g\0A\00"
@fmt_bool_true = private unnamed_addr constant [6 x i8] c"true\0A\00"
@fmt_bool_false = private unnamed_addr constant [7 x i8] c"false\0A\00"
@fmt_unit = private unnamed_addr constant [4 x i8] c"()\0A\00"
@fmt_str = private unnamed_addr constant [4 x i8] c"%s\0A\00"
@fmt_char = private unnamed_addr constant [4 x i8] c"%c\0A\00"

define i32 @main() {
  call void @kyro_main()
  ret i32 0
}

define void @kyro_print_int(i64 %v) {
  %p = call i32 (ptr, ...) @printf(ptr @fmt_int, i64 %v)
  ret void
}

define void @kyro_print_float(double %v) {
  %p = call i32 (ptr, ...) @printf(ptr @fmt_float, double %v)
  ret void
}

define void @kyro_print_bool(i1 %v) {
  br i1 %v, label %t, label %f
t:
  %pt = call i32 (ptr, ...) @printf(ptr @fmt_bool_true)
  ret void
f:
  %pf = call i32 (ptr, ...) @printf(ptr @fmt_bool_false)
  ret void
}

define void @kyro_print_unit() {
  %p = call i32 (ptr, ...) @printf(ptr @fmt_unit)
  ret void
}

declare i64 @strlen(ptr)

declare void @qsort(ptr, i64, i64, ptr)
declare i32 @strcmp(ptr, ptr)

declare double @llvm.sqrt.f64(double)
declare double @llvm.floor.f64(double)
declare double @llvm.ceil.f64(double)
declare double @llvm.pow.f64(double, double)
declare double @llvm.round.f64(double)
declare double @llvm.fabs.f64(double)

define i64 @kyro_len(ptr %s) {
  %n = call i64 @strlen(ptr %s)
  ret i64 %n
}

declare ptr @malloc(i64)
declare void @free(ptr)
declare i32 @memcmp(ptr, ptr, i64)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)

; Concatenate two NUL-terminated strings into a fresh malloc'd buffer.
define ptr @kyro_str_concat(ptr %a, ptr %b) {
  %la = call i64 @strlen(ptr %a)
  %lb = call i64 @strlen(ptr %b)
  %total = add i64 %la, %lb
  %buf_len = add i64 %total, 1
  %buf = call ptr @malloc(i64 %buf_len)
  %first = getelementptr inbounds i8, ptr %buf, i64 0
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %a, i64 %la, i1 false)
  %second = getelementptr inbounds i8, ptr %buf, i64 %la
  call void @llvm.memcpy.p0.p0.i64(ptr %second, ptr %b, i64 %lb, i1 false)
  %end = getelementptr inbounds i8, ptr %buf, i64 %total
  store i8 0, ptr %end
  ret ptr %buf
}

; Box one code point (0..255 from a Kyro Char) as a NUL-terminated,
; UTF-8-encoded heap string. Kyro Chars are single-byte values today.
define ptr @kyro_char_str(i32 %code) {
  %buf = call ptr @malloc(i64 2)
  %byte = trunc i32 %code to i8
  store i8 %byte, ptr %buf
  %end = getelementptr inbounds i8, ptr %buf, i64 1
  store i8 0, ptr %end
  ret ptr %buf
}

; Copy a borrowed host-returned string (e.g. a dialog path) into a
; fresh Kyro-owned buffer. Kyro never frees host memory directly.
define ptr @kyro_str_copy(ptr %src) {
  %len = call i64 @strlen(ptr %src)
  %buf_len = add i64 %len, 1
  %buf = call ptr @malloc(i64 %buf_len)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %src, i64 %buf_len, i1 false)
  ret ptr %buf
}

; ---- String builtins ----
; ASCII byte-wise, matching the interpreter's to_ascii_* and str
; primitives, and the single-byte Char model. All produce fresh
; malloc'd buffers or plain booleans; inputs are never touched.

define ptr @kyro_str_upper(ptr %s) {
entry:
  %len = call i64 @strlen(ptr %s)
  %buf_len = add i64 %len, 1
  %buf = call ptr @malloc(i64 %buf_len)
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %end, label %body
body:
  %src = getelementptr inbounds i8, ptr %s, i64 %i
  %orig = load i8, ptr %src
  %ge = icmp uge i8 %orig, 97
  %le = icmp ule i8 %orig, 122
  %is_lower = and i1 %ge, %le
  %fix = sub i8 %orig, 32
  %out_b = select i1 %is_lower, i8 %fix, i8 %orig
  %dst = getelementptr inbounds i8, ptr %buf, i64 %i
  store i8 %out_b, ptr %dst
  %next = add i64 %i, 1
  br label %loop
end:
  %term = getelementptr inbounds i8, ptr %buf, i64 %len
  store i8 0, ptr %term
  ret ptr %buf
}

define ptr @kyro_str_lower(ptr %s) {
entry:
  %len = call i64 @strlen(ptr %s)
  %buf_len = add i64 %len, 1
  %buf = call ptr @malloc(i64 %buf_len)
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %done = icmp sge i64 %i, %len
  br i1 %done, label %end, label %body
body:
  %src = getelementptr inbounds i8, ptr %s, i64 %i
  %orig = load i8, ptr %src
  %ge = icmp uge i8 %orig, 65
  %le = icmp ule i8 %orig, 90
  %is_upper = and i1 %ge, %le
  %fix = add i8 %orig, 32
  %out_b = select i1 %is_upper, i8 %fix, i8 %orig
  %dst = getelementptr inbounds i8, ptr %buf, i64 %i
  store i8 %out_b, ptr %dst
  %next = add i64 %i, 1
  br label %loop
end:
  %term = getelementptr inbounds i8, ptr %buf, i64 %len
  store i8 0, ptr %term
  ret ptr %buf
}

; trim: skip leading whitespace, cut trailing whitespace, copy the
; middle into a fresh buffer. Empty result gets a one-byte "" buffer.
define ptr @kyro_str_trim(ptr %s) {
entry:
  %len = call i64 @strlen(ptr %s)
  br label %lead
lead:
  %start = phi i64 [0, %entry], [%snext, %leads]
  %lead_done = icmp sge i64 %start, %len
  br i1 %lead_done, label %mid, label %leads_check
leads_check:
  %s2 = getelementptr inbounds i8, ptr %s, i64 %start
  %sc = load i8, ptr %s2
  %s_ws = call i1 @kyro_is_space(i8 %sc)
  br i1 %s_ws, label %leads, label %mid
leads:
  %snext = add i64 %start, 1
  br label %lead
mid:
  %end = add i64 %len, -1
  br label %trail
trail:
  %stop = phi i64 [%end, %mid], [%tnext, %trails]
  %trail_done = icmp slt i64 %stop, %start
  br i1 %trail_done, label %copy, label %trails_check
trails_check:
  %t2 = getelementptr inbounds i8, ptr %s, i64 %stop
  %tc = load i8, ptr %t2
  %t_ws = call i1 @kyro_is_space(i8 %tc)
  br i1 %t_ws, label %trails, label %copy
trails:
  %tnext = add i64 %stop, -1
  br label %trail
copy:
  ; out_len = stop - start + 1 (stop is the last non-space byte); when
  ; the whole string was whitespace, stop = start - 1 and this is 0.
  %raw_len = add i64 %stop, 1
  %raw_len2 = sub i64 %raw_len, %start
  %neg = icmp slt i64 %raw_len2, 0
  %out_len = select i1 %neg, i64 0, i64 %raw_len2
  %buf_len = add i64 %out_len, 1
  %buf = call ptr @malloc(i64 %buf_len)
  %from = getelementptr inbounds i8, ptr %s, i64 %start
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %from, i64 %out_len, i1 false)
  %term = getelementptr inbounds i8, ptr %buf, i64 %out_len
  store i8 0, ptr %term
  ret ptr %buf
}

; trim_start: strip leading whitespace only (the lead scan of trim).
define ptr @kyro_str_trim_start(ptr %s) {
entry:
  %len = call i64 @strlen(ptr %s)
  br label %lead
lead:
  %start = phi i64 [0, %entry], [%snext, %leads]
  %lead_done = icmp sge i64 %start, %len
  br i1 %lead_done, label %copy, label %leads_check
leads_check:
  %s2 = getelementptr inbounds i8, ptr %s, i64 %start
  %sc = load i8, ptr %s2
  %s_ws = call i1 @kyro_is_space(i8 %sc)
  br i1 %s_ws, label %leads, label %copy
leads:
  %snext = add i64 %start, 1
  br label %lead
copy:
  %out_len = sub i64 %len, %start
  %buf_len = add i64 %out_len, 1
  %buf = call ptr @malloc(i64 %buf_len)
  %from = getelementptr inbounds i8, ptr %s, i64 %start
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %from, i64 %out_len, i1 false)
  %term = getelementptr inbounds i8, ptr %buf, i64 %out_len
  store i8 0, ptr %term
  ret ptr %buf
}

; trim_end: strip trailing whitespace only (the trail scan of trim).
define ptr @kyro_str_trim_end(ptr %s) {
entry:
  %len = call i64 @strlen(ptr %s)
  %last = add i64 %len, -1
  br label %trail
trail:
  %stop = phi i64 [%last, %entry], [%tnext, %trails]
  %trail_done = icmp slt i64 %stop, 0
  br i1 %trail_done, label %empty, label %trails_check
trails_check:
  %t2 = getelementptr inbounds i8, ptr %s, i64 %stop
  %tc = load i8, ptr %t2
  %t_ws = call i1 @kyro_is_space(i8 %tc)
  br i1 %t_ws, label %trails, label %copy
trails:
  %tnext = add i64 %stop, -1
  br label %trail
empty:
  %ebuf = call ptr @malloc(i64 1)
  store i8 0, ptr %ebuf
  ret ptr %ebuf
copy:
  ; stop is the last non-space byte; the length is stop + 1.
  %out_len = add i64 %stop, 1
  %buf_len = add i64 %out_len, 1
  %buf = call ptr @malloc(i64 %buf_len)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %s, i64 %out_len, i1 false)
  %term = getelementptr inbounds i8, ptr %buf, i64 %out_len
  store i8 0, ptr %term
  ret ptr %buf
}

; char_at / code_at: bounds-checked single-byte reads. Out-of-range
; index panics with E0232 (the same contract as array `slice`).
@msg_char_at_bounds = private unnamed_addr constant [38 x i8] c"E0232: character index out of bounds\0A\00"
define i8 @kyro_str_char_at(ptr %s, i64 %index) {
entry:
  %len = call i64 @strlen(ptr %s)
  %neg = icmp slt i64 %index, 0
  %over = icmp sge i64 %index, %len
  %bad = or i1 %neg, %over
  br i1 %bad, label %oops, label %read
oops:
  call void @kyro_panic_msg(ptr @msg_char_at_bounds)
  unreachable
read:
  %slot = getelementptr inbounds i8, ptr %s, i64 %index
  %byte = load i8, ptr %slot
  ret i8 %byte
}

define i64 @kyro_str_code_at(ptr %s, i64 %index) {
entry:
  %len = call i64 @strlen(ptr %s)
  %neg = icmp slt i64 %index, 0
  %over = icmp sge i64 %index, %len
  %bad = or i1 %neg, %over
  br i1 %bad, label %oops, label %read
oops:
  call void @kyro_panic_msg(ptr @msg_char_at_bounds)
  unreachable
read:
  %slot = getelementptr inbounds i8, ptr %s, i64 %index
  %byte = load i8, ptr %slot
  %wide = zext i8 %byte to i64
  ret i64 %wide
}

; to_int: parse the whole string as a decimal i64 with an optional
; leading '-'. Anything malformed — empty, non-digit, trailing garbage,
; overflow — yields 0 (matching the evaluators' unwrap_or(0) contract).
; Hand-rolled: scan and fold, no libc parse-and-check.
; to_int: strict trim+parse (whole trimmed string must be an integer).
; strtol does the sign/whitespace/digit work; the end pointer must land
; on NUL or whitespace ('12abc' voids, matching the AST's trim+parse).
; NOTE: on win64 MSVC, long is 32 bits — declare strtol's return as i32
; and sign-extend to i64 (values beyond i32 wrap like the AST's parse
; never sees them in practice).
declare i32 @strtol(ptr, ptr, i32)
declare double @strtod(ptr, ptr)

define i64 @kyro_str_to_int(ptr %s) {
  %endp = alloca ptr
  store ptr null, ptr %endp
  %raw32 = call i32 @strtol(ptr %s, ptr %endp, i32 10)
  %raw = sext i32 %raw32 to i64
  %stop = load ptr, ptr %endp
  %chp = getelementptr inbounds i8, ptr %stop, i64 0
  %ch = load i8, ptr %chp
  %at_nul = icmp eq i8 %ch, 0
  %ws = call i1 @kyro_is_space(i8 %ch)
  %clean = or i1 %at_nul, %ws
  %result = select i1 %clean, i64 %raw, i64 0
  ret i64 %result
}

; to_float: same contract via strtod — parse a leading double, then
; require the end pointer to sit on NUL or whitespace ('2.5x' voids).
define double @kyro_str_to_float(ptr %s) {
  %endp = alloca ptr
  store ptr null, ptr %endp
  %raw = call double @strtod(ptr %s, ptr %endp)
  %stop = load ptr, ptr %endp
  %chp = getelementptr inbounds i8, ptr %stop, i64 0
  %ch = load i8, ptr %chp
  %at_nul = icmp eq i8 %ch, 0
  %ws = call i1 @kyro_is_space(i8 %ch)
  %clean = or i1 %at_nul, %ws
  %result = select i1 %clean, double %raw, double 0.0
  ret double %result
}

; to_float: same contract via strtod's end pointer — the parse must
; consume the whole trimmed string ('2.5x' voids, matching the AST's
; trim + strict parse).

; Single ASCII digit test shared by the parsers above.
define i1 @kyro_is_digit(i8 %c) {
  %le = icmp ule i8 %c, 57
  %ge = icmp uge i8 %c, 48
  %d = and i1 %le, %ge
  ret i1 %d
}

; Release a heap string's buffer. Literals were copied at binding time
; (kyro_str_copy), so every pointer that reaches here owns malloc'd
; memory. Static data never reaches a Drop.

define void @kyro_drop(ptr %s) {
  call void @free(ptr %s)
  ret void
}

; A unique array-table handle: a shallow copy of the {len, elems[len]}
; record. Element buffers are NOT copied — every builtin (push, sort,
; concat, ...) memcpys element words into fresh tables, so element
; buffers are shared bump-arena data and must never be freed.

define ptr @kyro_arr_copy(ptr %arr) {
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %size = mul i64 %len, 8
  %total = add i64 %size, 8
  %next = call ptr @malloc(i64 %total)
  call void @llvm.memcpy.p0.p0.i64(ptr %next, ptr %arr, i64 %total, i1 false)
  ret ptr %next
}

; substring: a fresh string holding s[start, start+count). Negative
; start/count or start+count past the end panics with E0232 (matching
; the array `slice` bounds contract).
@msg_substring_bounds = private unnamed_addr constant [38 x i8] c"E0232: substring range out of bounds\0A\00"

define ptr @kyro_str_substring(ptr %s, i64 %start, i64 %count) {
entry:
  %slen = call i64 @strlen(ptr %s)
  %neg_start = icmp slt i64 %start, 0
  %neg_count = icmp slt i64 %count, 0
  %past = add i64 %start, %count
  %beyond = icmp ugt i64 %past, %slen
  %bad_a = or i1 %neg_start, %neg_count
  %bad = or i1 %bad_a, %beyond
  br i1 %bad, label %out_of_bounds, label %alloc
out_of_bounds:
  call void @kyro_panic_msg(ptr @msg_substring_bounds)
  unreachable
alloc:
  %buf_len = add i64 %count, 1
  %buf = call ptr @malloc(i64 %buf_len)
  %from = getelementptr inbounds i8, ptr %s, i64 %start
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %from, i64 %count, i1 false)
  %term = getelementptr inbounds i8, ptr %buf, i64 %count
  store i8 0, ptr %term
  ret ptr %buf
}

; repeat: n copies of s concatenated into a fresh buffer. Negative n
; never reaches here (the evaluators reject it as E0402 before codegen
; paths can produce it); n <= 0 yields "".
define ptr @kyro_str_repeat(ptr %s, i64 %n) {
entry:
  %slen = call i64 @strlen(ptr %s)
  %nonneg = icmp sgt i64 %n, 0
  %count = select i1 %nonneg, i64 %n, i64 0
  %raw = mul i64 %slen, %count
  %buf_len = add i64 %raw, 1
  %buf = call ptr @malloc(i64 %buf_len)
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %cur = phi ptr [%buf, %entry], [%curnext, %body]
  %done = icmp uge i64 %i, %count
  br i1 %done, label %out, label %body
body:
  call void @llvm.memcpy.p0.p0.i64(ptr %cur, ptr %s, i64 %slen, i1 false)
  %curnext = getelementptr inbounds i8, ptr %cur, i64 %slen
  %next = add i64 %i, 1
  br label %loop
out:
  %term = getelementptr inbounds i8, ptr %buf, i64 %raw
  store i8 0, ptr %term
  ret ptr %buf
}

; pad_left/pad_right: justify s to `width` bytes with a cyclic fill on
; the given side (ASCII byte-wise). The evaluators reject an empty fill
; (E0402); width <= len copies s unchanged.
define ptr @kyro_str_pad(ptr %s, i64 %width, ptr %fill, i1 %right) {
entry:
  %slen = call i64 @strlen(ptr %s)
  %flen = call i64 @strlen(ptr %fill)
  %pad_total = sub i64 %width, %slen
  %need = icmp sgt i64 %pad_total, 0
  %pad = select i1 %need, i64 %pad_total, i64 0
  %buf_len = add i64 %slen, %pad
  %buf_len1 = add i64 %buf_len, 1
  %buf = call ptr @malloc(i64 %buf_len1)
  br i1 %right, label %copy_body, label %pad_loop
copy_body:
  ; Right pad: body first at offset 0, then the cyclic pad after it.
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %s, i64 %slen, i1 false)
  %body_end = getelementptr inbounds i8, ptr %buf, i64 %slen
  br label %pad_loop
pad_loop:
  ; %dst: the byte position the next pad byte goes to (offset 0 for a
  ; left pad, after the body for a right pad).
  %i = phi i64 [0, %entry], [0, %copy_body], [%inext, %pbody]
  %dst = phi ptr [%buf, %entry], [%body_end, %copy_body], [%dstnext, %pbody]
  %pdone = icmp sge i64 %i, %pad
  br i1 %pdone, label %pad_done, label %pbody
pbody:
  %rem = srem i64 %i, %flen
  %fsrc = getelementptr inbounds i8, ptr %fill, i64 %rem
  %fb = load i8, ptr %fsrc
  store i8 %fb, ptr %dst
  %dstnext = getelementptr inbounds i8, ptr %dst, i64 1
  %inext = add i64 %i, 1
  br label %pad_loop
pad_done:
  ; %dst now points at the position after the pad: for a right pad that
  ; is the terminator; for a left pad the body goes there.
  br i1 %right, label %out, label %copy_body_left
copy_body_left:
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %s, i64 %slen, i1 false)
  %left_end = getelementptr inbounds i8, ptr %dst, i64 %slen
  br label %out
out:
  %endp = phi ptr [%dst, %pad_done], [%left_end, %copy_body_left]
  store i8 0, ptr %endp
  ret ptr %buf
}

; starts_with: compare the first plen bytes.
define i1 @kyro_str_starts_with(ptr %s, ptr %prefix) {
  %plen = call i64 @strlen(ptr %prefix)
  %slen = call i64 @strlen(ptr %s)
  %fits = icmp sle i64 %plen, %slen
  br i1 %fits, label %cmp, label %no
cmp:
  %r = call i32 @memcmp(ptr %s, ptr %prefix, i64 %plen)
  %eq = icmp eq i32 %r, 0
  ret i1 %eq
no:
  ret i1 false
}

; ends_with: compare the last plen bytes.
define i1 @kyro_str_ends_with(ptr %s, ptr %suffix) {
  %plen = call i64 @strlen(ptr %suffix)
  %slen = call i64 @strlen(ptr %s)
  %fits = icmp sle i64 %plen, %slen
  br i1 %fits, label %cmp, label %no
cmp:
  %at = sub i64 %slen, %plen
  %pos = getelementptr inbounds i8, ptr %s, i64 %at
  %r = call i32 @memcmp(ptr %pos, ptr %suffix, i64 %plen)
  %eq = icmp eq i32 %r, 0
  ret i1 %eq
no:
  ret i1 false
}

; contains: scan every start offset, memcmp the needle there.
define i1 @kyro_str_contains(ptr %s, ptr %needle) {
  %nlen = call i64 @strlen(ptr %needle)
  %slen = call i64 @strlen(ptr %s)
  %empty = icmp eq i64 %nlen, 0
  br i1 %empty, label %yes, label %scan
scan:
  %limit = sub i64 %slen, %nlen
  br label %loop
loop:
  %i = phi i64 [0, %scan], [%next, %more]
  %exhausted = icmp sgt i64 %i, %limit
  br i1 %exhausted, label %no, label %try
try:
  %pos = getelementptr inbounds i8, ptr %s, i64 %i
  %r = call i32 @memcmp(ptr %pos, ptr %needle, i64 %nlen)
  %hit = icmp eq i32 %r, 0
  br i1 %hit, label %yes, label %more
more:
  %next = add i64 %i, 1
  br label %loop
yes:
  ret i1 true
no:
  ret i1 false
}

define i1 @kyro_is_space(i8 %c) {
  %sp = icmp eq i8 %c, 32
  %tab = icmp eq i8 %c, 9
  %nl = icmp eq i8 %c, 10
  %cr = icmp eq i8 %c, 13
  %ff = icmp eq i8 %c, 12
  %vt = icmp eq i8 %c, 11
  %a = or i1 %sp, %tab
  %b = or i1 %nl, %cr
  %c2 = or i1 %ff, %vt
  %d = or i1 %a, %b
  %e = or i1 %d, %c2
  ret i1 %e
}
; Layout: ptr -> { i64 len; i64 elems[len] } (length first, elements
; after). Elements are stored widened to i64; the IR's element type
; decides the read-back width. Objects are never freed (Bump arena
; semantics, like every other Kyro heap value today).

; An empty-capacity array of `len` elements.
define ptr @kyro_arr_new(i64 %len) {
  %bytes = mul i64 %len, 8
  %size = add i64 %bytes, 8
  %buf = call ptr @malloc(i64 %size)
  %lenp = getelementptr inbounds i64, ptr %buf, i64 0
  store i64 %len, ptr %lenp
  ret ptr %buf
}

; Bounds-checked read; returns the element widened to i64.
define i64 @kyro_arr_get(ptr %arr, i64 %index) {
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %ok = icmp ult i64 %index, %len
  br i1 %ok, label %in, label %out
in:
  %slot = getelementptr inbounds i64, ptr %arr, i64 1
  %elem_slot = getelementptr inbounds i64, ptr %slot, i64 %index
  %value = load i64, ptr %elem_slot
  ret i64 %value
out:
  call void @kyro_panic_bounds(i64 %index, i64 %len)
  unreachable
}

; push: a new array one element longer, the input untouched.
define ptr @kyro_arr_push(ptr %arr, i64 %value) {
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %new_len = add i64 %len, 1
  %next = call ptr @kyro_arr_new(i64 %new_len)
  %src_elems = getelementptr inbounds i64, ptr %arr, i64 1
  %dst_elems = getelementptr inbounds i64, ptr %next, i64 1
  %copy_bytes = mul i64 %len, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %dst_elems, ptr %src_elems, i64 %copy_bytes, i1 false)
  %tail = getelementptr inbounds i64, ptr %dst_elems, i64 %len
  store i64 %value, ptr %tail
  ret ptr %next
}

; set: a new array with slot `index` replaced; the input untouched.
; The checker's runtime contract: out-of-bounds set is E0232.
define ptr @kyro_arr_set(ptr %arr, i64 %index, i64 %value) {
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %ok = icmp ult i64 %index, %len
  br i1 %ok, label %in, label %out
in:
  %next = call ptr @kyro_arr_new(i64 %len)
  %src_elems = getelementptr inbounds i64, ptr %arr, i64 1
  %dst_elems = getelementptr inbounds i64, ptr %next, i64 1
  %copy_bytes = mul i64 %len, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %dst_elems, ptr %src_elems, i64 %copy_bytes, i1 false)
  %slot = getelementptr inbounds i64, ptr %dst_elems, i64 %index
  store i64 %value, ptr %slot
  ret ptr %next
out:
  call void @kyro_panic_bounds(i64 %index, i64 %len)
  unreachable
}

; Out-of-bounds read: report E0232 and stop (matches the interpreter).
@fmt_bounds = private unnamed_addr constant [46 x i8] c"array index %lld out of bounds (length %lld)\0A\00"
define void @kyro_panic_bounds(i64 %index, i64 %len) {
  %p = call i32 (ptr, ...) @printf(ptr @fmt_bounds, i64 %index, i64 %len)
  call void @llvm.trap()
  ret void
}

; Report a fixed diagnostic message and stop (matches the interpreter's
; error output for the same code).
define void @kyro_panic_msg(ptr %msg) {
  %p = call i32 (ptr, ...) @printf(ptr %msg)
  ret void
}
declare void @llvm.trap()

; Three-way compare: strcmp semantics (-1/0/1).
define i32 @kyro_str_cmp(ptr %a, ptr %b) {
  %la = call i64 @strlen(ptr %a)
  %lb = call i64 @strlen(ptr %b)
  %lt = icmp ult i64 %la, %lb
  %min = select i1 %lt, i64 %la, i64 %lb
  %res = call i32 @memcmp(ptr %a, ptr %b, i64 %min)
  %eq = icmp eq i32 %res, 0
  ; When the common prefix matches, the shorter string is smaller.
  %a_smaller = and i1 %eq, %lt
  %bigger = icmp ugt i64 %la, %lb
  %b_smaller = and i1 %eq, %bigger
  %neg = select i1 %a_smaller, i32 -1, i32 %res
  %result = select i1 %b_smaller, i32 1, i32 %neg
  ret i32 %result
}

; First position of a wide value in an array, or -1. Elements are stored
; widened to i64 (Float as its bits, Str as its pointer); strings compare
; by content (%is_str picks kyro_str_cmp over i64 equality).
define i64 @kyro_arr_index_of(ptr %arr, i64 %value, i1 %is_str, ptr %str_value) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %next, %check ]
  %done = icmp uge i64 %i, %len
  br i1 %done, label %missing, label %load
load:
  %slot = getelementptr inbounds i64, ptr %arr, i64 1
  %elem_slot = getelementptr inbounds i64, ptr %slot, i64 %i
  %elem = load i64, ptr %elem_slot
  %eq_bits = icmp eq i64 %elem, %value
  br i1 %is_str, label %strcmp, label %check
strcmp:
  %strp = inttoptr i64 %elem to ptr
  %cmp = call i32 @kyro_str_cmp(ptr %strp, ptr %str_value)
  %str_eq = icmp eq i32 %cmp, 0
  br label %check
check:
  %found = phi i1 [ %eq_bits, %load ], [ %str_eq, %strcmp ]
  %next = add i64 %i, 1
  br i1 %found, label %hit, label %scan
hit:
  ret i64 %i
missing:
  ret i64 -1
}

; reverse: a new array with the elements in reverse order; the input
; untouched. Elements move as raw i64 slots (no widening concerns).
define ptr @kyro_arr_reverse(ptr %arr) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %next = call ptr @kyro_arr_new(i64 %len)
  br label %copy
copy:
  %i = phi i64 [ 0, %entry ], [ %next_i, %body ]
  %done = icmp uge i64 %i, %len
  br i1 %done, label %out, label %body
body:
  %src_slot = getelementptr inbounds i64, ptr %arr, i64 1
  %src = getelementptr inbounds i64, ptr %src_slot, i64 %i
  %elem = load i64, ptr %src
  %last = sub i64 %len, 1
  %rev = sub i64 %last, %i
  %dst_slot = getelementptr inbounds i64, ptr %next, i64 1
  %dst = getelementptr inbounds i64, ptr %dst_slot, i64 %rev
  store i64 %elem, ptr %dst
  %next_i = add i64 %i, 1
  br label %copy
out:
  ret ptr %next
}

; sum over Float elements: raw f64 accumulation (elements are stored as
; their i64 bits, read back with a bitcast). Empty array -> 0.0.
define double @kyro_arr_sum_float(ptr %arr) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %acc = phi double [0.0, %entry], [%anext, %body]
  %done = icmp uge i64 %i, %len
  br i1 %done, label %out, label %body
body:
  %slot = getelementptr inbounds i64, ptr %arr, i64 1
  %eslot = getelementptr inbounds i64, ptr %slot, i64 %i
  %bits = load i64, ptr %eslot
  %val = bitcast i64 %bits to double
  %anext = fadd double %acc, %val
  %next = add i64 %i, 1
  br label %loop
out:
  ret double %acc
}

; sum over Int elements: raw i64 accumulation (wraps like native +; the
; checker and evaluator carry the checked-overflow contract). Empty
; array -> 0.
define i64 @kyro_arr_sum_int(ptr %arr) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %body]
  %acc = phi i64 [0, %entry], [%anext, %body]
  %done = icmp uge i64 %i, %len
  br i1 %done, label %out, label %body
body:
  %slot = getelementptr inbounds i64, ptr %arr, i64 1
  %eslot = getelementptr inbounds i64, ptr %slot, i64 %i
  %bits = load i64, ptr %eslot
  %anext = add i64 %acc, %bits
  %next = add i64 %i, 1
  br label %loop
out:
  ret i64 %acc
}

; min/max over Int elements: phi-loop fold. The direction picks which
; side wins ties (`less` keeps the earlier element for min). Empty array
; panics with E0402 (no element to return), like the evaluator.
@msg_minmax_empty = private unnamed_addr constant [52 x i8] c"E0402: `min`/`max` of an empty array has no result\0A\00"
define i64 @kyro_arr_minmax_int(ptr %arr, i1 %is_max) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %bad, label %first
bad:
  call void @kyro_panic_msg(ptr @msg_minmax_empty)
  unreachable
first:
  %slot0 = getelementptr inbounds i64, ptr %arr, i64 1
  %seed = load i64, ptr %slot0
  br label %loop
loop:
  %i = phi i64 [1, %first], [%next, %body]
  %best = phi i64 [%seed, %first], [%bnext, %body]
  %done = icmp uge i64 %i, %len
  br i1 %done, label %out, label %body
body:
  %eslot = getelementptr inbounds i64, ptr %slot0, i64 %i
  %val = load i64, ptr %eslot
  ; For min keep the smaller: val < best. For max: val > best.
  %lt = icmp slt i64 %val, %best
  %gt = icmp sgt i64 %val, %best
  %take = select i1 %is_max, i1 %gt, i1 %lt
  %bnext = select i1 %take, i64 %val, i64 %best
  %next = add i64 %i, 1
  br label %loop
out:
  ret i64 %best
}

; min/max over Float elements: same fold, bits read back as doubles.
define double @kyro_arr_minmax_float(ptr %arr, i1 %is_max) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %bad, label %first
bad:
  call void @kyro_panic_msg(ptr @msg_minmax_empty)
  unreachable
first:
  %slot0 = getelementptr inbounds i64, ptr %arr, i64 1
  %bits0 = load i64, ptr %slot0
  %seed = bitcast i64 %bits0 to double
  br label %loop
loop:
  %i = phi i64 [1, %first], [%next, %body]
  %best = phi double [%seed, %first], [%bnext, %body]
  %done = icmp uge i64 %i, %len
  br i1 %done, label %out, label %body
body:
  %eslot = getelementptr inbounds i64, ptr %slot0, i64 %i
  %bits = load i64, ptr %eslot
  %val = bitcast i64 %bits to double
  %lt = fcmp olt double %val, %best
  %gt = fcmp ogt double %val, %best
  %take = select i1 %is_max, i1 %gt, i1 %lt
  %bnext = select i1 %take, double %val, double %best
  %next = add i64 %i, 1
  br label %loop
out:
  ret double %best
}

; slice: a new array of `count` elements starting at `start`. The input
; is untouched; elements move as raw i64 slots. Out-of-bounds start or
; length panics E0232, like indexing and `set`.
@msg_slice_bounds = private unnamed_addr constant [34 x i8] c"E0232: slice range out of bounds\0A\00"
define ptr @kyro_arr_slice(ptr %arr, i64 %start, i64 %count) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  ; Valid: start >= 0, count >= 0, start + count <= len.
  %sneg = icmp slt i64 %start, 0
  %cneg = icmp slt i64 %count, 0
  %end = add i64 %start, %count
  %over = icmp sgt i64 %end, %len
  %bad1 = or i1 %sneg, %cneg
  %bad = or i1 %bad1, %over
  br i1 %bad, label %oops, label %alloc
oops:
  call void @kyro_panic_msg(ptr @msg_slice_bounds)
  unreachable
alloc:
  %next = call ptr @kyro_arr_new(i64 %count)
  br label %copy
copy:
  %i = phi i64 [0, %alloc], [%next_i, %body]
  %done = icmp uge i64 %i, %count
  br i1 %done, label %out, label %body
body:
  %src_off = add i64 %start, %i
  %src_slot = getelementptr inbounds i64, ptr %arr, i64 1
  %src = getelementptr inbounds i64, ptr %src_slot, i64 %src_off
  %elem = load i64, ptr %src
  %dst_slot = getelementptr inbounds i64, ptr %next, i64 1
  %dst = getelementptr inbounds i64, ptr %dst_slot, i64 %i
  store i64 %elem, ptr %dst
  %next_i = add i64 %i, 1
  br label %copy
out:
  ret ptr %next
}

; insert: a new array with `value` at `index`, later elements shifted
; right. Index 0..=len is legal (len appends); anything else panics with
; E0232. The input is untouched. Raw i64 slot moves.
@msg_insert_bounds = private unnamed_addr constant [35 x i8] c"E0232: insert index out of bounds\0A\00"
define ptr @kyro_arr_insert(ptr %arr, i64 %index, i64 %value) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %neg = icmp slt i64 %index, 0
  %over = icmp sgt i64 %index, %len
  %bad = or i1 %neg, %over
  br i1 %bad, label %oops, label %alloc
oops:
  call void @kyro_panic_msg(ptr @msg_insert_bounds)
  unreachable
alloc:
  %new_len = add i64 %len, 1
  %next = call ptr @kyro_arr_new(i64 %new_len)
  br label %copy
copy:
  ; Read src slot i; store to dst slot i when i < index, i+1 when i >=
  ; index (skipping the value slot), and store the value at index.
  %i = phi i64 [0, %alloc], [%next_i, %advance]
  %dst_i = phi i64 [0, %alloc], [%next_dst_i, %advance]
  %done = icmp uge i64 %i, %len
  br i1 %done, label %place, label %body
body:
  %src_slot = getelementptr inbounds i64, ptr %arr, i64 1
  %src = getelementptr inbounds i64, ptr %src_slot, i64 %i
  %elem = load i64, ptr %src
  %at_hole = icmp eq i64 %i, %index
  br i1 %at_hole, label %skip, label %keep
keep:
  %dst_slot = getelementptr inbounds i64, ptr %next, i64 1
  %dst = getelementptr inbounds i64, ptr %dst_slot, i64 %dst_i
  store i64 %elem, ptr %dst
  %kept_dst_i = add i64 %dst_i, 1
  br label %advance
skip:
  ; dst_i == index here: lay the value into the hole, then the element
  ; that was at the hole shifts right behind it.
  %vslot = getelementptr inbounds i64, ptr %next, i64 1
  %vdst = getelementptr inbounds i64, ptr %vslot, i64 %dst_i
  store i64 %value, ptr %vdst
  %hshift = getelementptr inbounds i64, ptr %vslot, i64 %dst_i
  %hdst = getelementptr inbounds i64, ptr %hshift, i64 1
  store i64 %elem, ptr %hdst
  %skipped_dst_i = add i64 %dst_i, 2
  br label %advance
advance:
  %next_dst_i = phi i64 [%kept_dst_i, %keep], [%skipped_dst_i, %skip]
  %next_i = add i64 %i, 1
  br label %copy
place:
  %tail_slot = getelementptr inbounds i64, ptr %next, i64 1
  %tail = getelementptr inbounds i64, ptr %tail_slot, i64 %index
  store i64 %value, ptr %tail
  ret ptr %next
}

; remove: a new array without the element at `index`; the rest shifts
; left. Out-of-range index panics with E0232. Raw i64 slot moves.
@msg_remove_bounds = private unnamed_addr constant [35 x i8] c"E0232: remove index out of bounds\0A\00"
define ptr @kyro_arr_remove(ptr %arr, i64 %index) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %neg = icmp slt i64 %index, 0
  %over = icmp sge i64 %index, %len
  %bad = or i1 %neg, %over
  br i1 %bad, label %oops, label %alloc
oops:
  call void @kyro_panic_msg(ptr @msg_remove_bounds)
  unreachable
alloc:
  %new_len = sub i64 %len, 1
  %next = call ptr @kyro_arr_new(i64 %new_len)
  br label %copy
copy:
  ; dst slot k takes src slot k when k < index, else k+1.
  %k = phi i64 [0, %alloc], [%next_k, %body]
  %done = icmp uge i64 %k, %new_len
  br i1 %done, label %out, label %body
body:
  ; src_off = k for k < index, k+1 for k >= index (skip the hole).
  %shift = icmp sge i64 %k, %index
  %step = select i1 %shift, i64 1, i64 0
  %src_off = add i64 %k, %step
  %src_slot = getelementptr inbounds i64, ptr %arr, i64 1
  %src = getelementptr inbounds i64, ptr %src_slot, i64 %src_off
  %elem = load i64, ptr %src
  %dst_slot = getelementptr inbounds i64, ptr %next, i64 1
  %dst = getelementptr inbounds i64, ptr %dst_slot, i64 %k
  store i64 %elem, ptr %dst
  %next_k = add i64 %k, 1
  br label %copy
out:
  ret ptr %next
}

; concat: a fresh array holding a's elements followed by b's. Raw i64
; slot copies (no widening); both inputs untouched.
define ptr @kyro_arr_concat(ptr %a, ptr %b) {
entry:
  %alp = getelementptr inbounds i64, ptr %a, i64 0
  %alen = load i64, ptr %alp
  %blp = getelementptr inbounds i64, ptr %b, i64 0
  %blen = load i64, ptr %blp
  %total = add i64 %alen, %blen
  %next = call ptr @kyro_arr_new(i64 %total)
  %a_elems = getelementptr inbounds i64, ptr %a, i64 1
  %dst_elems = getelementptr inbounds i64, ptr %next, i64 1
  %a_bytes = mul i64 %alen, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %dst_elems, ptr %a_elems, i64 %a_bytes, i1 false)
  %b_elems = getelementptr inbounds i64, ptr %b, i64 1
  %b_dst = getelementptr inbounds i64, ptr %dst_elems, i64 %alen
  %b_bytes = mul i64 %blen, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %b_dst, ptr %b_elems, i64 %b_bytes, i1 false)
  ret ptr %next
}

; sort: selection sort ascending into a fresh array; the input is
; untouched. Elements move as raw i64 slots for Int/Bool/Char (zext'd
; values keep their signed order); Str slots are ptrtoint'd pointers
; compared by content via kyro_str_cmp. Float elements need double
; compares — see kyro_arr_sort_float (IEEE bits do not order as i64).
define ptr @kyro_arr_sort_int(ptr %arr) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %next = call ptr @kyro_arr_new(i64 %len)
  %src_elems = getelementptr inbounds i64, ptr %arr, i64 1
  %dst_elems = getelementptr inbounds i64, ptr %next, i64 1
  %bytes = mul i64 %len, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %dst_elems, ptr %src_elems, i64 %bytes, i1 false)
  ; Outer boundary: everything before %i is sorted.
  br label %outer
outer:
  %i = phi i64 [0, %entry], [%inext, %swap]
  %odone = icmp uge i64 %i, %len
  %inext_pre = add i64 %i, 1
  br i1 %odone, label %out, label %scan
scan:
  ; Inner scan: find the smallest element in [i+1, len); j starts at i+1.
  %j = phi i64 [%inext_pre, %outer], [%jnext, %cmp]
  %best = phi i64 [%i, %outer], [%bnext, %cmp]
  %sdone = icmp uge i64 %j, %len
  br i1 %sdone, label %swap, label %load
load:
  %jslot = getelementptr inbounds i64, ptr %dst_elems, i64 %j
  %jval = load i64, ptr %jslot
  %bslot = getelementptr inbounds i64, ptr %dst_elems, i64 %best
  %bval = load i64, ptr %bslot
  %take = icmp slt i64 %jval, %bval
  %bnext = select i1 %take, i64 %j, i64 %best
  %jnext = add i64 %j, 1
  br label %cmp
cmp:
  br label %scan
swap:
  ; Swap the smallest element into position i.
  %mslot = getelementptr inbounds i64, ptr %dst_elems, i64 %best
  %mval = load i64, ptr %mslot
  %islot = getelementptr inbounds i64, ptr %dst_elems, i64 %i
  %ival = load i64, ptr %islot
  store i64 %mval, ptr %islot
  store i64 %ival, ptr %mslot
  %inext = add i64 %i, 1
  br label %outer
out:
  ret ptr %next
}

; sort over Float elements: same selection sort, compares as doubles.
define ptr @kyro_arr_sort_float(ptr %arr) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %next = call ptr @kyro_arr_new(i64 %len)
  %src_elems = getelementptr inbounds i64, ptr %arr, i64 1
  %dst_elems = getelementptr inbounds i64, ptr %next, i64 1
  %bytes = mul i64 %len, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %dst_elems, ptr %src_elems, i64 %bytes, i1 false)
  br label %outer
outer:
  %i = phi i64 [0, %entry], [%inext, %swap]
  %odone = icmp uge i64 %i, %len
  %inext_pre = add i64 %i, 1
  br i1 %odone, label %out, label %scan
scan:
  %j = phi i64 [%inext_pre, %outer], [%jnext, %cmp]
  %best = phi i64 [%i, %outer], [%bnext, %cmp]
  %sdone = icmp uge i64 %j, %len
  br i1 %sdone, label %swap, label %load
load:
  %jslot = getelementptr inbounds i64, ptr %dst_elems, i64 %j
  %jbits = load i64, ptr %jslot
  %jval = bitcast i64 %jbits to double
  %bslot = getelementptr inbounds i64, ptr %dst_elems, i64 %best
  %bbits = load i64, ptr %bslot
  %bval = bitcast i64 %bbits to double
  %take = fcmp olt double %jval, %bval
  %bnext = select i1 %take, i64 %j, i64 %best
  %jnext = add i64 %j, 1
  br label %cmp
cmp:
  br label %scan
swap:
  %mslot = getelementptr inbounds i64, ptr %dst_elems, i64 %best
  %mval = load i64, ptr %mslot
  %islot = getelementptr inbounds i64, ptr %dst_elems, i64 %i
  %ival = load i64, ptr %islot
  store i64 %mval, ptr %islot
  store i64 %ival, ptr %mslot
  %inext = add i64 %i, 1
  br label %outer
out:
  ret ptr %next
}

; sort over String elements: same selection sort; slots are ptrtoint'd
; pointers, compared by content via kyro_str_cmp.
define ptr @kyro_arr_sort_str(ptr %arr) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %next = call ptr @kyro_arr_new(i64 %len)
  %src_elems = getelementptr inbounds i64, ptr %arr, i64 1
  %dst_elems = getelementptr inbounds i64, ptr %next, i64 1
  %bytes = mul i64 %len, 8
  call void @llvm.memcpy.p0.p0.i64(ptr %dst_elems, ptr %src_elems, i64 %bytes, i1 false)
  br label %outer
outer:
  %i = phi i64 [0, %entry], [%inext, %swap]
  %odone = icmp uge i64 %i, %len
  %inext_pre = add i64 %i, 1
  br i1 %odone, label %out, label %scan
scan:
  %j = phi i64 [%inext_pre, %outer], [%jnext, %cmp]
  %best = phi i64 [%i, %outer], [%bnext, %cmp]
  %sdone = icmp uge i64 %j, %len
  br i1 %sdone, label %swap, label %load
load:
  %jslot = getelementptr inbounds i64, ptr %dst_elems, i64 %j
  %jbits = load i64, ptr %jslot
  %jp = inttoptr i64 %jbits to ptr
  %bslot = getelementptr inbounds i64, ptr %dst_elems, i64 %best
  %bbits = load i64, ptr %bslot
  %bp = inttoptr i64 %bbits to ptr
  %ord = call i32 @kyro_str_cmp(ptr %jp, ptr %bp)
  %take = icmp slt i32 %ord, 0
  %bnext = select i1 %take, i64 %j, i64 %best
  %jnext = add i64 %j, 1
  br label %cmp
cmp:
  br label %scan
swap:
  %mslot = getelementptr inbounds i64, ptr %dst_elems, i64 %best
  %mval = load i64, ptr %mslot
  %islot = getelementptr inbounds i64, ptr %dst_elems, i64 %i
  %ival = load i64, ptr %islot
  store i64 %mval, ptr %islot
  store i64 %ival, ptr %mslot
  %inext = add i64 %i, 1
  br label %outer
out:
  ret ptr %next
}

; first/last: the boundary element, widened to i64. Empty arrays panic
; (E0402), like min/max. One helper serves both via the direction flag;
; Float reads back through its bits, Str through inttoptr.
@msg_firstlast_empty = private unnamed_addr constant [55 x i8] c"E0402: `first`/`last` of an empty array has no result\0A\00"
define i64 @kyro_arr_edge_int(ptr %arr, i1 %is_last) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %bad, label %pick
bad:
  call void @kyro_panic_msg(ptr @msg_firstlast_empty)
  unreachable
pick:
  %last_index = add i64 %len, -1
  %index = select i1 %is_last, i64 %last_index, i64 0
  %slot0 = getelementptr inbounds i64, ptr %arr, i64 1
  %eslot = getelementptr inbounds i64, ptr %slot0, i64 %index
  %value = load i64, ptr %eslot
  ret i64 %value
}
define double @kyro_arr_edge_float(ptr %arr, i1 %is_last) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %bad, label %pick
bad:
  call void @kyro_panic_msg(ptr @msg_firstlast_empty)
  unreachable
pick:
  %last_index = add i64 %len, -1
  %index = select i1 %is_last, i64 %last_index, i64 0
  %slot0 = getelementptr inbounds i64, ptr %arr, i64 1
  %eslot = getelementptr inbounds i64, ptr %slot0, i64 %index
  %bits = load i64, ptr %eslot
  %value = bitcast i64 %bits to double
  ret double %value
}
define ptr @kyro_arr_edge_str(ptr %arr, i1 %is_last) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %len = load i64, ptr %lenp
  %empty = icmp eq i64 %len, 0
  br i1 %empty, label %bad, label %pick
bad:
  call void @kyro_panic_msg(ptr @msg_firstlast_empty)
  unreachable
pick:
  %last_index = add i64 %len, -1
  %index = select i1 %is_last, i64 %last_index, i64 0
  %slot0 = getelementptr inbounds i64, ptr %arr, i64 1
  %eslot = getelementptr inbounds i64, ptr %slot0, i64 %index
  %bits = load i64, ptr %eslot
  %value = inttoptr i64 %bits to ptr
  ret ptr %value
}

; split: a fresh Array<Str> of the parts between non-overlapping
; occurrences of `sep`. An empty separator is unreachable from valid
; programs (the checker/runtime reject it as E0402); the empty-separator
; branch panics to keep native behavior aligned with the interpreter.
@msg_split_sep = private unnamed_addr constant [44 x i8] c"E0402: `split` separator must not be empty\0A\00"
define ptr @kyro_str_split(ptr %s, ptr %sep) {
entry:
  %slen = call i64 @strlen(ptr %s)
  %plen = call i64 @strlen(ptr %sep)
  %no_sep = icmp eq i64 %plen, 0
  br i1 %no_sep, label %bad_sep, label %count
bad_sep:
  call void @kyro_panic_msg(ptr @msg_split_sep)
  unreachable
count:
  br label %cloop
cloop:
  ; Scan non-overlapping matches: after a hit, skip the separator.
  %i = phi i64 [0, %count], [%iskip, %chit], [%inext, %cno]
  %found = phi i64 [0, %count], [%fnext, %chit], [%found, %cno]
  %cdone = icmp sgt i64 %i, %slen
  br i1 %cdone, label %alloc, label %ccheck
ccheck:
  %room = sub i64 %slen, %i
  %fits = icmp uge i64 %room, %plen
  br i1 %fits, label %ccmp, label %cno
ccmp:
  %pos = getelementptr inbounds i8, ptr %s, i64 %i
  %r = call i32 @memcmp(ptr %pos, ptr %sep, i64 %plen)
  %eq = icmp eq i32 %r, 0
  br i1 %eq, label %chit, label %cno
chit:
  %fnext = add i64 %found, 1
  %iskip = add i64 %i, %plen
  br label %cloop
cno:
  %inext = add i64 %i, 1
  br label %cloop
alloc:
  %parts = add i64 %found, 1
  %arr = call ptr @kyro_arr_new(i64 %parts)
  br label %floop
floop:
  ; fi: byte position the current part starts at; k: part index.
  %fi = phi i64 [0, %alloc], [%fjnext, %fhit], [%fi, %flast]
  %k = phi i64 [0, %alloc], [%knext, %fhit], [%klast, %flast]
  %fdone = icmp uge i64 %k, %parts
  br i1 %fdone, label %out, label %fscan
fscan:
  br label %sloop
sloop:
  %j = phi i64 [%fi, %fscan], [%jnext, %sno]
  %sdone = icmp sgt i64 %j, %slen
  br i1 %sdone, label %flast, label %scheck
scheck:
  %sroom = sub i64 %slen, %j
  %sfits = icmp uge i64 %sroom, %plen
  br i1 %sfits, label %scmp, label %sno
scmp:
  %spos = getelementptr inbounds i8, ptr %s, i64 %j
  %sr = call i32 @memcmp(ptr %spos, ptr %sep, i64 %plen)
  %seq = icmp eq i32 %sr, 0
  br i1 %seq, label %fhit, label %sno
fhit:
  ; Part [fi, j): copy into a fresh NUL-terminated buffer.
  %partlen = sub i64 %j, %fi
  %buflen = add i64 %partlen, 1
  %pbuf = call ptr @malloc(i64 %buflen)
  %from = getelementptr inbounds i8, ptr %s, i64 %fi
  call void @llvm.memcpy.p0.p0.i64(ptr %pbuf, ptr %from, i64 %partlen, i1 false)
  %pterm = getelementptr inbounds i8, ptr %pbuf, i64 %partlen
  store i8 0, ptr %pterm
  %dst1 = getelementptr inbounds i64, ptr %arr, i64 1
  %kslot = getelementptr inbounds i64, ptr %dst1, i64 %k
  %pbits = ptrtoint ptr %pbuf to i64
  store i64 %pbits, ptr %kslot
  %fjnext = add i64 %j, %plen
  %knext = add i64 %k, 1
  br label %floop
sno:
  %jnext = add i64 %j, 1
  br label %sloop
flast:
  ; No further separator: the part runs to the end of the string.
  %lastlen = sub i64 %slen, %fi
  %lbuflen = add i64 %lastlen, 1
  %lbuf = call ptr @malloc(i64 %lbuflen)
  %lfrom = getelementptr inbounds i8, ptr %s, i64 %fi
  call void @llvm.memcpy.p0.p0.i64(ptr %lbuf, ptr %lfrom, i64 %lastlen, i1 false)
  %lterm = getelementptr inbounds i8, ptr %lbuf, i64 %lastlen
  store i8 0, ptr %lterm
  %ldst = getelementptr inbounds i64, ptr %arr, i64 1
  %lslot = getelementptr inbounds i64, ptr %ldst, i64 %k
  %lbits = ptrtoint ptr %lbuf to i64
  store i64 %lbits, ptr %lslot
  %klast = add i64 %k, 1
  br label %floop
out:
  ret ptr %arr
}

; join: concatenate the string elements with `sep` between them into a
; fresh buffer. The element type is guaranteed Array<Str> by the checker.
define ptr @kyro_arr_join(ptr %arr, ptr %sep) {
entry:
  %lenp = getelementptr inbounds i64, ptr %arr, i64 0
  %count = load i64, ptr %lenp
  %slen = call i64 @strlen(ptr %sep)
  br label %total
total:
  ; Total bytes: sum of part lengths plus sep * (count - 1).
  %i = phi i64 [0, %entry], [%inext, %tbody]
  %sum = phi i64 [0, %entry], [%sumnext, %tbody]
  %tdone = icmp uge i64 %i, %count
  br i1 %tdone, label %alloc, label %tbody
tbody:
  %slot = getelementptr inbounds i64, ptr %arr, i64 1
  %eslot = getelementptr inbounds i64, ptr %slot, i64 %i
  %ebits = load i64, ptr %eslot
  %ep = inttoptr i64 %ebits to ptr
  %el = call i64 @strlen(ptr %ep)
  %sumnext = add i64 %sum, %el
  %inext = add i64 %i, 1
  br label %total
alloc:
  %has = icmp sgt i64 %count, 0
  %seps0 = sub i64 %count, 1
  %seps = select i1 %has, i64 %seps0, i64 0
  %septotal = mul i64 %slen, %seps
  %raw = add i64 %sum, %septotal
  %buf_len = add i64 %raw, 1
  %buf = call ptr @malloc(i64 %buf_len)
  br label %copy
copy:
  %ci = phi i64 [0, %alloc], [%cinext, %csep]
  %cur = phi ptr [%buf, %alloc], [%curnext, %csep]
  %cdone = icmp uge i64 %ci, %count
  br i1 %cdone, label %out, label %cbody
cbody:
  %cslot = getelementptr inbounds i64, ptr %arr, i64 1
  %ceslot = getelementptr inbounds i64, ptr %cslot, i64 %ci
  %cebits = load i64, ptr %ceslot
  %cep = inttoptr i64 %cebits to ptr
  %cpl = call i64 @strlen(ptr %cep)
  call void @llvm.memcpy.p0.p0.i64(ptr %cur, ptr %cep, i64 %cpl, i1 false)
  %after = getelementptr inbounds i8, ptr %cur, i64 %cpl
  %last = sub i64 %count, 1
  %is_last = icmp eq i64 %ci, %last
  br i1 %is_last, label %cend, label %csep
csep:
  call void @llvm.memcpy.p0.p0.i64(ptr %after, ptr %sep, i64 %slen, i1 false)
  %curnext = getelementptr inbounds i8, ptr %after, i64 %slen
  %cinext = add i64 %ci, 1
  br label %copy
cend:
  store i8 0, ptr %after
  ret ptr %buf
out:
  ; Empty array joins to "".
  store i8 0, ptr %buf
  ret ptr %buf
}

; find: first byte offset of `needle` in `s`, or -1. An empty needle
; matches at 0 (Rust str::find semantics).
define i64 @kyro_str_find(ptr %s, ptr %needle) {
  %nlen = call i64 @strlen(ptr %needle)
  %slen = call i64 @strlen(ptr %s)
  %empty = icmp eq i64 %nlen, 0
  br i1 %empty, label %at_zero, label %scan
at_zero:
  ret i64 0
scan:
  %limit = sub i64 %slen, %nlen
  br label %loop
loop:
  %i = phi i64 [0, %scan], [%next, %more]
  %exhausted = icmp sgt i64 %i, %limit
  br i1 %exhausted, label %no, label %try
try:
  %pos = getelementptr inbounds i8, ptr %s, i64 %i
  %r = call i32 @memcmp(ptr %pos, ptr %needle, i64 %nlen)
  %hit = icmp eq i32 %r, 0
  br i1 %hit, label %yes, label %more
more:
  %next = add i64 %i, 1
  br label %loop
yes:
  ret i64 %i
no:
  ret i64 -1
}

; replace: a fresh string with every non-overlapping occurrence of
; `from` swapped for `to`, scanning left to right. An empty `from`
; never matches (the input is copied). Two passes: count matches to
; size the output, then copy.
define ptr @kyro_str_replace(ptr %s, ptr %from, ptr %to) {
entry:
  %slen = call i64 @strlen(ptr %s)
  %plen = call i64 @strlen(ptr %from)
  %rlen = call i64 @strlen(ptr %to)
  %no_from = icmp eq i64 %plen, 0
  br i1 %no_from, label %copy_in, label %count
count:
  br label %cloop
cloop:
  ; Non-overlapping scan: after a hit, skip the match length.
  %i = phi i64 [0, %count], [%iskip, %chit], [%inext, %cno]
  %found = phi i64 [0, %count], [%fnext, %chit], [%found, %cno]
  %cdone = icmp sgt i64 %i, %slen
  br i1 %cdone, label %alloc, label %ccheck
ccheck:
  %room = sub i64 %slen, %i
  %fits = icmp uge i64 %room, %plen
  br i1 %fits, label %ccmp, label %cno
ccmp:
  %pos = getelementptr inbounds i8, ptr %s, i64 %i
  %r = call i32 @memcmp(ptr %pos, ptr %from, i64 %plen)
  %eq = icmp eq i32 %r, 0
  br i1 %eq, label %chit, label %cno
chit:
  %fnext = add i64 %found, 1
  %iskip = add i64 %i, %plen
  br label %cloop
cno:
  %inext = add i64 %i, 1
  br label %cloop
alloc:
  ; out_len = slen + found * (rlen - plen); rlen >= plen branch first.
  %delta = sub i64 %rlen, %plen
  %growth = mul i64 %found, %delta
  %raw = add i64 %slen, %growth
  %buf_len = add i64 %raw, 1
  %buf = call ptr @malloc(i64 %buf_len)
  br label %fill
fill:
  ; fi: byte position in the source; cur: write cursor in the output.
  %fi = phi i64 [0, %alloc], [%fskip, %fhit], [%finext, %fno]
  %cur = phi ptr [%buf, %alloc], [%curnext1, %fhit], [%curnext2, %fno]
  %fdone = icmp sgt i64 %fi, %slen
  br i1 %fdone, label %end, label %fcheck
fcheck:
  %froom = sub i64 %slen, %fi
  %ffits = icmp uge i64 %froom, %plen
  br i1 %ffits, label %fcmp, label %tail
fcmp:
  %fpos = getelementptr inbounds i8, ptr %s, i64 %fi
  %fr = call i32 @memcmp(ptr %fpos, ptr %from, i64 %plen)
  %feq = icmp eq i32 %fr, 0
  br i1 %feq, label %fhit, label %fno
fhit:
  call void @llvm.memcpy.p0.p0.i64(ptr %cur, ptr %to, i64 %rlen, i1 false)
  %curnext1 = getelementptr inbounds i8, ptr %cur, i64 %rlen
  %fskip = add i64 %fi, %plen
  br label %fill
fno:
  %src = getelementptr inbounds i8, ptr %s, i64 %fi
  %b = load i8, ptr %src
  %bdst = getelementptr inbounds i8, ptr %cur, i64 0
  store i8 %b, ptr %bdst
  %curnext2 = getelementptr inbounds i8, ptr %cur, i64 1
  %finext = add i64 %fi, 1
  br label %fill
tail:
  ; Fewer than plen bytes remain: no further match possible. Copy the
  ; rest verbatim and terminate.
  %rest = sub i64 %slen, %fi
  %restp = getelementptr inbounds i8, ptr %s, i64 %fi
  call void @llvm.memcpy.p0.p0.i64(ptr %cur, ptr %restp, i64 %rest, i1 false)
  %endp = getelementptr inbounds i8, ptr %cur, i64 %rest
  store i8 0, ptr %endp
  ret ptr %buf
end:
  store i8 0, ptr %cur
  ret ptr %buf
copy_in:
  ; Empty `from`: copy the input unchanged.
  %buf2 = call ptr @kyro_str_copy(ptr %s)
  ret ptr %buf2
}

; ---- File I/O builtins (M37) ----
; Whole-file operations on UTF-8 text, matching the interpreter's
; std::fs behavior. read_file returns a fresh NUL-terminated buffer or
; panics E0802 (missing/unreadable file); write/append return success
; as i1; exists opens+r closes the file.

declare ptr @fopen(ptr, ptr)
declare i32 @fclose(ptr)
declare i64 @fread(ptr, i64, i64, ptr)
declare i64 @fwrite(ptr, i64, i64, ptr)
declare i32 @fseek(ptr, i64, i32)
declare i64 @ftell(ptr)
declare void @rewind(ptr)

@mode_rb = private unnamed_addr constant [3 x i8] c"rb\00"
@mode_wb = private unnamed_addr constant [3 x i8] c"wb\00"
@mode_ab = private unnamed_addr constant [3 x i8] c"ab\00"
@mode_r = private unnamed_addr constant [2 x i8] c"r\00"
@msg_read_failed = private unnamed_addr constant [49 x i8] c"E0802: cannot read file (missing or unreadable)\0A\00"

define ptr @kyro_file_read(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @mode_rb)
  %nope = icmp eq ptr %f, null
  br i1 %nope, label %bad, label %size
bad:
  call void @kyro_panic_msg(ptr @msg_read_failed)
  call void @llvm.trap()
  unreachable
size:
  %ok1 = call i32 @fseek(ptr %f, i64 0, i32 2)
  %len = call i64 @ftell(ptr %f)
  call void @rewind(ptr %f)
  %buf_len = add i64 %len, 1
  %buf = call ptr @malloc(i64 %buf_len)
  %got = call i64 @fread(ptr %buf, i64 1, i64 %len, ptr %f)
  %endp = getelementptr inbounds i8, ptr %buf, i64 %got
  store i8 0, ptr %endp
  %closed = call i32 @fclose(ptr %f)
  ret ptr %buf
}

define i1 @kyro_file_write(ptr %path, ptr %data) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @mode_wb)
  %nope = icmp eq ptr %f, null
  br i1 %nope, label %fail, label %go
fail:
  ret i1 false
go:
  %len = call i64 @strlen(ptr %data)
  %wrote = call i64 @fwrite(ptr %data, i64 1, i64 %len, ptr %f)
  %closed = call i32 @fclose(ptr %f)
  %all = icmp eq i64 %wrote, %len
  ret i1 %all
}

define i1 @kyro_file_append(ptr %path, ptr %data) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @mode_ab)
  %nope = icmp eq ptr %f, null
  br i1 %nope, label %fail, label %go
fail:
  ret i1 false
go:
  %len = call i64 @strlen(ptr %data)
  %wrote = call i64 @fwrite(ptr %data, i64 1, i64 %len, ptr %f)
  %closed = call i32 @fclose(ptr %f)
  %all = icmp eq i64 %wrote, %len
  ret i1 %all
}

define i1 @kyro_file_exists(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @mode_r)
  %yes = icmp ne ptr %f, null
  ; fclose(NULL) is UB on Windows (invalid-parameter fastfail), so only
  ; close a handle fopen actually returned.
  br i1 %yes, label %close, label %done
close:
  %closed = call i32 @fclose(ptr %f)
  br label %done
done:
  ret i1 %yes
}

; Environment access (M39): getenv returns NULL for unset names; Kyro
; reads those as "" (matching the interpreter's unwrap_or_default).
declare ptr @getenv(ptr)

define ptr @kyro_env_get(ptr %name) {
entry:
  %val = call ptr @getenv(ptr %name)
  %set = icmp ne ptr %val, null
  br i1 %set, label %copy, label %empty
copy:
  %len = call i64 @strlen(ptr %val)
  %buf_len = add i64 %len, 1
  %buf = call ptr @malloc(i64 %buf_len)
  call void @llvm.memcpy.p0.p0.i64(ptr %buf, ptr %val, i64 %buf_len, i1 false)
  ret ptr %buf
empty:
  %one = call ptr @malloc(i64 1)
  %nulp = getelementptr inbounds i8, ptr %one, i64 0
  store i8 0, ptr %nulp
  ret ptr %one
}

define i1 @kyro_remove_file(ptr %path) {
entry:
  ; remove is C89 and works on files (not directories) on all platforms.
  %rc = call i32 @remove(ptr %path)
  %ok = icmp eq i32 %rc, 0
  ret i1 %ok
}

declare i32 @remove(ptr)

; Directory listing (M38): qsort comparator over a table of char*
; slots. The list-producing @kyro_read_dir itself lives in the
; platform-specific runtime (RUNTIME_LL_WINDOWS); the comparator is
; portable.
define i32 @kyro_strptr_cmp(ptr %a, ptr %b) {
entry:
  %abits = load i64, ptr %a
  %bbits = load i64, ptr %b
  %ap = inttoptr i64 %abits to ptr
  %bp = inttoptr i64 %bbits to ptr
  %r = call i32 @strcmp(ptr %ap, ptr %bp)
  ret i32 %r
}
"#;

/// Win32-only runtime pieces (M38 read_dir, M40 time). Appended to the
/// emitted module only when targeting Windows; a Linux clang cannot
/// resolve these symbols, so every generated exe would fail to link.
const RUNTIME_LL_WINDOWS: &str = r#"
declare ptr @FindFirstFileA(ptr, ptr)
declare i32 @FindNextFileA(i64, ptr)
declare i32 @FindClose(i64)

; Time (M40): wall-clock reads and a bounded sleep. Seconds come from
; _time64 (UCRT). Milliseconds come from _ftime64_s's FILETIME record
; (100ns ticks since 1601) divided down and rebased to the Unix epoch.
; Sleep is the Win32 Sleep(ms).
declare i64 @_time64(ptr)

; 1601->1970 gap in milliseconds.
@unix_epoch_gap_ms = private unnamed_addr constant i64 11644473600000

define i64 @kyro_now_unix() {
entry:
  %zero = alloca i64
  store i64 0, ptr %zero
  %secs = call i64 @_time64(ptr %zero)
  ret i64 %secs
}

declare i32 @_ftime64_s(ptr, ptr)

; _ftime64_s fills: +0 i32 dstflag, +8 i64 time (FILETIME 100ns ticks
; since 1601), +16 i32 millitm. Alloca 4 words to be safe.
define i64 @kyro_now_ms() {
entry:
  %buf = alloca i64, i64 4
  %rc = call i32 @_ftime64_s(ptr %buf, ptr %buf)
  %timp = getelementptr inbounds i8, ptr %buf, i64 8
  %ticks = load i64, ptr %timp
  %ms = udiv i64 %ticks, 10000
  %gap = load i64, ptr @unix_epoch_gap_ms
  %unix_ms = sub i64 %ms, %gap
  ret i64 %unix_ms
}

declare void @Sleep(i64)

define void @kyro_sleep_ms(i64 %ms) {
entry:
  %neg = icmp slt i64 %ms, 0
  %clamped = select i1 %neg, i64 0, i64 %ms
  call void @Sleep(i64 %clamped)
  ret void
}


; Directory listing (M38, Windows flavor): sorted Array<Str> of entry
; NAMES, matching the interpreter. Win32 flavor: FindFirstFileA loop
; (UCRT has no POSIX opendir/readdir). "." and ".." are skipped. A
; directory that cannot be opened panics E0802 (mirrors read_file).
define ptr @kyro_read_dir(ptr %path) {
entry:
  ; FindFirstFileA needs a search pattern: "<path>\\*".
  %plen = call i64 @strlen(ptr %path)
  %pat = call ptr @malloc(i64 %plen)
  call void @llvm.memcpy.p0.p0.i64(ptr %pat, ptr %path, i64 %plen, i1 false)
  %star = getelementptr inbounds i8, ptr %pat, i64 %plen
  store i8 92, ptr %star
  %star2 = getelementptr inbounds i8, ptr %pat, i64 %plen
  %s2 = getelementptr inbounds i8, ptr %star2, i64 1
  store i8 42, ptr %s2
  %s3 = getelementptr inbounds i8, ptr %star2, i64 2
  store i8 0, ptr %s3
  ; WIN32_FIND_DATAA is 320 bytes: dwFileAttributes(4) + 3 FILETIMEs
  ; (24) + sizes (8) + dwReserved0/1 (8) + cFileName[260] (at offset
  ; 44) + cAlternateFileName[14] + pad. 42 i64s = 336 bytes covers it.
  %fd = alloca i64, i64 42
  %find = call i64 @FindFirstFileA(ptr %pat, ptr %fd)
  %ok = icmp ne i64 %find, -1
  br i1 %ok, label %alloc, label %bad
bad:
  call void @kyro_panic_msg(ptr @msg_read_failed)
  unreachable
alloc:
  %ncell = alloca i64
  store i64 0, ptr %ncell
  ; Count pass: FindFirstFileA already yielded the first entry.
  br label %count
count:
  %n = load i64, ptr %ncell
  %namep = call ptr @kyro_find_name(ptr %fd)
  %first = load i8, ptr %namep
  %is_dot = icmp eq i8 %first, 46
  br i1 %is_dot, label %count_second, label %count_keep
count_second:
  %second = getelementptr inbounds i8, ptr %namep, i64 1
  %second_b = load i8, ptr %second
  ; Skip "." (NUL after the dot) and ".." (dot-dot-NUL). Dotfiles
  ; like ".gitignore" are kept.
  %is_dot_name = icmp eq i8 %second_b, 0
  br i1 %is_dot_name, label %count_next, label %count_third
count_third:
  %third = getelementptr inbounds i8, ptr %namep, i64 2
  %third_b = load i8, ptr %third
  %is_dotdot = icmp eq i8 %third_b, 0
  br i1 %is_dotdot, label %count_next, label %count_keep
count_keep:
  %nnext = add i64 %n, 1
  store i64 %nnext, ptr %ncell
  br label %count_next
count_next:
  %more = call i32 @FindNextFileA(i64 %find, ptr %fd)
  %has = icmp ne i32 %more, 0
  br i1 %has, label %count, label %alloc2
alloc2:
  %n2 = load i64, ptr %ncell
  %arr = call ptr @kyro_arr_new(i64 %n2)
  %kcell = alloca i64
  store i64 0, ptr %kcell
  ; Fill pass: restart the enumeration from the first entry.
  call i32 @FindClose(i64 %find)
  %find2 = call i64 @FindFirstFileA(ptr %pat, ptr %fd)
  br label %fill
fill:
  %k = load i64, ptr %kcell
  %fnamep = call ptr @kyro_find_name(ptr %fd)
  %ffirst = load i8, ptr %fnamep
  %fis_dot = icmp eq i8 %ffirst, 46
  br i1 %fis_dot, label %fill_second, label %fill_keep
fill_second:
  %fsecond = getelementptr inbounds i8, ptr %fnamep, i64 1
  %fsecond_b = load i8, ptr %fsecond
  %fis_dot_name = icmp eq i8 %fsecond_b, 0
  br i1 %fis_dot_name, label %fill_next, label %fill_third
fill_third:
  %fthird = getelementptr inbounds i8, ptr %fnamep, i64 2
  %fthird_b = load i8, ptr %fthird
  %fis_dotdot = icmp eq i8 %fthird_b, 0
  br i1 %fis_dotdot, label %fill_next, label %fill_keep
fill_keep:
  %nlen = call i64 @strlen(ptr %fnamep)
  %nbuf_len = add i64 %nlen, 1
  %nbuf = call ptr @malloc(i64 %nbuf_len)
  call void @llvm.memcpy.p0.p0.i64(ptr %nbuf, ptr %fnamep, i64 %nbuf_len, i1 false)
  %slot1 = getelementptr inbounds i64, ptr %arr, i64 1
  %slotk = getelementptr inbounds i64, ptr %slot1, i64 %k
  %nbits = ptrtoint ptr %nbuf to i64
  store i64 %nbits, ptr %slotk
  %knext = add i64 %k, 1
  store i64 %knext, ptr %kcell
  br label %fill_next
fill_next:
  %fmore = call i32 @FindNextFileA(i64 %find2, ptr %fd)
  %fhas = icmp ne i32 %fmore, 0
  br i1 %fhas, label %fill, label %sort
sort:
  call i32 @FindClose(i64 %find2)
  %n3 = load i64, ptr %ncell
  %base = getelementptr inbounds i64, ptr %arr, i64 1
  call void @qsort(ptr %base, i64 %n3, i64 8, ptr @kyro_strptr_cmp)
  ret ptr %arr
}

define ptr @kyro_find_name(ptr %fd) {
entry:
  ; cFileName is at offset 44 (attributes + 3 FILETIMEs + sizes +
  ; two reserved dwords).
  %name = getelementptr inbounds i8, ptr %fd, i64 44
  ret ptr %name
}
"#;

/// POSIX runtime (Linux/macOS): the same time and directory builtins
/// over POSIX APIs — gettimeofday() for the clock, nanosleep() for
/// the sleep, and opendir/readdir/closedir with a two-pass count/fill
/// like the Windows FindFirstFileA flavor.
const RUNTIME_LL_POSIX: &str = r#"declare ptr @opendir(ptr)
declare ptr @readdir(ptr)
declare i32 @closedir(ptr)

; gettimeofday fills two i64 slots: seconds at +0, microseconds at +8.
declare i32 @gettimeofday(ptr, ptr)

define i64 @kyro_now_unix() {
entry:
  %tv = alloca i64, i64 2
  ; The timezone argument needs its own storage: passing %tv as both
  ; arguments makes the tz write (8 bytes at +0) clobber tv_sec.
  %tz = alloca i64
  %rc = call i32 @gettimeofday(ptr %tv, ptr %tz)
  %secs = load i64, ptr %tv
  ret i64 %secs
}

define i64 @kyro_now_ms() {
entry:
  %tv = alloca i64, i64 2
  %tz = alloca i64
  %rc = call i32 @gettimeofday(ptr %tv, ptr %tz)
  %secs = load i64, ptr %tv
  %usecp = getelementptr inbounds i64, ptr %tv, i64 1
  %usecs = load i64, ptr %usecp
  %ms = mul i64 %secs, 1000
  %ums = udiv i64 %usecs, 1000
  %total = add i64 %ms, %ums
  ret i64 %total
}

; nanosleep takes a { i64 tv_sec; i64 tv_nsec; } record by value (by
; address); two slots cover it.
declare i32 @nanosleep(ptr, ptr)

define void @kyro_sleep_ms(i64 %ms) {
entry:
  %neg = icmp slt i64 %ms, 0
  %clamped = select i1 %neg, i64 0, i64 %ms
  %req = alloca i64, i64 2
  store i64 %clamped, ptr %req
  %nsecp = getelementptr inbounds i64, ptr %req, i64 1
  %ns = mul i64 %clamped, 1000000
  store i64 %ns, ptr %nsecp
  %rc = call i32 @nanosleep(ptr %req, ptr %req)
  ret void
}

; Directory listing (M38, POSIX flavor): opendir/readdir loop, the
; same two-pass count/fill shape as the Windows flavor. readdir
; returns a dirent whose first field (+0) is ino_t and whose name
; d_name starts at +19 on x86_64 glibc/musl (8 ino + 8 off + 2
; reclen + 1 type = 19 bytes of prefix before the name). "." and
; ".." are skipped; a directory that cannot be opened panics E0802.
define ptr @kyro_read_dir(ptr %path) {
entry:
  %dir = call ptr @opendir(ptr %path)
  %ok = icmp ne ptr %dir, null
  br i1 %ok, label %alloc, label %bad
bad:
  call void @kyro_panic_msg(ptr @msg_read_failed)
  unreachable
alloc:
  %ncell = alloca i64
  store i64 0, ptr %ncell
  br label %count
count:
  %ent = call ptr @readdir(ptr %dir)
  %has = icmp ne ptr %ent, null
  br i1 %has, label %count_classify, label %alloc2
count_classify:
  %namep = getelementptr inbounds i8, ptr %ent, i64 19
  %first = load i8, ptr %namep
  %is_dot = icmp eq i8 %first, 46
  br i1 %is_dot, label %count_second, label %count_keep
count_second:
  %second = getelementptr inbounds i8, ptr %namep, i64 1
  %second_b = load i8, ptr %second
  ; "." is dot-NUL; ".." is dot-dot-NUL. Other dotfiles are kept.
  %is_dot_name = icmp eq i8 %second_b, 0
  br i1 %is_dot_name, label %count, label %count_third
count_third:
  %third = getelementptr inbounds i8, ptr %namep, i64 2
  %third_b = load i8, ptr %third
  %is_dotdot = icmp eq i8 %third_b, 0
  br i1 %is_dotdot, label %count, label %count_keep
count_keep:
  %n = load i64, ptr %ncell
  %nnext = add i64 %n, 1
  store i64 %nnext, ptr %ncell
  br label %count
alloc2:
  %n2 = load i64, ptr %ncell
  %arr = call ptr @kyro_arr_new(i64 %n2)
  %kcell = alloca i64
  store i64 0, ptr %kcell
  call i32 @closedir(ptr %dir)
  %dir2 = call ptr @opendir(ptr %path)
  %ok2 = icmp ne ptr %dir2, null
  br i1 %ok2, label %fill, label %bad
fill:
  %ent2 = call ptr @readdir(ptr %dir2)
  %has2 = icmp ne ptr %ent2, null
  br i1 %has2, label %fill_classify, label %sort
fill_classify:
  %fnamep = getelementptr inbounds i8, ptr %ent2, i64 19
  %ffirst = load i8, ptr %fnamep
  %fis_dot = icmp eq i8 %ffirst, 46
  br i1 %fis_dot, label %fill_second, label %fill_keep
fill_second:
  %fsecond = getelementptr inbounds i8, ptr %fnamep, i64 1
  %fsecond_b = load i8, ptr %fsecond
  %fis_dot_name = icmp eq i8 %fsecond_b, 0
  br i1 %fis_dot_name, label %fill, label %fill_third
fill_third:
  %fthird = getelementptr inbounds i8, ptr %fnamep, i64 2
  %fthird_b = load i8, ptr %fthird
  %fis_dotdot = icmp eq i8 %fthird_b, 0
  br i1 %fis_dotdot, label %fill, label %fill_keep
fill_keep:
  %k = load i64, ptr %kcell
  %nlen = call i64 @strlen(ptr %fnamep)
  %nbuf_len = add i64 %nlen, 1
  %nbuf = call ptr @malloc(i64 %nbuf_len)
  call void @llvm.memcpy.p0.p0.i64(ptr %nbuf, ptr %fnamep, i64 %nbuf_len, i1 false)
  %slot1 = getelementptr inbounds i64, ptr %arr, i64 1
  %slotk = getelementptr inbounds i64, ptr %slot1, i64 %k
  %nbits = ptrtoint ptr %nbuf to i64
  store i64 %nbits, ptr %slotk
  %knext = add i64 %k, 1
  store i64 %knext, ptr %kcell
  br label %fill
sort:
  call i32 @closedir(ptr %dir2)
  %n3 = load i64, ptr %ncell
  %base = getelementptr inbounds i64, ptr %arr, i64 1
  call void @qsort(ptr %base, i64 %n3, i64 8, ptr @kyro_strptr_cmp)
  ret ptr %arr
}
"#;

/// Emit a complete LLVM IR module for the program.
pub fn emit_module(module: &Module) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "; Kyro-generated LLVM IR");
    let _ = writeln!(
        out,
        "target triple = \"{}\"",
        default_triple()
    );
    out.push_str(RUNTIME_LL);
    if cfg!(target_os = "windows") {
        out.push_str(RUNTIME_LL_WINDOWS);
    } else {
        out.push_str(RUNTIME_LL_POSIX);
    }

    // Extern (host, C ABI) declarations: the symbols live in a linked
    // library (kyro_desktop.lib), not in this module.
    for extern_fn in &module.externs {
        let params: Vec<String> = extern_fn
            .params
            .iter()
            .map(|ty| type_name(*ty).to_string())
            .collect();
        let ret = match extern_fn.rets.first().copied() {
            Some(kyro_ir::ValueType::Unit) | None => "void".to_string(),
            Some(ty) => type_name(ty).to_string(),
        };
        let _ = writeln!(
            out,
            "declare {ret} @{}({})",
            extern_fn.name,
            params.join(", ")
        );
    }

    let strings = collect_strings(module);
    for (index, text) in strings.iter().enumerate() {
        let _ = writeln!(out, "{}", string_global(index, text));
    }

    for function in &module.functions {
        let extern_names: Vec<String> = module
            .externs
            .iter()
            .map(|e| e.name.clone())
            .collect();
        emit_function(&mut out, function, &strings, &extern_names);
    }
    out
}

fn default_triple() -> String {
    #[cfg(target_os = "windows")]
    {
        "x86_64-pc-windows-msvc".to_string()
    }
    #[cfg(target_os = "macos")]
    {
        // macOS runners are arm64; the triple decides Mach-O codegen —
        // a Linux triple here produces ELF objects ld64 cannot link.
        "arm64-apple-darwin".to_string()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "x86_64-unknown-linux-gnu".to_string()
    }
}

fn collect_strings(module: &Module) -> Vec<String> {
    let mut strings: Vec<String> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let intern = |strings: &mut Vec<String>,
                  index: &mut HashMap<String, usize>,
                  text: &String|
     -> usize {
        if let Some(i) = index.get(text) {
            return *i;
        }
        let i = strings.len();
        strings.push(text.clone());
        index.insert(text.clone(), i);
        i
    };
    for function in &module.functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                if let Instruction::Const {
                    value: Constant::Str(text),
                    ..
                } = instruction
                {
                    intern(&mut strings, &mut index, text);
                }
            }
        }
    }
    strings
}

fn string_global(index: usize, text: &str) -> String {
    let length = text.as_bytes().len() + 1;
    format!(
        "@str{index} = private unnamed_addr constant [{length} x i8] c\"{escaped}\\00\"\n",
        escaped = escaped_string(text)
    )
}

fn escaped_string(text: &str) -> String {
    let mut escaped = String::new();
    for byte in text.bytes() {
        let printable = (0x20..0x7f).contains(&byte) && byte != b'\\' && byte != b'"';
        if printable {
            escaped.push(byte as char);
        } else {
            let _ = write!(escaped, "\\{:02x}", byte);
        }
    }
    escaped
}

fn value_reg(value: ValueId) -> String {
    format!("%v{}", value.0)
}

fn slot_reg(slot: SlotId) -> String {
    format!("%s{}", slot.0)
}

fn block_label(block: BlockId) -> String {
    format!("bb{}", block.0)
}

fn type_name(ty: kyro_ir::ValueType) -> &'static str {
    match ty {
        kyro_ir::ValueType::Unit => "i1",
        kyro_ir::ValueType::Int => "i64",
        kyro_ir::ValueType::Float => "double",
        kyro_ir::ValueType::Bool => "i1",
        kyro_ir::ValueType::Str => "ptr",
        kyro_ir::ValueType::Char => "i8",
        // An array handle: a pointer to a { i64 len, [N x i64] elems }
        // runtime object; the element code is not part of the native ABI.
        kyro_ir::ValueType::Array(_) => "ptr",
    }
}

fn constant_value(constant: &Constant) -> (String, String) {
    match constant {
        Constant::Unit => ("i1".to_string(), "false".to_string()),
        Constant::Int(v) => ("i64".to_string(), v.to_string()),
        Constant::Float(v) => ("double".to_string(), format_float(*v)),
        Constant::Bool(v) => ("i1".to_string(), if *v { "true" } else { "false" }.to_string()),
        Constant::Str(_) => ("ptr".to_string(), "null".to_string()),
        Constant::Char(c) => ("i8".to_string(), format!("{}", *c as u8)),
    }
}

fn format_float(v: f64) -> String {
    if v == v.trunc() && v.is_finite() && v.abs() < 1e15 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

fn ret_type_name(function: &Function) -> String {
    match function.rets.len() {
        0 | 1 => type_name(
            function
                .rets
                .first()
                .copied()
                .unwrap_or(kyro_ir::ValueType::Unit),
        )
        .to_string(),
        _ => format!(
            "{{ {} }}",
            function
                .rets
                .iter()
                .map(|ty| type_name(*ty))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn emit_function(out: &mut String, function: &Function, strings: &[String], extern_names: &[String]) {
    let _ = writeln!(out, "\ndefine {} @kyro_{}(", ret_type_name(function), function.name);
    // Parameters are named SSA values (%p0, %p1, ...) stored into their
    // slots at entry; Kyro's ValueId registers are minted per instruction.
    for (i, param) in function.params.iter().enumerate() {
        if i > 0 {
            let _ = write!(out, ", ");
        }
        let _ = write!(out, "{} %p{}", type_name(param.ty), i);
    }
    let _ = writeln!(out, ") {{");

    for (index, slot) in function.slots.iter().enumerate() {
        let _ = writeln!(
            out,
            "  {} = alloca {}",
            slot_reg(SlotId(index)),
            type_name(slot.ty)
        );
    }

    // Store each parameter into its slot so later Load instructions read it.
    for (i, param) in function.params.iter().enumerate() {
        let _ = writeln!(
            out,
            "  store {} %p{}, ptr {}",
            type_name(param.ty),
            i,
            slot_reg(param.slot)
        );
    }
    // The allocas and parameter stores form an LLVM entry preamble; jump
    // explicitly into the first Kyro block (every LLVM block needs a
    // terminator, and implicit fall-through into a label is not allowed).
    let _ = writeln!(out, "  br label %{}", block_label(BlockId(0)));

    for (block_index, block) in function.blocks.iter().enumerate() {
        let _ = writeln!(out, "\n{}:", block_label(BlockId(block_index)));
        for instruction in &block.instructions {
            emit_instruction(out, function, instruction, strings, extern_names);
        }
        match block.terminator.as_ref() {
            Some(Terminator::Return { values, .. }) => {
                match values.len() {
                    0 => {
                        let _ = writeln!(out, "  ret i1 false");
                    }
                    1 => {
                        let ty = function
                            .value_types
                            .get(values[0].0)
                            .copied()
                            .unwrap_or(kyro_ir::ValueType::Unit);
                        let _ = writeln!(out, "  ret {} {}", type_name(ty), value_reg(values[0]));
                    }
                    _ => {
                        // Multi-field return: build the literal aggregate.
                        let agg_ty = ret_type_name(function);
                        let mut current = "undef".to_string();
                        for (index, value) in values.iter().enumerate() {
                            let ty = function
                                .value_types
                                .get(value.0)
                                .copied()
                                .unwrap_or(kyro_ir::ValueType::Unit);
                            let reg = format!("%agg{}", index);
                            let _ = writeln!(
                                out,
                                "  {reg} = insertvalue {agg_ty} {current}, {} {}, {index}",
                                type_name(ty),
                                value_reg(*value)
                            );
                            current = reg;
                        }
                        let _ = writeln!(out, "  ret {agg_ty} {current}");
                    }
                }
            }
            Some(Terminator::Jump { target }) => {
                let _ = writeln!(out, "  br label %{}", block_label(*target));
            }
            Some(Terminator::Branch {
                condition,
                then_block,
                else_block,
                ..
            }) => {
                let _ = writeln!(
                    out,
                    "  br i1 {}, label %{}, label %{}",
                    value_reg(*condition),
                    block_label(*then_block),
                    block_label(*else_block)
                );
            }
            None => {
                let _ = writeln!(out, "  unreachable");
            }
        }
    }
    let _ = writeln!(out, "}}\n");
}

fn emit_instruction(
    out: &mut String,
    function: &Function,
    instruction: &Instruction,
    strings: &[String],
    extern_names: &[String],
) {
    match instruction {
        Instruction::Const { target, value, .. } => {
            let (ty, literal) = constant_value(value);
            if let Constant::Str(_) = value {
                // Str constants reference their global; index resolved at
                // emission time via the strings table order.
                let index = strings.iter().position(|s| match value {
                    Constant::Str(text) => s == text,
                    _ => false,
                });
                let text = match value {
                    Constant::Str(text) => text,
                    _ => unreachable!(),
                };
                let bytes = text.as_bytes().len() + 1;
                let _ = writeln!(
                    out,
                    "  {} = getelementptr inbounds [{} x i8], ptr @str{}, i64 0, i64 0",
                    value_reg(*target),
                    bytes,
                    index.unwrap_or(0)
                );
                return;
            }
            // Materialize the constant through an add/fadd with the
            // identity element so the literal becomes an instruction result.
            if ty == "double" {
                let _ = writeln!(out, "  {} = fadd {} {}, 0.0", value_reg(*target), ty, literal);
            } else {
                let _ = writeln!(out, "  {} = add {} {}, 0", value_reg(*target), ty, literal);
            }
        }
        Instruction::Load { target, source, .. } => {
            let ty = function.slots.get(source.0).map(|s| s.ty).unwrap_or(kyro_ir::ValueType::Unit);
            let _ = writeln!(
                out,
                "  {} = load {}, ptr {}",
                value_reg(*target),
                type_name(ty),
                slot_reg(*source)
            );
        }
        Instruction::Store { target, value, .. } => {
            let ty = function.slots.get(target.0).map(|s| s.ty).unwrap_or(kyro_ir::ValueType::Unit);
            let _ = writeln!(
                out,
                "  store {} {}, ptr {}",
                type_name(ty),
                value_reg(*value),
                slot_reg(*target)
            );
        }
        Instruction::Binary { target, op, lhs, rhs, span: _ } => {
            emit_binary(out, function, *target, *op, *lhs, *rhs);
        }
        Instruction::Unary { target, op, operand, .. } => {
            let ty = function.value_types.get(operand.0).copied().unwrap_or(kyro_ir::ValueType::Unit);
            match op {
                UnaryOp::Neg => match ty {
                    kyro_ir::ValueType::Float => {
                        // `fneg` (or `fsub double 0.0`) — a literal `0` is an
                        // integer constant and illegal for double.
                        let _ = writeln!(
                            out,
                            "  {} = fneg double {}",
                            value_reg(*target),
                            value_reg(*operand)
                        );
                    }
                    _ => {
                        let _ = writeln!(out, "  {} = sub {} 0, {}", value_reg(*target), type_name(ty), value_reg(*operand));
                    }
                },
                UnaryOp::Not => {
                    let _ = writeln!(out, "  {} = xor i1 {}, true", value_reg(*target), value_reg(*operand));
                }
            }
        }
        Instruction::Call { targets, callee, args, .. } => {
            emit_call(out, function, targets, callee, args, extern_names);
        }
        Instruction::Drop { value, ty, .. } => {
            // Only pointer values own heap memory today; the free helper
            // ignores everything else (its call sites are type-driven).
            // A String frees its buffer; an array frees its table (the
            // element buffers stay bump-arena: tables share them freely).
            if *ty == kyro_ir::ValueType::Str {
                let _ = writeln!(
                    out,
                    "  call void @kyro_drop(ptr {})",
                    value_reg(*value)
                );
            } else if matches!(ty, kyro_ir::ValueType::Array(_)) {
                let _ = writeln!(
                    out,
                    "  call void @kyro_drop(ptr {})",
                    value_reg(*value)
                );
            }
        }
    }
}

fn emit_binary(
    out: &mut String,
    function: &Function,
    target: ValueId,
    op: BinaryOp,
    lhs: ValueId,
    rhs: ValueId,
) {
    use BinaryOp::*;
    let operand_ty = function.value_types.get(lhs.0).copied().unwrap_or(kyro_ir::ValueType::Unit);
    let rhs_ty = function.value_types.get(rhs.0).copied().unwrap_or(kyro_ir::ValueType::Unit);
    let lhs_str = value_reg(lhs);
    let rhs_str = value_reg(rhs);
    let target_str = value_reg(target);

    // String/Char concatenation and Str comparisons go through runtime
    // helpers — a Str is a `ptr`, so plain `add`/`icmp` would compute
    // pointer arithmetic instead of string values.
    if op == Add
        && matches!(
            (operand_ty, rhs_ty),
            (kyro_ir::ValueType::Str | kyro_ir::ValueType::Char, kyro_ir::ValueType::Str | kyro_ir::ValueType::Char)
        )
    {
        // Normalize both operands to `ptr`: a Char is widened to its
        // i32 code point and boxed as a one-char heap string first.
        let lhs_ptr = match operand_ty {
            kyro_ir::ValueType::Char => {
                let wide = format!("%catw_l{}", target.0);
                let _ = writeln!(out, "  {wide} = zext i8 {lhs_str} to i32");
                let boxed = format!("%catb_l{}", target.0);
                let _ = writeln!(out, "  {boxed} = call ptr @kyro_char_str(i32 {wide})");
                boxed
            }
            _ => lhs_str.clone(),
        };
        let rhs_ptr = match rhs_ty {
            kyro_ir::ValueType::Char => {
                let wide = format!("%catw_r{}", target.0);
                let _ = writeln!(out, "  {wide} = zext i8 {rhs_str} to i32");
                let boxed = format!("%catb_r{}", target.0);
                let _ = writeln!(out, "  {boxed} = call ptr @kyro_char_str(i32 {wide})");
                boxed
            }
            _ => rhs_str.clone(),
        };
        let _ = writeln!(
            out,
            "  {target_str} = call ptr @kyro_str_concat(ptr {lhs_ptr}, ptr {rhs_ptr})"
        );
        return;
    }
    if matches!(op, Eq | Ne | Lt | Le | Gt | Ge)
        && operand_ty == kyro_ir::ValueType::Str
        && rhs_ty == kyro_ir::ValueType::Str
    {
        let cmp_reg = format!("%strcmp{}", target.0);
        let _ = writeln!(
            out,
            "  {cmp_reg} = call i32 @kyro_str_cmp(ptr {lhs_str}, ptr {rhs_str})"
        );
        // kyro_str_cmp returns -1/0/1; select the Bool per operation.
        let (pred, expected): (&str, i32) = match op {
            Eq => ("eq", 0),
            Ne => ("ne", 0),
            Lt => ("eq", -1),
            Le => ("ne", 1),
            Gt => ("eq", 1),
            _ => ("ne", -1),
        };
        let _ = writeln!(out, "  {target_str} = icmp {pred} i32 {cmp_reg}, {expected}");
        return;
    }

    let is_float = operand_ty == kyro_ir::ValueType::Float;
    // Char registers are i8; integer comparisons run on i64, so widen
    // Char operands first (zext preserves the code point order).
    let (lhs_str, rhs_str) = if operand_ty == kyro_ir::ValueType::Char {
        let lw = format!("%charw_l{}", target.0);
        let rw = format!("%charw_r{}", target.0);
        let _ = writeln!(out, "  {lw} = zext i8 {lhs_str} to i64");
        let _ = writeln!(out, "  {rw} = zext i8 {rhs_str} to i64");
        (lw, rw)
    } else {
        (lhs_str, rhs_str)
    };

    let text = match (op, is_float) {
        (Add, false) => format!("  {target_str} = add i64 {lhs_str}, {rhs_str}"),
        (Add, true) => format!("  {target_str} = fadd double {lhs_str}, {rhs_str}"),
        (Sub, false) => format!("  {target_str} = sub i64 {lhs_str}, {rhs_str}"),
        (Sub, true) => format!("  {target_str} = fsub double {lhs_str}, {rhs_str}"),
        (Mul, false) => format!("  {target_str} = mul i64 {lhs_str}, {rhs_str}"),
        (Mul, true) => format!("  {target_str} = fmul double {lhs_str}, {rhs_str}"),
        (Div, false) => format!("  {target_str} = sdiv i64 {lhs_str}, {rhs_str}"),
        (Div, true) => format!("  {target_str} = fdiv double {lhs_str}, {rhs_str}"),
        (Rem, false) => format!("  {target_str} = srem i64 {lhs_str}, {rhs_str}"),
        (Rem, true) => format!("  {target_str} = frem double {lhs_str}, {rhs_str}"),
        (Eq, false) if operand_ty == kyro_ir::ValueType::Bool => {
            format!("  {target_str} = icmp eq i1 {lhs_str}, {rhs_str}")
        }
        (Ne, false) if operand_ty == kyro_ir::ValueType::Bool => {
            format!("  {target_str} = icmp ne i1 {lhs_str}, {rhs_str}")
        }
        (Eq, false) => format!("  {target_str} = icmp eq i64 {lhs_str}, {rhs_str}"),
        (Eq, true) => format!("  {target_str} = fcmp oeq double {lhs_str}, {rhs_str}"),
        (Ne, false) => format!("  {target_str} = icmp ne i64 {lhs_str}, {rhs_str}"),
        (Ne, true) => format!("  {target_str} = fcmp one double {lhs_str}, {rhs_str}"),
        (Lt, false) => format!("  {target_str} = icmp slt i64 {lhs_str}, {rhs_str}"),
        (Lt, true) => format!("  {target_str} = fcmp olt double {lhs_str}, {rhs_str}"),
        (Le, false) => format!("  {target_str} = icmp sle i64 {lhs_str}, {rhs_str}"),
        (Le, true) => format!("  {target_str} = fcmp ole double {lhs_str}, {rhs_str}"),
        (Gt, false) => format!("  {target_str} = icmp sgt i64 {lhs_str}, {rhs_str}"),
        (Gt, true) => format!("  {target_str} = fcmp ogt double {lhs_str}, {rhs_str}"),
        (Ge, false) => format!("  {target_str} = icmp sge i64 {lhs_str}, {rhs_str}"),
        (Ge, true) => format!("  {target_str} = fcmp oge double {lhs_str}, {rhs_str}"),
        (And, _) => format!("  {target_str} = and i1 {lhs_str}, {rhs_str}"),
        (Or, _) => format!("  {target_str} = or i1 {lhs_str}, {rhs_str}"),
    };
    let _ = writeln!(out, "{text}");
}

fn emit_call(
    out: &mut String,
    function: &Function,
    targets: &[ValueId],
    callee: &str,
    args: &[ValueId],
    extern_names: &[String],
) {
    let target = targets.first().copied().unwrap_or(ValueId(0));
    let target_str = value_reg(target);
    if callee == "print" {
        // Dispatch on the argument's type to the right runtime helper.
        let Some(&arg) = args.first() else {
            return;
        };
        let arg_ty = function.value_types.get(arg.0).copied().unwrap_or(kyro_ir::ValueType::Unit);
        match arg_ty {
            kyro_ir::ValueType::Int => {
                let _ = writeln!(out, "  call void @kyro_print_int(i64 {})", value_reg(arg));
            }
            kyro_ir::ValueType::Float => {
                let _ = writeln!(out, "  call void @kyro_print_float(double {})", value_reg(arg));
            }
            kyro_ir::ValueType::Bool => {
                let _ = writeln!(out, "  call void @kyro_print_bool(i1 {})", value_reg(arg));
            }
            kyro_ir::ValueType::Unit => {
                let _ = writeln!(out, "  call void @kyro_print_unit()");
            }
            kyro_ir::ValueType::Str => {
                let _ = writeln!(
                    out,
                    "  call i32 (ptr, ...) @printf(ptr @fmt_str, ptr {})",
                    value_reg(arg)
                );
            }
            kyro_ir::ValueType::Char => {
                // Characters print without quotes or newline; a Char is a
                // single byte value, print it via a one-char format.
                let _ = writeln!(
                    out,
                    "  call i32 (ptr, ...) @printf(ptr @fmt_char, i8 {})",
                    value_reg(arg)
                );
            }
            kyro_ir::ValueType::Array(_) => {
                // Arrays print as their address (no element formatting in
                // the runtime yet); same shape as the other opaque values.
                let _ = writeln!(
                    out,
                    "  call i32 (ptr, ...) @printf(ptr @fmt_str, ptr {})",
                    value_reg(arg)
                );
            }
        }
        let _ = writeln!(out, "  {} = xor i1 false, false", target_str);
        return;
    }

    // Builtins lower to inline LLVM instructions (Int) or LLVM intrinsics
    // (Float). The checker has validated arity and argument types.
    let arg0_ty = args
        .first()
        .and_then(|arg| function.value_types.get(arg.0).copied())
        .unwrap_or(kyro_ir::ValueType::Unit);
    let arg0 = |args: &[ValueId]| args.first().map(|a| value_reg(*a)).unwrap_or_default();
    let arg1 = |args: &[ValueId]| args.get(1).map(|a| value_reg(*a)).unwrap_or_default();
    let arg2 = |args: &[ValueId]| args.get(2).map(|a| value_reg(*a));
    match (callee, args.len()) {
        ("abs", 1) if arg0_ty == kyro_ir::ValueType::Int => {
            // abs(x): pick 0-x when x < 0 else x.
            let neg_reg = format!("%absneg{}", target.0);
            let _ = writeln!(out, "  {neg_reg} = sub i64 0, {}", arg0(args));
            let cond = format!("%abscond{}", target.0);
            let _ = writeln!(
                out,
                "  {cond} = icmp slt i64 {}, 0",
                arg0(args)
            );
            let _ = writeln!(
                out,
                "  {target_str} = select i1 {cond}, i64 {neg_reg}, i64 {}",
                arg0(args)
            );
            return;
        }
        ("abs", 1) if arg0_ty == kyro_ir::ValueType::Float => {
            let _ = writeln!(
                out,
                "  {target_str} = call double @llvm.fabs.f64(double {})",
                arg0(args)
            );
            return;
        }
        ("min", 2) | ("max", 2) if arg0_ty == kyro_ir::ValueType::Int => {
            let pick_lower = callee == "min";
            let cmp = if pick_lower { "slt" } else { "sgt" };
            let cond = format!("%mm{}", target.0);
            let _ = writeln!(
                out,
                "  {cond} = icmp {cmp} i64 {}, {}",
                arg0(args),
                arg1(args)
            );
            // cond true -> first argument wins.
            let _ = writeln!(
                out,
                "  {target_str} = select i1 {cond}, i64 {}, i64 {}",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("sqrt", 1) | ("floor", 1) | ("ceil", 1) | ("round", 1)
            if arg0_ty == kyro_ir::ValueType::Float =>
        {
            let intrinsic = match callee {
                "sqrt" => "llvm.sqrt.f64",
                "floor" => "llvm.floor.f64",
                "round" => "llvm.round.f64",
                _ => "llvm.ceil.f64",
            };
            let _ = writeln!(
                out,
                "  {target_str} = call double @{intrinsic}(double {})",
                arg0(args)
            );
            return;
        }
        ("pow", 2) if arg0_ty == kyro_ir::ValueType::Float => {
            let _ = writeln!(
                out,
                "  {target_str} = call double @llvm.pow.f64(double {}, double {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("contains", 2) | ("index_of", 2)
            if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) =>
        {
            // Search an array for a value. Elements are stored widened to
            // i64 slots (Float as bits, Str as pointers); strings compare
            // by content, everything else by widened bits. The runtime
            // helper returns the first index or -1.
            let element_ty = function
                .value_types
                .get(args[1].0)
                .copied()
                .unwrap_or(kyro_ir::ValueType::Unit);
            let needle = match element_ty {
                kyro_ir::ValueType::Bool | kyro_ir::ValueType::Char => {
                    let wide = format!("%needlew{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {wide} = zext {} {} to i64",
                        type_name(element_ty),
                        value_reg(args[1])
                    );
                    wide
                }
                kyro_ir::ValueType::Str => {
                    let raw = format!("%needles{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {raw} = ptrtoint ptr {} to i64",
                        value_reg(args[1])
                    );
                    raw
                }
                kyro_ir::ValueType::Float => {
                    let bits = format!("%needlef{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {bits} = bitcast double {} to i64",
                        value_reg(args[1])
                    );
                    bits
                }
                _ => value_reg(args[1]),
            };
            let is_str = matches!(element_ty, kyro_ir::ValueType::Str);
            let needle_str: &str = if is_str { &value_reg(args[1]) } else { "null" };
            let found = format!("%arrfind{}", target.0);
            let _ = writeln!(
                out,
                "  {found} = call i64 @kyro_arr_index_of(ptr {}, i64 {}, i1 {}, ptr {})",
                arg0(args),
                needle,
                if is_str { 1 } else { 0 },
                needle_str
            );
            if callee == "contains" {
                let _ = writeln!(
                    out,
                    "  {target_str} = icmp ne i64 {found}, -1"
                );
            } else {
                let _ = writeln!(out, "  {target_str} = add i64 {found}, 0");
            }
            return;
        }
        ("len", 1) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(out, "  {target_str} = call i64 @kyro_len(ptr {})", arg0(args));
            return;
        }
        ("reverse", 1) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // A fresh array with the elements reversed; the input is
            // untouched. Raw i64 slots move as-is (no widening).
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_reverse(ptr {})",
                arg0(args)
            );
            return;
        }
        ("len", 1) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // Array objects are { i64 len, elems... }; the count is the
            // header slot.
            let lenp = format!("%arrlenp{}", target.0);
            let _ = writeln!(
                out,
                "  {lenp} = getelementptr inbounds i64, ptr {}, i64 0",
                arg0(args)
            );
            let _ = writeln!(out, "  {target_str} = load i64, ptr {lenp}");
            return;
        }
        ("upper", 1) | ("lower", 1) | ("trim", 1) | ("trim_start", 1) | ("trim_end", 1)
            if arg0_ty == kyro_ir::ValueType::Str =>
        {
            let helper = match callee {
                "upper" => "kyro_str_upper",
                "lower" => "kyro_str_lower",
                "trim_start" => "kyro_str_trim_start",
                "trim_end" => "kyro_str_trim_end",
                _ => "kyro_str_trim",
            };
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @{helper}(ptr {})",
                arg0(args)
            );
            return;
        }
        ("split", 2) if arg0_ty == kyro_ir::ValueType::Str => {
            // A fresh Array<Str> of the parts; element code 3 = Str.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_str_split(ptr {}, ptr {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("join", 2) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // Concatenate the string elements with `sep` between them.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_join(ptr {}, ptr {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("find", 2) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call i64 @kyro_str_find(ptr {}, ptr {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("substring", 3) if arg0_ty == kyro_ir::ValueType::Str => {
            // Fresh string s[start, start+count); bounds-checked (E0232).
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_str_substring(ptr {}, i64 {}, i64 {})",
                arg0(args),
                arg1(args),
                arg2(args).expect("substring has three arguments")
            );
            return;
        }
        ("repeat", 2) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_str_repeat(ptr {}, i64 {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("pad_left", 3) | ("pad_right", 3) if arg0_ty == kyro_ir::ValueType::Str => {
            // Cyclic fill justification; %right picks the side.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_str_pad(ptr {}, i64 {}, ptr {}, i1 {})",
                arg0(args),
                arg1(args),
                arg2(args).expect("pad has three arguments"),
                callee == "pad_right"
            );
            return;
        }
        ("sum", 1) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // Numeric accumulation: pick the helper by element code
            // (0 = Int, 1 = Float). Float sums come back as double,
            // which is exactly the register type.
            let is_float = matches!(arg0_ty, kyro_ir::ValueType::Array(1));
            let helper = if is_float { "kyro_arr_sum_float" } else { "kyro_arr_sum_int" };
            let _ = writeln!(
                out,
                "  {target_str} = call {} @{helper}(ptr {})",
                if is_float { "double" } else { "i64" },
                arg0(args)
            );
            return;
        }
        ("min", 1) | ("max", 1) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // Element fold: one helper per element type, direction flag
            // picks min vs max. Empty arrays panic (E0402), like the
            // evaluator.
            let is_float = matches!(arg0_ty, kyro_ir::ValueType::Array(1));
            let helper = if is_float {
                "kyro_arr_minmax_float"
            } else {
                "kyro_arr_minmax_int"
            };
            let _ = writeln!(
                out,
                "  {target_str} = call {} @{helper}(ptr {}, i1 {})",
                if is_float { "double" } else { "i64" },
                arg0(args),
                callee == "max"
            );
            return;
        }
        ("slice", 3) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // A fresh array of `count` elements from `start`; raw i64
            // slot moves. Out-of-bounds panics E0232, like the evaluator.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_slice(ptr {}, i64 {}, i64 {})",
                arg0(args),
                arg1(args),
                arg2(args).expect("slice has three arguments")
            );
            return;
        }
        ("insert", 3) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // A fresh array with `value` placed at `index`; elements at
            // and after the index shift right. Index len appends. The
            // value widens per element type, like the array helpers.
            let element_ty = function
                .value_types
                .get(args[2].0)
                .copied()
                .unwrap_or(kyro_ir::ValueType::Unit);
            let wide = match element_ty {
                kyro_ir::ValueType::Bool => {
                    let r = format!("%insw{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {r} = zext i1 {} to i64",
                        arg2(args).expect("insert has three arguments")
                    );
                    r
                }
                kyro_ir::ValueType::Char => {
                    let r = format!("%insw{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {r} = zext i8 {} to i64",
                        arg2(args).expect("insert has three arguments")
                    );
                    r
                }
                kyro_ir::ValueType::Str => {
                    let r = format!("%insw{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {r} = ptrtoint ptr {} to i64",
                        arg2(args).expect("insert has three arguments")
                    );
                    r
                }
                kyro_ir::ValueType::Float => {
                    let r = format!("%insw{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {r} = bitcast double {} to i64",
                        arg2(args).expect("insert has three arguments")
                    );
                    r
                }
                _ => arg2(args).expect("insert has three arguments"),
            };
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_insert(ptr {}, i64 {}, i64 {})",
                arg0(args),
                arg1(args),
                wide
            );
            return;
        }
        ("remove", 2) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // A fresh array with the element at `index` gone; later
            // elements shift left.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_remove(ptr {}, i64 {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("concat", 2) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // a's elements followed by b's, both inputs untouched.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_concat(ptr {}, ptr {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("sort", 1) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // Selection sort ascending into a fresh array; the input is
            // untouched. Element type picks the comparison helper.
            let helper = match arg0_ty {
                kyro_ir::ValueType::Array(1) => "kyro_arr_sort_float",
                kyro_ir::ValueType::Array(3) => "kyro_arr_sort_str",
                _ => "kyro_arr_sort_int",
            };
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @{helper}(ptr {})",
                arg0(args)
            );
            return;
        }
        ("first", 1) | ("last", 1) if matches!(arg0_ty, kyro_ir::ValueType::Array(_)) => {
            // The boundary element, widened on store and narrowed back
            // here. Empty arrays panic (E0402), like the evaluator.
            let element = function
                .value_types
                .get(target.0)
                .copied()
                .unwrap_or(kyro_ir::ValueType::Unit);
            // Narrowing cases (Bool/Char) call into a raw i64 register
            // first; Int/Float/Str call straight into the target register.
            match element {
                kyro_ir::ValueType::Bool | kyro_ir::ValueType::Char => {
                    let raw = format!("%arredge{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {raw} = call i64 @kyro_arr_edge_int(ptr {}, i1 {})",
                        arg0(args),
                        callee == "last"
                    );
                    if element == kyro_ir::ValueType::Bool {
                        let _ = writeln!(out, "  {target_str} = trunc i64 {raw} to i1");
                    } else {
                        let _ = writeln!(out, "  {target_str} = trunc i64 {raw} to i8");
                    }
                }
                _ => {
                    let (helper, ret) = match (arg0_ty, element) {
                        (kyro_ir::ValueType::Array(1), _) | (_, kyro_ir::ValueType::Float) => {
                            ("kyro_arr_edge_float", "double")
                        }
                        (_, kyro_ir::ValueType::Str) => ("kyro_arr_edge_str", "ptr"),
                        _ => ("kyro_arr_edge_int", "i64"),
                    };
                    let _ = writeln!(
                        out,
                        "  {target_str} = call {ret} @{helper}(ptr {}, i1 {})",
                        arg0(args),
                        callee == "last"
                    );
                }
            }
            return;
        }
        ("replace", 3) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_str_replace(ptr {}, ptr {}, ptr {})",
                arg0(args),
                arg1(args),
                arg2(args).expect("replace has three arguments")
            );
            return;
        }
        ("contains", 2) | ("starts_with", 2) | ("ends_with", 2)
            if arg0_ty == kyro_ir::ValueType::Str =>
        {
            let helper = match callee {
                "contains" => "kyro_str_contains",
                "starts_with" => "kyro_str_starts_with",
                _ => "kyro_str_ends_with",
            };
            let _ = writeln!(
                out,
                "  {target_str} = call i1 @{helper}(ptr {}, ptr {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("chr", 1) => {
            let _ = writeln!(out, "  {target_str} = trunc i64 {} to i8", arg0(args));
            return;
        }
        ("char_at", 2) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call i8 @kyro_str_char_at(ptr {}, i64 {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("code_at", 2) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call i64 @kyro_str_code_at(ptr {}, i64 {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("to_int", 1) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call i64 @kyro_str_to_int(ptr {})",
                arg0(args)
            );
            return;
        }
        ("to_float", 1) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call double @kyro_str_to_float(ptr {})",
                arg0(args)
            );
            return;
        }
        ("read_file", 1) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_file_read(ptr {})",
                arg0(args)
            );
            return;
        }
        ("write_file", 2) | ("append_file", 2)
            if arg0_ty == kyro_ir::ValueType::Str => {
            let helper = if callee == "write_file" {
                "kyro_file_write"
            } else {
                "kyro_file_append"
            };
            let _ = writeln!(
                out,
                "  {target_str} = call i1 @{helper}(ptr {}, ptr {})",
                arg0(args),
                arg1(args)
            );
            return;
        }
        ("file_exists", 1) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call i1 @kyro_file_exists(ptr {})",
                arg0(args)
            );
            return;
        }
        ("read_dir", 1) if arg0_ty == kyro_ir::ValueType::Str => {
            // Sorted Array<Str> of entry names (M38); the helper owns the
            // malloc'd name buffers.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_read_dir(ptr {})",
                arg0(args)
            );
            return;
        }
        ("env_get", 1) if arg0_ty == kyro_ir::ValueType::Str => {
            // getenv returns NULL for unset names; "" is the Kyro-visible
            // value, so the helper maps NULL to an empty buffer.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_env_get(ptr {})",
                arg0(args)
            );
            return;
        }
        ("remove_file", 1) if arg0_ty == kyro_ir::ValueType::Str => {
            let _ = writeln!(
                out,
                "  {target_str} = call i1 @kyro_remove_file(ptr {})",
                arg0(args)
            );
            return;
        }
        ("now_unix", 0) => {
            let _ = writeln!(out, "  {target_str} = call i64 @kyro_now_unix()");
            return;
        }
        ("now_ms", 0) => {
            let _ = writeln!(out, "  {target_str} = call i64 @kyro_now_ms()");
            return;
        }
        ("sleep_ms", 1) => {
            let _ = writeln!(
                out,
                "  call void @kyro_sleep_ms(i64 {})",
                arg0(args)
            );
            let _ = writeln!(out, "  {target_str} = xor i1 false, false");
            return;
        }
        // Array builtins go through the runtime helpers. All arrays share
        // one object layout { i64 len, [0 x i64] elems (grows) } with 8-byte
        // elements; the element code lives in the IR's type info only.
        ("__arr_new", n) => {
            // Build via kyro_arr_new(len) then store each element.
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_new(i64 {})",
                n
            );
            for (index, arg) in args.iter().enumerate() {
                let slot = format!("%slot{}.{}", target.0, index);
                let _ = writeln!(
                    out,
                    "  {slot} = getelementptr inbounds i64, ptr {target_str}, i64 {}",
                    index + 1 // element 0 is the length
                );
                let value_ty = function
                    .value_types
                    .get(arg.0)
                    .copied()
                    .unwrap_or(kyro_ir::ValueType::Unit);
                let value = match value_ty {
                    kyro_ir::ValueType::Char => {
                        let wide = format!("%ch{}.{}", target.0, index);
                        let _ = writeln!(out, "  {wide} = zext i8 {} to i64", value_reg(*arg));
                        wide
                    }
                    kyro_ir::ValueType::Bool => {
                        let wide = format!("%bl{}.{}", target.0, index);
                        let _ = writeln!(out, "  {wide} = zext i1 {} to i64", value_reg(*arg));
                        wide
                    }
                    kyro_ir::ValueType::Str => {
                        // A Str element is a ptr; slot width is i64.
                        let raw = format!("%st{}.{}", target.0, index);
                        let _ = writeln!(
                            out,
                            "  {raw} = ptrtoint ptr {} to i64",
                            value_reg(*arg)
                        );
                        raw
                    }
                    kyro_ir::ValueType::Float => {
                        // Slots are i64; a Float travels as its bit pattern.
                        let bits = format!("%fb{}.{}", target.0, index);
                        let _ = writeln!(
                            out,
                            "  {bits} = bitcast double {} to i64",
                            value_reg(*arg)
                        );
                        bits
                    }
                    _ => value_reg(*arg),
                };
                let _ = writeln!(out, "  store i64 {}, ptr {}", value, slot);
            }
            return;
        }
        ("__arr_get", 2) => {
            // kyro_arr_get panics with E0232 on out-of-bounds; returns the
            // element as i64 (Bool/Char were widened on store).
            let raw = format!("%arrget{}", target.0);
            let _ = writeln!(
                out,
                "  {raw} = call i64 @kyro_arr_get(ptr {}, i64 {})",
                arg0(args),
                arg1(args)
            );
            // Narrow back to the element width when needed.
            let element_ty = function
                .value_types
                .get(target.0)
                .copied()
                .unwrap_or(kyro_ir::ValueType::Unit);
            match element_ty {
                kyro_ir::ValueType::Bool => {
                    let _ = writeln!(out, "  {target_str} = trunc i64 {raw} to i1");
                }
                kyro_ir::ValueType::Char => {
                    let _ = writeln!(out, "  {target_str} = trunc i64 {raw} to i8");
                }
                kyro_ir::ValueType::Str => {
                    let _ = writeln!(
                        out,
                        "  {target_str} = inttoptr i64 {raw} to ptr"
                    );
                }
                kyro_ir::ValueType::Float => {
                    let _ = writeln!(
                        out,
                        "  {target_str} = bitcast i64 {raw} to double"
                    );
                }
                _ => {
                    let _ = writeln!(out, "  {target_str} = add i64 {raw}, 0");
                }
            }
            return;
        }
        ("push", 2) => {
            // The element argument arrives narrowed (i1/i8); widen to the
            // runtime's i64 element slot width.
            let arg_ty = function
                .value_types
                .get(args[1].0)
                .copied()
                .unwrap_or(kyro_ir::ValueType::Unit);
            let value = match arg_ty {
                kyro_ir::ValueType::Bool | kyro_ir::ValueType::Char => {
                    let wide = format!("%pushw{}", target.0);
                    let _ = writeln!(out, "  {wide} = zext {} {} to i64", type_name(arg_ty), value_reg(args[1]));
                    wide
                }
                kyro_ir::ValueType::Str => {
                    let raw = format!("%pushs{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {raw} = ptrtoint ptr {} to i64",
                        value_reg(args[1])
                    );
                    raw
                }
                kyro_ir::ValueType::Float => {
                    let bits = format!("%pushf{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {bits} = bitcast double {} to i64",
                        value_reg(args[1])
                    );
                    bits
                }
                _ => value_reg(args[1]),
            };
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_push(ptr {}, i64 {})",
                arg0(args),
                value
            );
            return;
        }
        ("set", 3) => {
            let arg_ty = function
                .value_types
                .get(args[2].0)
                .copied()
                .unwrap_or(kyro_ir::ValueType::Unit);
            let value = match arg_ty {
                kyro_ir::ValueType::Bool | kyro_ir::ValueType::Char => {
                    let wide = format!("%setw{}", target.0);
                    let _ = writeln!(out, "  {wide} = zext {} {} to i64", type_name(arg_ty), value_reg(args[2]));
                    wide
                }
                kyro_ir::ValueType::Str => {
                    let raw = format!("%sets{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {raw} = ptrtoint ptr {} to i64",
                        value_reg(args[2])
                    );
                    raw
                }
                kyro_ir::ValueType::Float => {
                    let bits = format!("%setf{}", target.0);
                    let _ = writeln!(
                        out,
                        "  {bits} = bitcast double {} to i64",
                        value_reg(args[2])
                    );
                    bits
                }
                _ => value_reg(args[2]),
            };
            let _ = writeln!(
                out,
                "  {target_str} = call ptr @kyro_arr_set(ptr {}, i64 {}, i64 {})",
                arg0(args),
                arg1(args),
                value
            );
            return;
        }
        _ => {}
    }

    // User function call. A multi-target call receives a struct return
    // value: call into an aggregate register, then extract one value per
    // field target.
    if targets.len() > 1 {
        // The aggregate type comes from the callee's declared returns; the
        // module is validated, so every function of that name shares it.
        let field_tys: Vec<kyro_ir::ValueType> = targets
            .iter()
            .map(|t| {
                function
                    .value_types
                    .get(t.0)
                    .copied()
                    .unwrap_or(kyro_ir::ValueType::Unit)
            })
            .collect();
        let agg_ty = format!(
            "{{ {} }}",
            field_tys
                .iter()
                .map(|ty| type_name(*ty))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let args_text: Vec<String> = args
            .iter()
            .map(|arg| {
                let ty = function
                    .value_types
                    .get(arg.0)
                    .copied()
                    .unwrap_or(kyro_ir::ValueType::Unit);
                format!("{} {}", type_name(ty), value_reg(*arg))
            })
            .collect();
        let agg_reg = format!("%callagg{}", target.0);
        let symbol = if extern_names.iter().any(|name| name == callee) {
            callee.to_string()
        } else {
            format!("kyro_{callee}")
        };
        let _ = writeln!(
            out,
            "  {agg_reg} = call {agg_ty} @{symbol}({})",
            args_text.join(", ")
        );
        for (index, target) in targets.iter().enumerate() {
            let _ = writeln!(
                out,
                "  {} = extractvalue {} {}, {index}",
                value_reg(*target),
                agg_ty,
                agg_reg
            );
        }
        return;
    }

    let function_ty = function
        .value_types
        .get(target.0)
        .copied()
        .unwrap_or(kyro_ir::ValueType::Unit);
    let args_text: Vec<String> = args
        .iter()
        .map(|arg| {
            let ty = function
                .value_types
                .get(arg.0)
                .copied()
                .unwrap_or(kyro_ir::ValueType::Unit);
            format!("{} {}", type_name(ty), value_reg(*arg))
        })
        .collect();
    let symbol = if extern_names.iter().any(|name| name == callee) {
        callee.to_string()
    } else {
        format!("kyro_{callee}")
    };
    // An extern that returns a Str hands back a borrowed, host-owned
    // NUL-terminated pointer; copy it immediately so Kyro owns the
    // bytes (the borrow lives only for this call).
    if extern_names.iter().any(|name| name == callee) && function_ty == kyro_ir::ValueType::Str {
        let raw = format!("%rawstr{}", target.0);
        let _ = writeln!(
            out,
            "  {raw} = call ptr @{}({})",
            symbol,
            args_text.join(", ")
        );
        let _ = writeln!(out, "  {target_str} = call ptr @kyro_str_copy(ptr {raw})");
        return;
    }
    // Lowering-internal: bind a static literal into owned memory (the
    // interpreter/evaluator treat this as a no-op).
    if callee == "str_copy" {
        let _ = writeln!(
            out,
            "  {target_str} = call ptr @kyro_str_copy(ptr {})",
            arg0(args)
        );
        return;
    }
    // Lowering-internal: a unique array-table handle (shallow copy — the
    // element buffers are shared bump-arena data).
    if callee == "arr_copy" {
        let _ = writeln!(
            out,
            "  {target_str} = call ptr @kyro_arr_copy(ptr {})",
            arg0(args)
        );
        return;
    }
    let ret = type_name(function_ty);
    let _ = writeln!(
        out,
        "  {} = call {} @{}({})",
        target_str,
        ret,
        symbol,
        args_text.join(", ")
    );
}
