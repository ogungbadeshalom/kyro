# ADR-0001: LLVM integration strategy

- Status: accepted (amended in Milestone 4)
- Date: 2026-12-20
- Amendment: 2026-12-20 — see [Amendment](#amendment) below.

## Context

Kyro targets native machine code through LLVM, with the backend isolated from
Kyro semantics. The development machine (Windows, x86-64) has Rust 1.100,
MSVC BuildTools 2022 (`link.exe`), and `rust-lld`, but **no LLVM development
installation**: no `llvm-config`, no `clang`, no `C:\Program Files\LLVM`.

## Decision

Use the **`inkwell`** crate (checked against crates.io on 2026-12-20:
version 0.11.0) over `llvm-sys`, pinned to one LLVM major version chosen when
LLVM is installed. `inkwell` 0.11.0 exposes per-LLVM-version features for
`llvm-sys` 120 through 231, i.e. LLVM 12–23.

- The LLVM version is pinned in `Cargo.toml` and documented here once chosen.
- `LLVM_SYS_<major>_PREFIX` will point at the installed LLVM.
- The exact LLVM version is **not** chosen now because it cannot be built or
  tested on this machine yet; pinning an untested version would be a guess.
- All `inkwell` use stays inside `kyro-codegen-llvm` behind a backend
  interface; no crate outside it may depend on `inkwell` or `llvm-sys`.

## Alternatives considered

1. **Raw `llvm-sys`.** Maximum control, but the entire IR-building surface is
   `unsafe`; no benefit for our use.
2. **Emit textual `.ll` and invoke `clang`/`llc`.** Simple dependency story,
   but requires an external toolchain at run time, gives weaker diagnostics,
   and complicates optimization-pipeline control.
3. **Write our own code generator.** Out of scope; LLVM is a fixed project
   decision and reinventing it would not serve the performance goal.

## Consequences

- Milestone 4 begins with installing LLVM (developer machine and CI) and
  recording the version in a follow-up ADR or an amendment here.
- Until then, the language is validated with the interpreter.
- `kyro-codegen-llvm` does not exist yet, so no build depends on LLVM.

## Amendment (Milestone 4)

**The `inkwell`/`llvm-sys` plan was abandoned; the backend emits textual
LLVM IR and drives `clang`.**

LLVM 17.0.6 was installed from the official release
(`LLVM-17.0.6-win64.exe` to `C:\Program Files\LLVM`). The Windows installer
ships only the LLVM-C shared library (`LLVM-C.dll`, `LLVM-C.lib`) plus
libclang/LTO/Remarks import libraries — it contains **no static C++ LLVM
libraries** (`LLVMCore.lib`, `LLVMSupport.lib`, …) and no `llvm-config.exe`.
`llvm-sys` links against those C++ libraries, so it cannot build against
this installation. A probe with `llvm-sys` 170.4.1 and
`LLVM_SYS_170_PREFIX=C:\Program Files\LLVM` failed with "No suitable version
of LLVM was found system-wide". Building LLVM from source to obtain the
static libraries was rejected as hours of unattended build time for one
machine.

The alternative rejected in the original decision — **emitting textual
`.ll` and invoking `clang`** — became the right choice once `clang` itself
was installed: the dependency story is one installed LLVM release, codegen
is a plain string-emitting Rust crate with no `unsafe`, and optimization
control still exists through `clang` flags (`-O0`/`-O2`/`-flto`).

What this means in practice:

- `kyro-codegen-llvm` depends on no LLVM crates. It lowers validated Kyro IR
  to LLVM IR text and shells out to `clang` to compile and link
  (`-Wl,/MD` so `printf` resolves against the dynamic CRT on MSVC).
- LLVM 17.0.6 is pinned (installed at `C:\Program Files\LLVM`; `clang` on
  `PATH` also works). `kyro build` reports E0800/E0801 if the toolchain is
  missing or fails.
- If a future milestone needs in-process LLVM (faster builds, pass
  pipelines, JIT), revisit `inkwell` against an LLVM installation that
  includes static libraries or a working `llvm-config`.
