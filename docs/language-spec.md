# Kyro Language Specification — Implemented Subset

Version: 0.1 (milestone 1, pre-release, unstable)

This document describes what the current compiler **actually accepts and
executes**. Planned features are listed at the end and are not part of the
language yet.

## 1. Program structure

A program is a sequence of top-level function declarations. There is no
`main`-less program: execution starts at `fn main()`.

```kyro
fn add(a: Int, b: Int) -> Int {
    return a + b
}

fn main() {
    print(add(10, 20))
}
```

- `main` takes no parameters and declares no return type (or `-> Unit`).
- Functions may be declared in any order; mutual recursion is allowed.
- Function names must be unique (`E0302`).

## 2. Lexical structure

- **Whitespace**: spaces, tabs, and `\r` are ignored. `\n` terminates a
  statement.
- **Comments**: `//` to end of line. Block comments are not implemented.
- **Identifiers**: ASCII letter or `_`, followed by ASCII letters, digits, or
  `_`.
- **Keywords (implemented)**: `fn let var return if else while true false`.
- **Keywords (reserved, rejected with `E0202`)**: `for in struct enum match
  loop break continue import pub const`.
- **Integer literals**: decimal digits with optional `_` separators, must fit
  in `Int` (signed 64-bit).
- **Float literals**: `1.5`, `1e10`, `1.5e-3` — a `.` is part of the number
  only when followed by a digit. Must fit in a finite `f64`.
- **String literals**: double-quoted, may span no lines. Escapes: `\n \t \r \0
  \\ \" \'`.
- **Character literals**: single-quoted, exactly one character or one escape.

## 3. Types and values

See [type-system.md](type-system.md). The six built-in types are `Int`,
`Float`, `Bool`, `String`, `Char`, `Unit`. There are no user-defined types in
this milestone.

## 4. Statements

Statements are terminated by a newline or by the closing `}` of a block.

### 4.1 Bindings

```kyro
let name = "Kyro"          // immutable
let age: Int = 25          // immutable, annotated
var score: Float = 98.5    // mutable
```

- `let` creates an immutable binding; assigning to it is `E0403`.
- `var` creates a mutable binding; assignment must keep the same type.
- Every binding must have an initializer.
- A type annotation is checked when the binding is created (`E0404`), and the
  type name must be one of the built-in types (`E0406`).
- Bindings are lexically scoped to the enclosing block. Inner blocks may
  shadow outer bindings. A later `let` in the same scope replaces the earlier
  binding.

### 4.2 Assignment

```kyro
score = score + 1.0
```

Only existing `var` bindings can be assigned to.

### 4.3 `return`

`return expr` returns a value; `return` alone returns `Unit`. A function's
returned value must match its declared return type (`E0405`). A function
without a return type returns `Unit`, and returning a value from it is
`E0405`.

### 4.4 `if` / `else`

```kyro
if age >= 18 {
    print("Adult")
} else if age >= 13 {
    print("Teen")
} else {
    print("Minor")
}
```

The condition must be `Bool`; there is no truthiness. `else` may start on the
same line as `}` or on the next line.

### 4.5 `while`

```kyro
while running {
    update()
}
```

The condition must be `Bool`. `break`, `continue`, and `loop` are reserved and
not implemented.

### 4.6 Expression statements

A call such as `print(x)` is an expression statement. Any other expression is
evaluated and discarded.

## 5. Expressions

Precedence from lowest to highest:

| Level | Operators | Associativity |
|-------|-----------|---------------|
| 1 | `\|\|` | left |
| 2 | `&&` | left |
| 3 | `==` `!=` | left |
| 4 | `<` `<=` `>` `>=` | left |
| 5 | `+` `-` | left |
| 6 | `*` `/` `%` | left |
| 7 | unary `-` `!` | prefix |
| 8 | call `f(...)`, grouping `( ... )` | — |

- `&&` and `||` short-circuit and require `Bool` operands.
- An expression may continue on the next line after a binary operator, and
  inside `( ... )`.
- Calls take a function name, not an arbitrary expression. Functions are not
  first-class values yet.

## 6. Built-in functions

| Function | Semantics |
|----------|-----------|
| `print(value)` | Writes `value` followed by a newline to standard output. Returns `Unit`. Exactly one argument (`E0300`). |

Values print as: `Int` in decimal; `Float` in shortest round-trip form without
a forced `.0` (`1.0` prints as `1`); `Bool` as `true`/`false`; `String`
verbatim; `Char` as itself; `Unit` as `()`.

## 7. Execution model (current)

`kyro run` lexes, parses, and interprets the program with a tree-walking
interpreter. Before interpretation a program is rejected if it has lexical or
syntax errors. Name, type, and arity errors are detected when the offending
code runs, because the static checker does not exist yet.

- Evaluation order: left to right, except that `&&`/`||` may skip the right
  operand.
- Call depth is capped at 512 frames (`E0600`); exceeding it is a runtime
  error, not a crash.
- `print` output produced before a runtime error is still written.

## 8. Not implemented (planned)

`for ... in`, `break`, `continue`, `loop`, structs, enums, pattern matching,
arrays, slices, tuples, modules/imports, generics, traits, closures,
methods, first-class functions, string interpolation, block comments, fixed
width integer types, floats of other widths, `Option`, `Result`, concurrency,
FFI, compile-time type checking, native code generation.

See [roadmap.md](roadmap.md).
