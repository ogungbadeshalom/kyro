# ADR-0003: Integer and numeric semantics for the foundation

- Status: accepted
- Date: 2026-12-20

## Context

`Int` and `Float` appear in the very first programs. The language needs
defined behaviour for width, overflow, division by zero, and mixed-type
arithmetic before a type checker or code generator is written, so later
stages implement one rule instead of inventing their own.

## Decision

1. `Int` is a signed 64-bit integer; `Float` is IEEE-754 double precision.
2. `Int` arithmetic (`+ - * / %`, unary `-`) is checked. Overflow is a
   runtime error (`E0402`) in **every** compilation profile for now. It never
   wraps silently.
3. Integer division or remainder by zero is a runtime error (`E0401`).
   `i64::MIN / -1` and `i64::MIN % -1` are overflow errors.
4. Integer division truncates toward zero; `%` takes the sign of the
   dividend (Rust/C semantics).
5. `Float` arithmetic is IEEE-754 and unchecked: `inf`, `-inf`, and `NaN` are
   ordinary values; division by zero yields them.
6. There are no implicit numeric conversions. `1 + 2.0` is `E0400`.
7. `Int` and `Float` are not comparable or assignable across types.

## Alternatives considered

- **Wrap in release, trap in debug (Rust default).** Faster, familiar, but
  makes program behaviour profile-dependent, which conflicts with
  "predictable resource usage" and "performance must not come at the expense
  of correctness". Revisit only if profile-dependent overflow is explicitly
  wanted; wrapping would then become an explicit operator or annotation.
- **Always wrap (C).** Silent wrong results; rejected.
- **Arbitrary precision.** Not performance-first; rejected for the core type.

## Consequences

- The interpreter uses `checked_*` operations.
- The LLVM backend will emit `llvm.sadd.with.overflow`-style checks or their
  lowered equivalent; optimization may fold them when provably redundant but
  must preserve trapping.
- A future fixed-width type family (`I8`..`I128`, `U8`..`U128`) inherits the
  same rule unless a later ADR says otherwise.
