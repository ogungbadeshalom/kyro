# Kyro Optimization Strategy

Status: profiles are implemented (milestone 5); no Kyro-side optimization
passes exist yet — LLVM does the optimizing. Performance numbers come from
the benchmark harness (below); nothing else in this document is a
performance claim.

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

Implemented (milestone 5), mapped onto the clang driver:

| Profile | Intent | Settings |
|---------|--------|----------|
| `debug` | Fast compilation, debuggable | `-O0` (the default `kyro build`) |
| `release` | Production speed | `-O2` (`--release` is an alias) |
| `release-lto` | Cross-module speed | `-O2 -flto`, linked with `lld-link` (the MSVC linker cannot consume LTO bitcode objects; lld-link links the dynamic CRT by default) |
| `size` | Small binaries | `-Oz` |
| `pgo` | Profile-guided | deferred: needs a two-phase instrument/run/recompile driver; worth adding when real programs exist to profile |

Profiles change code generation only. Language semantics (including `Int`
overflow trapping) do not change between profiles.

## Benchmarking (implemented, milestone 5)

`cargo run -p kyro-codegen-llvm --example bench --release` runs four fixed
suites (arith-loop, fib-recursion, branching, structs) through the AST
interpreter and all four native profiles. Methodology: sources are fixed in
the harness so results are comparable across commits; each configuration
runs 5 times and the median is reported; the interpreter and native paths
run identical algorithms; OS, architecture, and clang version are printed
with the results. `shortcut: wall-clock Instant timings, median of 5 runs,
no warm-up or variance statistics; indicative numbers only.` Broader suites
(strings, collections, concurrency, startup) and competitor comparisons are
deferred until the standard library exists.
