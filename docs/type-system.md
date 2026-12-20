# Kyro Type System

Status: the rules below are enforced **statically** by `kyro-semantics`
before a program runs. The interpreter still checks them at run time as
defensive post-conditions, but a program that passes `kyro check` cannot hit
those errors again. `E0001`, `E0300`, `E0301`, `E0302`, `E0303`, `E0400`,
`E0403`, `E0404`, `E0405`, `E0406`, and `E0500` are compile-time
diagnostics; `E0401` (division by zero) and `E0402` (overflow) remain run-time
errors.

## Built-in types

| Type | Meaning today | Planned representation |
|------|---------------|------------------------|
| `Int` | signed 64-bit integer (`i64`) | `i64` |
| `Float` | IEEE-754 double precision (`f64`) | `f64` |
| `Bool` | `true` / `false` | `i1` |
| `String` | immutable UTF-8 text | pointer + length, owned |
| `Char` | one Unicode scalar value | `u32` |
| `Unit` | the type of "no value", written `()` | zero-sized |

## Core rules

1. **Every expression has exactly one type.** There is no subtyping,
   overloading, or defaulting in this milestone.
2. **No implicit conversions.** `1 + 2.0` is rejected (`E0400`); write `1.0 +
   2.0` or `1 + 2`. Integer literals are always `Int` and float literals are
   always `Float`; there is no literal polymorphism yet.
3. **Bindings keep their type.** `var x = 1` followed by `x = "one"` is
   `E0400`. An annotation (`let x: Int = ...`) must match the initializer
   (`E0404`).
4. **Conditions are `Bool`.** `if` and `while` require a `Bool`; numbers and
   strings are not truthy (`E0400`).
5. **Arguments and returns are checked.** Parameter annotations are checked at
   the call (`E0404`); the returned value must match the declared return type
   (`E0405`). A function without a declared return type must not return a
   value.
6. **Type names must be known.** Only the six names above are valid
   annotations (`E0406`).

## Operators

| Operator | Operand types | Result | Notes |
|----------|---------------|--------|-------|
| `+` | `Int`, `Int` | `Int` | panics on overflow |
| `+` | `Float`, `Float` | `Float` | |
| `+` | `String`, `String` | `String` | concatenation |
| `-` `*` | `Int` or `Float` | same | `Int` panics on overflow |
| `/` | `Int` | `Int` | truncates toward zero; division by zero panics (`E0401`); `i64::MIN / -1` overflows |
| `/` | `Float` | `Float` | IEEE-754: division by zero yields ±infinity or NaN |
| `%` | `Int` | `Int` | remainder; zero divisor panics |
| `%` | `Float` | `Float` | `f64` remainder |
| `==` `!=` | same type | `Bool` | defined for all six types; NaN != NaN follows IEEE-754 |
| `<` `<=` `>` `>=` | `Int`, `Float`, `String`, `Char` | `Bool` | strings compare by Unicode scalar order; `Bool` is not ordered |
| `&&` `\|\|` | `Bool`, `Bool` | `Bool` | short-circuit; right operand may not be evaluated |
| `-` (unary) | `Int`, `Float` | same | `-i64::MIN` panics |
| `!` (unary) | `Bool` | `Bool` | |

Any other combination is `E0400`.

## Integer overflow

`Int` arithmetic (`+ - * / %`, unary `-`) is **checked**. Overflow is a
runtime error (`E0402`), never silent wrapping, in every compilation profile
for now. See `docs/decisions/0003-integer-semantics.md`.

Float arithmetic follows IEEE-754 and is not checked: `inf`, `-inf`, and `NaN`
are ordinary values. Float display uses the shortest representation that
round-trips; `NaN` and `inf` print as `NaN` and `inf`.

## Equality and ordering edge cases

- `Bool` supports `==` and `!=` only.
- `String` ordering is lexicographic over Unicode scalar values (equivalently
  UTF-8 byte order).
- `Unit` supports `==` and `!=` only.
- Values of different types are never comparable; that is `E0400`, not
  `false`.

## Planned (not implemented)

Fixed-width integers (`I8`..`I128`, `U8`..`U128`), `F32`, arrays, slices,
tuples, structs, enums, generics, traits, `Option`, `Result`, type inference
for annotations of function signatures, and explicit casts.
