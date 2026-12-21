# Kyro

Kyro is a performance-first, statically typed programming language compiled
ahead of time to native machine code through LLVM.

**Status: native compiler with structs, enums, methods, modules, generics,
and value-semantics enforcement (milestone 13).** The
front end —
lexer, parser, static type checker — works, programs run on a tree-walking
interpreter, every program lowers to a validated typed IR that is proven to
execute identically, and `kyro build` compiles programs to native
executables through LLVM (textual IR + the `clang` driver, LLVM 17.0.6;
`--release` maps to `-O2`; `--profile=` also offers `release-lto`, `size`,
and `debug`). The language has `while`, `for ... in` ranges,
and `loop` with `break`/`continue`, built-in functions (`abs`, `min`, `max`,
`sqrt`, `floor`, `ceil`, `len`), structs (declarations, literals, field
access and assignment, struct parameters and struct-returning functions),
enums with payloads, an exhaustive `match` expression with guards, methods
(`impl` blocks), multi-file programs (`import name`), monomorphizing
generics (`fn`/`struct`/`enum` type parameters, inferred type arguments),
and one-owner move semantics —
use-after-move is a compile-time error.
There is no
memory-safety guarantee yet.
See [PROJECT_STATUS.md](PROJECT_STATUS.md) for exactly what works.

## Quick start

```sh
cargo build --workspace
cargo test --workspace

cargo run -p kyro-cli -- run examples/hello_world/main.kyro
cargo run -p kyro-cli -- check examples/control_flow/main.kyro
cargo run -p kyro-cli -- new my_project
cargo run -p kyro-cli -- version
```

```kyro
struct Point {
    x: Int,
    y: Int
}

fn add(a: Int, b: Int) -> Int {
    return a + b
}

fn main() {
    let p = Point { x: 10, y: 20 }
    let result = add(p.x, p.y)
    print(result)
}
```

Programs can span multiple files: `import name` (at the top of the file)
loads `name.kyro` from the same directory and makes its functions, structs,
enums, and methods usable by plain name. See `examples/modules/`:

```kyro
// main.kyro
import math_utils

fn main() {
    print(double(21))   // from math_utils.kyro
}
```

`kyro run` lexes, parses, checks and interprets the program. `kyro build`
compiles the same checked program to a native executable: Kyro IR ->
textual LLVM IR -> `clang` (LLVM 17.0.6) -> `main.exe` next to the source
file. `kyro test`, `kyro fmt` and `kyro clean` exist as names only and say
so.

## Repository layout

```text
crates/
  kyro-diagnostics/   spans, error codes, diagnostic rendering
  kyro-lexer/         tokens, literals, source positions
  kyro-ast/           syntax tree
  kyro-parser/        recursive-descent + Pratt parser
  kyro-semantics/     name resolution, type checking
  kyro-interpreter/   tree-walking evaluator (kyro run)
  kyro-ir/            typed IR, lowering, validator, test-oracle evaluator
  kyro-codegen-llvm/  Kyro IR -> textual LLVM IR -> clang -> executable
  kyro-cli/           the `kyro` command
docs/                 specification, grammar, architecture, ADRs
examples/             runnable Kyro programs (asserted by CLI tests)
```

## Documentation

- [docs/language-spec.md](docs/language-spec.md) — what the language is today
- [docs/grammar.md](docs/grammar.md) — the implemented grammar
- [docs/type-system.md](docs/type-system.md) — types and conversion rules
- [docs/memory-model.md](docs/memory-model.md) — research questions, no claims
- [docs/compiler-architecture.md](docs/compiler-architecture.md) — pipeline and crates
- [docs/optimization-strategy.md](docs/optimization-strategy.md) — Kyro IR vs LLVM, profiles
- [docs/runtime-design.md](docs/runtime-design.md) — minimal runtime plan
- [docs/roadmap.md](docs/roadmap.md) — phases and acceptance
- [docs/decisions/](docs/decisions/) — architecture decision records

## License

Dual-licensed under MIT or Apache-2.0, at your option. See [LICENSE](LICENSE)
and [LICENSE-APACHE](LICENSE-APACHE).
