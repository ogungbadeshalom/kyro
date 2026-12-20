# Enums + Match Design (Milestone 10)

Date: 2026-12-21. Status: approved by user (option B, positional payload syntax).

## Intent

Add sum types and exhaustive pattern matching — the biggest missing core
language feature. Lets programs express "one of several possible shapes",
each shape optionally carrying data.

## Syntax (as approved)

```kyro
enum Shape {
    Circle(radius: Float),
    Rect(w: Float, h: Float),
    Point
}

fn area(s: Shape) -> Float {
    match s {
        Circle(r)   => 3.14 * r * r
        Rect(w, h)  => w * h
        Point       => 0.0
    }
}
```

- Declaration: `enum Name { Variant, Variant(type, type), ... }` at top
  level, comma-separated (trailing comma ok). Variants may carry zero or
  more positional payload values.
- Construction: bare constructor syntax — `Circle(2.0)`, `Point`. No `::`.
  A bare identifier that names a zero-payload variant (`Point`) is an enum
  literal; constructor calls resolve by variant name.
- Match: `match expr { pattern => expr NEWLINE ... }`. Patterns: `Name`,
  `Name(ident, ...)`, `_` (catch-all, must be last if present). Pattern
  idents bind payload values, scoped to the arm.
- Match is an expression: all arm expressions must have the same type; the
  match's value is the taken arm's value. Exhaustiveness is enforced
  statically: every variant covered, or a final `_`.

## Semantics

- Enums are nominal types (like structs). An enum type is usable wherever
  the built-ins/structs are: annotations, params, returns, match targets.
- Value semantics (ADR-0005): enum values MOVE (they are compound). The M9
  move rule applies to enum-typed bindings exactly as to structs.
- Copying fields out via patterns does not move.

## Representation

- Interpreter: `Value::Enum(type_index, variant_index, Vec<Value>)` — the
  active variant's payloads only.
- IR: same flattening philosophy as structs. An enum value is a TAG plus a
  fixed payload width:
  - Plain enums (no payloads anywhere): the value is one `Int` slot (the
    variant tag). Params/returns are a single Int — reuses everything.
  - Payload enums: tag slot (`Int`) + max-variant-field-count payload
    slots. A variant's payloads occupy the first slots of its own field
    list, in order; unused trailing slots hold `Unit` and are never read
    (the checker's exhaustiveness guarantees only the matching arm reads
    them). Params, arguments, and returns expand field-wise exactly like
    structs (M7) using the multi-return machinery (M8).
- `match` lowering: load tag; per arm (in source order, `_` last) compare
  tag to the variant index with `==` and branch to the next check or the
  arm body; the arm body binds pattern idents to the matched value's
  payload slots via the existing scope map, evaluates the arm expression,
  stores it to a shared result slot, and jumps to a merge block that loads
  the result. Arms that `return` terminate like if-arms do today.
- Native codegen: the flattened IR needs no enum awareness (same rule as
  structs). Tags are i64.

## Error codes (new E022x range for enums/match)

- E0220 unknown enum name (declaration or literal or annotation)
- E0221 duplicate enum declaration / duplicate variant name in one enum
- E0222 wrong payload arity in constructor or pattern
- E0223 wrong payload type in constructor or annotation mismatch
- E0224 match does not cover variant `X` (exhaustiveness)
- E0225 match on a non-enum value
- E0226 unknown variant `X` in this enum (constructor/pattern)
- E0900 reuse for moves (existing).

## Staging (two commits)

1. M10a: plain enums (no payloads) end to end — lexer (`enum`, `match`,
   `=>`), parser, semantics (+exhaustiveness), interpreter
   (`Value::Enum`), IR (tag = Int), codegen, faithfulness + native tests.
2. M10b: positional payloads — constructor/pattern arities, IR tag+payload
   layout with param/arg/return expansion, pattern bindings, match-result
   merging, tests at every layer.

## Non-goals for this milestone

No `::` qualified names, no named-field enum payloads (positional only),
no nested generics, no `impl`/methods, no wildcard types beyond `_` in
match, no match guards (`if` conditions on arms).
