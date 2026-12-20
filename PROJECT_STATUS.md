# Project Status

Last updated: 2026-12-20

## Current milestone

**Milestone 2 — Static type checking (Phases 1–4): complete.**
Next: Milestone 3 — Kyro IR (`kyro-ir`).

## Completed features

- Rust workspace with seven crates: `kyro-diagnostics`, `kyro-lexer`,
  `kyro-ast`, `kyro-parser`, `kyro-semantics`, `kyro-interpreter`,
  `kyro-cli`.
- Lexer: keywords, reserved keywords, identifiers, `Int`/`Float`/`String`/
  `Char` literals with escapes, operators, punctuation, newline tokens, line
  comments, spans, and lexical diagnostics (E0100–E0106).
- Parser: functions with parameters and return types, `let`/`var` with
  optional annotations, assignment, `return`, `if`/`else if`/`else`, `while`,
  calls, grouping, unary and binary operators with precedence, newline
  handling, and brace-aware error recovery (E0200–E0203).
- Diagnostics: coded errors with file:line:column, source line, caret span,
  and `help:` lines; rendered by the CLI.
- Static semantics (`kyro-semantics`): name resolution with block scoping and
  shadowing, duplicate function/parameter detection, `print` redefinition
  rejection, type resolution and checking of annotations, operands,
  conditions, arguments, and return values, return-path analysis for
  non-`Unit` functions, `main` signature validation, arity checks, and
  immutable-assignment detection (E0001, E0300–E0303, E0400, E0403–E0406,
  E0500).
- Interpreter: `Int` (i64, checked), `Float` (f64), `Bool`, `String`, `Char`,
  `Unit`; scopes and shadowing; immutability; recursion; `print`; runtime
  checks kept as defensive post-conditions (E0401, E0402, E0600).
- CLI: `kyro run`, `kyro check` (lex + parse + static semantics), `kyro new`,
  `kyro version`, `kyro help`. `build`, `test`, `fmt`, `clean` print "not
  implemented yet" and exit 2.
- Examples: `hello_world`, `variables`, `functions`, `control_flow`, each run
  by a CLI integration test.
- Documentation: language spec, grammar, type system, memory model research,
  compiler architecture, optimization strategy, runtime design, roadmap, four
  ADRs.

## In-progress features

None. Milestone 2 is closed.

## Not implemented

- Kyro IR, optimizer, LLVM backend, native executables (`kyro build`).
- Memory model enforcement, references, heap/arena allocation.
- `for ... in`, `break`, `continue`, `loop`, structs, enums, pattern
  matching, arrays, tuples, slices, modules, generics, traits, closures,
  methods, block comments.
- Standard library, concurrency, FFI, package manager, formatter, test
  runner, LSP, benchmarks.
- Profiles (`debug`, `release`, `release-lto`, `size`, `pgo`).

## Test results

`cargo test --workspace` — **122 passed, 0 failed** (2026-12-20, Windows
x86-64, Rust 1.100.0):

| Crate | Tests |
|-------|-------|
| kyro-diagnostics | 5 |
| kyro-lexer | 18 |
| kyro-parser | 19 |
| kyro-semantics | 34 |
| kyro-interpreter | 31 |
| kyro-cli (integration) | 15 |

## Performance measurements

None. There is no native code generator yet, and interpreter timings would
not say anything about Kyro's planned performance. Benchmarks begin in
Milestone 5.

## Known limitations

- Integer overflow (`E0402`), integer division by zero (`E0401`), and the
  call-depth limit (`E0600`) are runtime errors; everything else is caught
  statically.
- Interpreter call depth is capped at 512 frames and runs on a 32 MiB
  thread stack.
- Interpreted execution only; no native output.
- `print` output written before a runtime error is kept.
- Floats print in shortest round-trip form, so `1.0` prints as `1`.
- Identifiers are ASCII; string and character literals accept Unicode.
- No block comments.
- LLVM is not installed on the development machine; the backend strategy is
  recorded in ADR-0001 but nothing is built against LLVM yet.

## Architecture decisions

- ADR-0001: LLVM via `inkwell`, deferred until Milestone 4.
- ADR-0002: no external dependencies for the foundation.
- ADR-0003: `Int` = i64, overflow panics in every profile, no implicit
  conversions.
- ADR-0004: interpreter validates the front end before static checking and
  LLVM. The static checker (Milestone 2) now supersedes its runtime checks
  as the primary enforcement point; the interpreter keeps them as defensive
  post-conditions.

## Next tasks

1. Create `kyro-ir`: functions, basic blocks, typed instructions,
   terminators, and an IR validator with its own tests.
2. Lower the checked AST into Kyro IR; run the validator on every lowering.
3. Add an interpreter or evaluator over Kyro IR to prove the lowering is
   faithful (compare outputs against the AST interpreter on the examples).
4. Then Milestone 4: LLVM backend (blocked on installing LLVM).
