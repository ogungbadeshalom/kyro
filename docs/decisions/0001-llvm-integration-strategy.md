# ADR-0001: LLVM integration strategy

- Status: accepted (deferred until milestone 4)
- Date: 2026-12-20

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
