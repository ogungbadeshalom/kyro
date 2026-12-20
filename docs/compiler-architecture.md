# Kyro Compiler Architecture

## Pipeline

```text
source (.kyro)
  -> kyro-lexer        tokens + lexical diagnostics
  -> kyro-parser       AST + syntax diagnostics          (uses kyro-ast)
  -> kyro-semantics    name resolution + type checking   [milestone 2]
  -> kyro-ir           typed, validated Kyro IR          [milestone 3]
  -> kyro-optimizer    target-independent passes         [milestone 4+]
  -> kyro-codegen-llvm LLVM IR -> object file            [milestone 4]
  -> system linker     native executable
```

Milestone 1 implements the first two stages plus a temporary interpreter:

```text
source -> lexer -> parser -> kyro-interpreter (tree-walking)
```

## Crates and responsibilities

| Crate | Responsibility | Depends on |
|-------|----------------|------------|
| `kyro-diagnostics` | `Span`, `Diagnostic`, line/column mapping, text rendering | — |
| `kyro-lexer` | tokens, literal decoding, lexical diagnostics | diagnostics |
| `kyro-ast` | untyped syntax tree with spans | diagnostics |
| `kyro-parser` | recursive-descent statements, Pratt expressions, error recovery | ast, diagnostics, lexer |
| `kyro-interpreter` | temporary executable semantics | ast, diagnostics |
| `kyro-cli` | `kyro run / check / new / version` | all of the above |

Planned crates (not created until they have a defined responsibility):
`kyro-semantics`, `kyro-ir`, `kyro-optimizer`, `kyro-codegen-llvm`,
`kyro-runtime`.

## Design rules

- **Semantics do not depend on LLVM.** The AST, semantics, and Kyro IR must be
  expressible without naming LLVM concepts. The backend is one consumer of
  Kyro IR behind a trait boundary.
- **No invalid program reaches a later stage.** Each stage returns
  diagnostics; the driver stops at the first stage that reports errors.
- **Diagnostics are data, not printing.** Crates return `Diagnostic` values;
  only `kyro-cli` renders and prints them. Every diagnostic carries a stable
  code and a source span whenever one exists.
- **Spans everywhere.** Every AST node knows its source range so semantic
  errors can point at the offending expression, not just the line.
- **Zero external dependencies so far.** See
  `docs/decisions/0002-no-external-dependencies.md`.

## Front-end driver

`kyro-cli::frontend`:

1. `kyro_lexer::lex(source)` — if any diagnostic, render them and stop.
2. `kyro_parser::parse(&tokens)` — if any diagnostic, render them and stop.
3. Hand the `Program` to the next stage (`kyro run`: interpreter).

`kyro check` stops after step 2. Because there is no semantic stage yet,
`check` does **not** catch undefined variables, type errors, bad arity, or
missing `main`; those surface when `kyro run` executes the relevant code. This
closes when `kyro-semantics` lands.

## Error recovery

- The parser synchronises at the next newline, skipping balanced `{ ... }`
  groups so an unimplemented-looking construct such as `for ... { ... }` does
  not leave stray braces behind.
- At top level it skips to the next `fn`.
- Every recovery loop has a progress guarantee (if nothing was consumed, the
  parser consumes one token), so malformed input always terminates.

## Interpreter status

The tree-walking interpreter exists to validate the front end and language
semantics before native code generation. It is not a long-term component and
will not be optimized. It runs on a dedicated thread with a 32 MiB stack and
caps call depth at 512 frames so runaway recursion produces a diagnostic
(`E0600`) rather than a host crash.

## Testing strategy

- Unit tests live with each crate: lexer token/error cases, parser shape and
  recovery, diagnostics rendering, interpreter semantics and every runtime
  error code.
- `crates/kyro-cli/tests/cli.rs` drives the real binary end to end: every
  example, diagnostic formatting, exit codes, `new`, `version`, and
  unimplemented verbs.
- Cross-platform CI, IR validation tests, and native-code tests arrive with
  the stages they test.
