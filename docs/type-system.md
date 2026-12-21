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
| `struct Name { ... }` | user-defined field tuple, all fields base types | flattened to one slot per field |
| `enum Name { ... }` | user-defined sum type, variants with positional payloads | tag `Int` (plain enums); tag + payload slots (payload enums) |

Struct types (Milestone 7) are names, not type constructors: two structs with
identical field lists are still different types. A struct type is only
usable where the six built-in types are: annotations, parameters, literals,
field access, field assignment. Functions can return structs (one value
per field through the IR; an LLVM aggregate in native code).

Enum types (Milestone 10) are nominal too: two enums with identical variant
lists are different types. A variant name constructs an enum value; `match`
deconstructs it. Enums are usable wherever the built-ins and structs are
(annotations, parameters, returns, match targets), and they **move** like
structs under the M9 rule (`E0900` on use after move). Error codes:
E0220 unknown enum, E0221 duplicate enum/variant, E0222 wrong payload
arity, E0223 wrong payload type, E0224 non-exhaustive match, E0225 match
on non-enum, E0226 unknown variant.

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
6. **Type names must be known.** The six built-in names plus declared
   struct names are valid annotations (`E0406` otherwise). Struct field
   types must be built-in types (`E0210`).

- **Struct rules (Milestone 7, extended in Milestone 8)**

- Declaration: `struct Name { field: Type, ... }`; duplicate struct or
  field-of-struct names are `E0215`/`E0211`; field types must be built-in
  (`E0210`).
- Literals: every field exactly once (`E0211` duplicate, `E0212` missing,
  `E0213` unknown field), value types match the declaration (`E0404`).
- Field access `p.x` requires a struct value (`E0214` otherwise) and an
  existing field (`E0213`).
- Field assignment `c.x = v` requires a `var` struct binding (`E0403` on
  `let`) and a matching value type (`E0404`).
- Struct returns (Milestone 8): the returned value must match the declared
  struct type (`E0405` otherwise); the returned struct's fields travel as
  one IR value per field.
- Move rule (Milestone 9, per ADR-0005): struct bindings have one owner.
  Using a moved binding — after `let q = p`, `r = q`, a call passing `p` to
  a struct parameter, or `return p` — is `E0900`.
- Struct rules are per-binding ownership: structs **move** (per ADR-0005).
  `let q = p`, whole-struct assignment `r = q`, passing `p` to a struct
  parameter, and `return p` all transfer ownership; using the source
  binding afterwards is `E0900` (use of moved value). Field reads copy the
  field; assigning a fresh value to a `var` clears the moved state. Copy
  types (`Int`..`Unit`) never move.
- Structs have no operator overloading: `==`, `+`, etc. on whole structs
  are `E0400`. Compare or combine fields instead.
- Enum rules (Milestone 10): enums **move** exactly like structs; match
  arms must be exhaustive (`E0224`) and agree on the result type (`E0400`).
  Pattern-bound payload idents are immutable. A plain enum value is one
  `Int` (the tag) in the IR; payload enums get tag + payload slots laid out
  in variant order, only the active variant's slots are read. Guards
  (`pattern if cond`) must be `Bool` (`E0400`) and do not count toward
  exhaustiveness — an unguarded fallback is still required. Methods
  (Milestone 11) are sugar for free functions `Type__method` whose first
  parameter is the receiver's flattened field list; the receiver passes
  field-wise (a copy), so a method call never moves its receiver.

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

## Type parameters (Milestone 13 generics)

A `fn`, `struct`, or `enum` may declare type parameters: `fn id<T>(x: T) ->
T`, `struct Pair<A, B>`, `enum Option<T>`. A type parameter stands for one
concrete type per instantiation.

- **Resolution**: inside a generic declaration, an annotation name is
  resolved in this order: (1) the declaration's own type parameters (the
  active substitution during an instantiation), (2) concrete structs and
  enums in the tables, (3) built-in type names. A name matching none of
  these is `E0953` when it is a type parameter of some other declaration or
  a single capital letter, else `E0406`.
- **Instantiation**: type arguments are inferred, never written — from call
  arguments for functions, and from field/constructor expressions for
  structs and enums. Each distinct argument list produces one mangled
  concrete type (`Pair__Int__Str`, `Option__Int`), deduplicated across call
  sites. Generic enum variants are renamed `{Enum}__{Variant}` in the
  concrete copy so variant names remain globally unique.
- **Per-instantiation checking**: the generic body is re-checked for every
  distinct instantiation under its substitution; return-path (`E0405`),
  move (`E0900`), and operand rules all apply per instantiation, and errors
  point at the instantiation site.
- **Limits**: a generic type (`Option<T>`, `Pair<Int, String>`) cannot be
  written in an annotation — annotations are bare identifiers. Generic
  values flow through inference and bare type-parameter parameters. A
  generic function can `match` on a bare `T` only when `T` is instantiated
  with an enum type — only an enum may be matched.

## Planned (not implemented)

Fixed-width integers (`I8`..`I128`, `U8`..`U128`), `F32`, arrays, slices,
tuples, generic bounds/traits, `Option`, `Result`, type inference
for annotations of function signatures, explicit casts, nested struct
fields, struct methods.
