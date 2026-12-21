# Methods (`impl` blocks) — Design

Date: 2026-12-21
Status: approved (conversation)

## Intent

After structs (M7/M8) and enums (M10), methods are the natural next step:
`p.area()` instead of `area(p)`. This gives compound types behavior attached
to their type, without introducing anything new at runtime.

## Goals

- `impl Type { fn method(self, ...) -> T { ... } }` at top level.
- Method calls `receiver.method(args)` on identifiers and call results.
- Works for structs and enums (both already flatten field-wise).
- Static checking: unknown method, wrong arity, method on non-compound type,
  duplicate methods, method/free-function name clashes.
- Full pipeline faithfulness: interpreter, IR evaluator, native codegen agree.

## Non-goals

- No `Self` type keyword, no `&self`/`&mut self`, no visibility modifiers,
  no generics, no traits, no associated functions (statics), no default
  implementations, no method chaining on constructors beyond what call
  results already support.

## The receiver decision (approaches considered)

**A. `self` moves** — uniform with free functions; `p.area()` consumes `p`.
Rejected: makes every read-only method call an ownership dance.

**B. `self` = field-wise copy (chosen)** — `p.area()` passes each field of
`p`; `p` keeps its owner. This is ADR-0005's "read-only access takes an
explicit copy," performed implicitly field-by-field; no aliasing exists.
Receiver mutation stays with field assignment (`c.x = ...`); transforms
return new values.

**C. Rust borrowing (`&self`/`&mut self`)** — the escalation path ADR-0005
deferred. Too large for this milestone.

## Syntax

```kyro
struct Point { x: Float, y: Float }

impl Point {
    fn area(self) -> Float {
        return self.x * self.y
    }

    fn shifted(self, dx: Float) -> Point {
        return Point { x: self.x + dx, y: self.y }
    }
}

fn main() {
    let p = Point { x: 3.0, y: 4.0 }
    print(p.area())          // 12
    let q = p.shifted(1.0)   // p still owned by p (field-wise copy)
    print(p.x + q.x)         // 7
}
```

## Representation: methods are sugar

A method `Type.method` desugars to a uniquely-named free function
`Type__method` whose first parameter is the receiver's flattened field list
(the M7 struct layout, or the M10 enum tag+payload layout) followed by the
declared parameters. Checking and lowering run through the existing
free-function pipeline unchanged; a call `recv.method(args)` lowers to that
function with the receiver's fields prepended to the arguments.

- `self.x` inside a method is plain field access on the (flattened) receiver
  parameter — no new mechanism.
- Method resolution happens in the checker: `recv.method` where `recv` has
  compound type T resolves against T's methods. Enum methods dispatch on
  the flattened receiver exactly like struct methods (the body sees `self`'s
  fields; for enums the payload slots of the active variant).

## Error codes

- E0240 unknown method `name` for type `T`
- E0241 method call on non-compound type (`Int.method()`)
- E0242 wrong argument count to method
- E0243 duplicate method name in one impl block (or same method on same type
  via two blocks)
- E0244 method name clashes with an existing free function (or vice versa)
- E0400 wrong argument/return types as usual; E0900 moves as usual for
  field-wise copies never trigger (copies don't move).

## Staging

1. M11: impl blocks on structs and enums end-to-end (parser, semantics,
   interpreter, IR lowering, native codegen), with per-code negative tests,
   faithfulness tests, and a native test.
