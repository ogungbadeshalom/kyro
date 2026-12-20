# Project Status

Last updated: 2026-12-20

## Current milestone

**Milestone 3 — Kyro IR (Phase 5): complete.**
Next: Milestone 4 — LLVM backend. Blocked on installing LLVM; not started.

## Completed features

- Rust workspace with eight crates: `kyro-diagnostics`, `kyro-lexer`,  `kyro-ast`, `kyro-parser`, `kyro-semantics`, `kyro-interpreter`, `kyro-ir`,
  `kyro-cli`.
- Lexer: keywords, reserved keywords, identifiers, `Int`/`Float`/`String`/
  `Char` literals with escapes, operators, punctuation, newline tokens, line
  comments, spans, and lexical diagnostics (E0100–E0106).
- Parser: functions with parameters and return types, `let`/`var` with
  optional annotations, assignment, `return`, `if`/`else if`/`else`, `while`,
  `break`, `continue`, calls, grouping, unary and binary operators with
  precedence, newline handling, and brace-aware error recovery (E0200–E0203).
- Diagnostics: coded errors with file:line:column, source line, caret span,
  and `help:` lines; rendered by the CLI.
- Static semantics (`kyro-semantics`): name resolution with block scoping and
  shadowing, duplicate function/parameter detection, `print` redefinition
  rejection, type resolution and checking of annotations, operands,
  conditions, arguments, and return values, return-path analysis for
  non-`Unit` functions, `main` signature validation, arity checks, and
  immutable-assignment detection (E0001, E0300–E0303, E0400, E0403–E0406,
  E0500). `break`/`continue` outside a loop are rejected with `E0202`.
- Interpreter: `Int` (i64, checked), `Float` (f64), `Bool`, `String`, `Char`,
  `Unit`; scopes and shadowing; immutability; recursion; `print`;
  `break`/`continue` in `while` loops; runtime checks kept as defensive
  post-conditions (E0401, E0402, E0600). Its value arithmetic
  (`apply_binary`/`apply_unary`, `Value`, `ValueType`) is shared with the IR
  evaluator so both execution paths compute identically.
- Kyro IR (`kyro-ir`): typed SSA-like IR with `ValueId`/`SlotId`/`BlockId`,
  constants, named typed slots, instructions (Const, Load, Store, Binary,
  Unary, Call), terminators (Return, Jump, Branch), and a
  `FunctionBuilder`/`lower()` front door. Short-circuit `&&`/`||` lower to
  branches so the right operand is only evaluated when needed; blocks whose
  `if` arms all return get no unreachable merge. `break`/`continue` lower to
  jumps to the loop's end/condition blocks via a loop stack.
- IR validator: proves every slot/value/parameter is typed, every block has
  a terminator, jumps target existing blocks, operands match operator rules,
  calls match signatures, and return types match declarations (E0700–E0711).
  Runs on every lowered module in tests.
- IR evaluator: a temporary test oracle that executes IR and mirrors the AST
  interpreter (32 MiB thread, depth cap 512, same error codes). It will be
  replaced by native code generation in Milestone 4 — not a supported
  execution path.
- IR debug dumper: `cargo run -p kyro-ir --example dump -- <example>` prints
  slots, blocks, instructions, and terminators for an example program.
- CLI: `kyro run`, `kyro check` (lex + parse + static semantics), `kyro new`,
  `kyro version`, `kyro help`. `build`, `test`, `fmt`, `clean` print "not
  implemented yet" and exit 2. Execution still goes through the AST
  interpreter; the IR is a validated artifact proven faithful by tests.
- Examples: `hello_world`, `variables`, `functions`, `control_flow`, each run
  by a CLI integration test.
- Documentation: language spec, grammar, type system, memory model research,
  compiler architecture, optimization strategy, runtime design, roadmap, four
  ADRs.

## In-progress features

None. Milestone 3 is closed.

## Not implemented

- LLVM backend, optimizer, native executables (`kyro build`).
- Memory model enforcement, references, heap/arena allocation.
- `for ... in`, `loop`, structs, enums, pattern
  matching, arrays, tuples, slices, modules, generics, traits, closures,
  methods, block comments.
- Standard library, concurrency, FFI, package manager, formatter, test
  runner, LSP, benchmarks.
- Profiles (`debug`, `release`, `release-lto`, `size`, `pgo`).

## Test results

`cargo test --workspace` — **151 passed, 0 failed** (2026-12-20, Windows
x86-64, Rust 1.100.0):

| Crate | Tests |
|-------|-------|
| kyro-diagnostics | 5 |
| kyro-lexer | 18 |
| kyro-parser | 21 |
| kyro-semantics | 36 |
| kyro-interpreter | 33 |
| kyro-ir (faithfulness + validator) | 23 |
| kyro-cli (integration) | 15 |

## Performance measurements

None. There is no native code generator yet, and interpreter timings would
not say anything about Kyro's planned performance. Benchmarks begin in
Milestone 5.

## Known limitations

- Integer overflow (`E0402`), integer division by zero (`E0401`), and the
  call-depth limit (`E0600`) are runtime errors; everything else is caught
  statically.
- Call depth is capped at 512 frames; both execution paths run on a 32 MiB
  thread stack.
- Interpreted execution only; no native output. The IR evaluator is a test
  oracle, not a supported execution path.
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
  LLVM. The static checker (Milestone 2) supersedes its runtime checks as
  the primary enforcement point; the interpreter keeps them as defensive
  post-conditions.

## Next tasks

1. Milestone 4: LLVM backend (blocked on installing LLVM; strategy in
   ADR-0001). When unblocked: generate LLVM IR from `kyro-ir`, verify with
   the same faithfulness tests, wire `kyro build`.
2. Until then: candidate non-backend tasks are `for ... in`/`loop` (needs a
   range/iterator design), or starting the standard library design.
