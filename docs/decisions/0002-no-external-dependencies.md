# ADR-0002: No external dependencies for the foundation

- Status: accepted
- Date: 2026-12-20

## Context

The foundation needs a lexer, parser, diagnostics renderer, and argument
parser. Crates such as `logos`, `codespan-reporting`, and `clap` exist and are
well maintained.

## Decision

Milestone 1 uses **no external crates** outside the Rust standard library.
Workspace crates depend only on each other.

## Rationale

- The hand-written versions are small: a single-pass lexer, a recursive
  descent + Pratt parser, a ~60-line diagnostic renderer, and a `match` over
  `std::env::args`.
- Zero dependencies means offline builds, fast compiles, no supply-chain
  surface, and full control over diagnostic format and error recovery, which
  are core language UX rather than plumbing.
- Dependency versions cannot drift while the language is unstable.

## When to revisit

- Error recovery or incremental parsing grows beyond what hand-written code
  can maintain cleanly.
- CLI grows commands and flags that `std::env::args` handling makes error
  prone (for example a full package manager).
- LLVM bindings are introduced (covered separately by ADR-0001).

Any addition requires a new ADR naming the crate, the alternative, and why
the standard library is insufficient.
