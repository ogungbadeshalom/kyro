# Kyro Optimization Strategy

Status: planning only. No optimization passes exist yet and there are **no
performance measurements**. Nothing in this document is a performance claim.

## Division of labour: Kyro IR vs LLVM

The rule of thumb: **Kyro IR preserves and exposes information; LLVM does the
heavy lifting on low-level code.** We do not re-implement passes LLVM already
does well.

### Belongs in Kyro IR (before LLVM)

| Concern | Why not leave it to LLVM |
|---------|--------------------------|
| Semantic checks and constants (`Int` overflow trapping, no implicit casts) | Must be visible before lowering; LLVM does not know Kyro's rules |
| Monomorphization and devirtualization | Needs type information that is erased by lowering |
| Escape analysis / allocation removal for stack-allocatable values | Needs ownership and lifetime facts from the type system |
| Bounds-check elimination justified by loops and slices | Needs high-level loop and indexing facts |
| Inlining decisions that unlock the above | Cheap at typed-IR level; avoids duplicating work |
| Deterministic debug info mapping | Source spans are already on every node |

### Delegated to LLVM

Constant folding, algebraic simplification, GVN/CSE, LICM, loop rotation,
loop vectorization, SLP vectorization, tail-call and dead-argument
elimination, dead-code elimination, instruction selection (including SIMD
ISAs), register allocation, scheduling, LTO, and PGO instrumentation.

### Excluded for now

- Custom register allocation or instruction selection.
- Profile-guided optimization passes in Kyro itself (LLVM PGO will be wired
  through the build driver first).
- Any optimization that changes observable semantics (for example, removing
  overflow checks in release without an explicit language decision).

## Compilation profiles

Defined now, implemented with the LLVM backend (milestone 4/5).

| Profile | Intent | Planned settings |
|---------|--------|------------------|
| `debug` | Fast compilation, debuggable | opt-level 0, debug info on, overflow traps on (always) |
| `release` | Production speed | opt-level 3, debug info off, inlining on |
| `release-lto` | Cross-module speed | opt-level 3 + LTO, single codegen unit |
| `size` | Small binaries | opt-level "s"/"z", `panic=abort`, dead-code stripping |
| `pgo` | Profile-guided | `release` + LLVM PGO profile from representative runs |

Profiles change code generation only. Language semantics (including `Int`
overflow trapping in milestone 1's model) do not change between profiles.

## Benchmarking (milestone 5)

Benchmarks will be added only when native executables exist, because an
interpreter number says nothing about compiled performance. Planned suites:
arithmetic, memory, strings, collections, concurrency, startup. Methodology,
compiler versions, flags, hardware, and competitor versions (Rust, C++, Zig,
Go where relevant) will be published alongside results. Benchmarks must use
equivalent algorithms and optimization settings; we do not tune competitor
flags down or our own flags up to flatter Kyro.
