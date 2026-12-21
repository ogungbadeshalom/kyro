# Kyro Compiler Architecture

## Pipeline

```text
source (.kyro)
  -> kyro-parser::load  read entry file, follow imports, merge into one Program
  -> kyro-lexer         tokens + lexical diagnostics (per file)
  -> kyro-parser        AST + syntax diagnostics          (uses kyro-ast)
  -> kyro-semantics     name resolution + type checking   [milestone 2]
  -> kyro-ir            typed, validated Kyro IR          [milestone 3]
  -> kyro-codegen-llvm  Kyro IR -> textual LLVM IR        [milestone 4]
  -> clang driver       object file + link                [milestone 4]
  -> native executable
```

Milestone 4 completes the pipeline through native executables. `kyro run`
still executes through the AST interpreter (fast startup, no compile step);
`kyro build` lowers to Kyro IR, validates, emits textual LLVM IR, and drives
the installed `clang` (LLVM 17.0.6) to produce a native executable. The IR
evaluator inside `kyro-ir` remains a test oracle, not a supported path:

```text
source -> load (imports) -> lexer -> parser -> kyro-semantics -> kyro-interpreter (kyro run)
                                                             \-> kyro-ir (lower + validate)
                                                                 \-> kyro-codegen-llvm -> clang (kyro build)
```

## Crates and responsibilities

| Crate | Responsibility | Depends on |
|-------|----------------|------------|
| `kyro-diagnostics` | `Span` (with file index), `Diagnostic`, line/column mapping, text rendering across files | — |
| `kyro-lexer` | tokens, literal decoding, lexical diagnostics | diagnostics |
| `kyro-ast` | untyped syntax tree with spans | diagnostics |
| `kyro-parser` | recursive-descent statements, Pratt expressions, error recovery; multi-file loader (`load`) | ast, diagnostics, lexer |
| `kyro-semantics` | name resolution, scopes, type checking, return-path analysis | ast, diagnostics |
| `kyro-interpreter` | executable semantics (`kyro run`); shared `Value`/`ValueType`/`apply_binary`/`apply_unary` | ast, diagnostics |
| `kyro-ir` | lowering, typed IR, validator (E0701–E0711), temporary IR evaluator | ast, diagnostics, interpreter |
| `kyro-codegen-llvm` | validated Kyro IR -> textual LLVM IR -> clang -> native executable (E0800/E0801) | diagnostics, ir |
| `kyro-cli` | `kyro run / build / check / new / version` | all of the above |

Planned crates (not created until they have a defined responsibility):
`kyro-optimizer`, `kyro-runtime`.

## Design rules

- **Semantics do not depend on LLVM.** The AST, semantics, and Kyro IR must be
  expressible without naming LLVM concepts. The backend is one consumer of
  Kyro IR behind a trait boundary.
- **Structs are a lowering concern, not an IR concept.** The IR has no struct
  type: `kyro-ir` flattens every struct value into one typed slot per field
  (`p.x`), expands struct parameters to per-field parameters, and expands
  struct arguments field-wise at call sites. The validator and the LLVM
  backend need no struct awareness.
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

1. read the entry file, then `kyro_parser::load` — follows `import`
   declarations breadth-first, loads each `name.kyro` from the importing
   file's directory (diamond-safe, cycle-checked E0251, missing module
   E0250), and merges all files into one `Program`. Spans are stamped with a
   per-file index (`kyro_diagnostics::set_file`) so later diagnostics point
   at the right file.
2. `kyro_semantics::check_and_lower_program(&program)` — if any diagnostic,
   render it against
   the span's file via `render_files` and stop. Name resolution, typing, and
   return-path errors are reported here; duplicate definitions across files
   surface here as E0302-class errors. On success the checker also
   *materializes* the program: generic declarations (M13) are replaced by
   their deduplicated concrete instantiations (mangled `name__T1__T2`,
   renamed enum variants) and call/literal/constructor/pattern sites are
   rewritten to the mangled names, so every later stage sees only concrete
   types.
3. Hand the materialized `Program` plus the `(path, source)` table to the
   next stage (`kyro run`: interpreter; `kyro build`: Kyro IR lowering).

`kyro check` stops after step 2 and never executes the program. Because the
checker runs before anything is interpreted, a program with a type error
produces no partial output even under `kyro run`.

The interpreter keeps its own name/type/return checks as defensive
post-conditions. They are unreachable for programs that passed step 3 and
exist so the interpreter cannot silently misbehave if the checker has a bug.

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
  recovery, diagnostics rendering, semantic rules and error codes, interpreter
  semantics and every runtime error code.
- `crates/kyro-cli/tests/cli.rs` drives the real binary end to end: every
  example, diagnostic formatting, exit codes, `new`, `version`, and
  unimplemented verbs.
- Cross-platform CI, IR validation tests, and native-code tests arrive with
  the stages they test.
