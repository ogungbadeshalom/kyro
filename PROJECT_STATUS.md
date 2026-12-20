# Project Status

Last updated: 2026-12-20

## Current milestone

**Milestone 1 — Language foundation (Phases 0–3): complete.**
Next: Milestone 2 — static type checking (`kyro-semantics`).

## Completed features

- Rust workspace with six crates: `kyro-diagnostics`, `kyro-lexer`,
  `kyro-ast`, `kyro-parser`, `kyro-interpreter`, `kyro-cli`.
- Lexer: keywords, reserved keywords, identifiers, `Int`/`Float`/`String`/
  `Char` literals with escapes, operators, punctuation, newline tokens, line
  comments, spans, and lexical diagnostics (E0100–E0106).
- Parser: functions with parameters and return types, `let`/`var` with
  optional annotations, assignment, `return`, `if`/`else if`/`else`, `while`,
  calls, grouping, unary and binary operators with precedence, newline
  handling, and brace-aware error recovery (E0200–E0203).
- Diagnostics: coded errors with file:line:column, source line, caret span,
  and `help:` lines; rendered by the CLI.
- Interpreter: `Int` (i64, checked), `Float` (f64), `Bool`, `String`, `Char`,
  `Unit`; scopes and shadowing; immutability; recursion; `print`; runtime
  checks for undefined names, arity, types, overflow, division by zero,
  return types, duplicate definitions, `main` signature, and call depth.
- CLI: `kyro run`, `kyro check` (lex + parse only), `kyro new`, `kyro
  version`, `kyro help`. `build`, `test`, `fmt`, `clean` print "not
  implemented yet" and exit 2.
- Examples: `hello_world`, `variables`, `functions`, `control_flow`, each run
  by a CLI integration test.
- Documentation: language spec, grammar, type system, memory model research,
  compiler architecture, optimization strategy, runtime design, roadmap, four
  ADRs.

## In-progress features

None. Milestone 1 is closed.

## Not implemented

- Static name resolution and type checking (`kyro check` does not catch
  semantic errors yet).
- Kyro IR, optimizer, LLVM backend, native executables (`kyro build`).
- Memory model enforcement, references, heap/arena allocation.
- `for ... in`, `break`, `continue`, `loop`, structs, enums, pattern
  matching, arrays, tuples, slices, modules, generics, traits, closures,
  methods, block comments.
- Standard library, concurrency, FFI, package manager, formatter, test
  runner, LSP, benchmarks.
- Profiles (`debug`, `release`, `release-lto`, `size`, `pgo`).

## Test results

`cargo test --workspace` — **86 passed, 0 failed** (2026-12-20, Windows
x86-64, Rust 1.100.0):

| Crate | Tests |
|-------|-------|
| kyro-diagnostics | 5 |
| kyro-lexer | 18 |
| kyro-parser | 19 |
| kyro-interpreter | 31 |
| kyro-cli (integration) | 13 |

## Performance measurements

None. There is no native code generator yet, and interpreter timings would
not say anything about Kyro's planned performance. Benchmarks begin in
Milestone 5.

## Known limitations

- Semantic errors are runtime errors; `kyro check` only reports lexical and
  syntax errors.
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
  LLVM.

## Next tasks

1. Create `kyro-semantics`: symbol tables, scope resolution, duplicate
   detection, expression typing, static arity and return-path checks.
2. Wire it into `kyro run` and `kyro check`; turn E0001/E0300/E0301/E040x/
   E0500 into compile-time diagnostics.
3. Add a negative test for every semantic rule; mark the interpreter's
   checks as post-conditions or remove what became unreachable.
4. Then Milestone 3: `kyro-ir` with validation.
