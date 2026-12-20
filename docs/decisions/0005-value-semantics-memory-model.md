# ADR-0005: Value semantics as Kyro's memory model

- Status: accepted
- Date: 2026-12-20

## Context

Kyro has no user-defined types, no references, and no allocation, so its
memory-safety properties hold only vacuously (see docs/memory-model.md,
"research only"). Before `struct`, arrays, or any compound type can ship,
the language must answer: who owns a value, and how is aliasing prevented?

The project brief requires: no use-after-free, no invalid memory access, no
data races in safe concurrent code, understandable allocation, predictable
destruction, explicit unsafe, and low-level access for systems work — with
no mandatory GC and no hidden allocator traffic on hot paths.

## Options considered

1. **Ownership + borrowing (Rust-style)** — proven sound and zero-cost, but
   heavy checker work before any compound type ships, steep ergonomics, and
   the brief asks us not to copy Rust unexamined.
2. **Generational references** — ergonomic, but a runtime check on every
   dereference unless statically eliminated; conflicts with the
   performance-first goal.
3. **Reference counting** — simple semantics, but refcount churn on every
   copy and cycle leaks; poor fit for predictable performance.
4. **Value semantics (chosen)** — every value has exactly one owner scope;
   small types copy, large types move; no references exist, so aliasing
   cannot exist.

## Decision

Kyro adopts **value semantics**:

- **Ownership:** every value belongs to exactly one binding at a time.
  Assignment, argument passing, and `return` transfer ownership (move);
  there is no borrow and no reference.
- **Copy vs. move:** `Int`, `Float`, `Bool`, `Char`, and `Unit` are `Copy` —
  assignment and passing duplicate them, exactly as the interpreter behaves
  today. `String` (owned pointer + length once it leaves the host), structs,
  arrays, and tuples move.
- **Aliasing:** impossible by construction. Two live bindings never refer to
  the same mutable memory, so use-after-free, double-free, and data races
  cannot occur in safe code — without a borrow checker, runtime checks, or
  refcounts.
- **Destruction:** deterministic, reverse declaration order at scope exit.
  Owned values are freed exactly there.
- **Panics abort.** Kyro has no unwinding; on `E0401`/`E0402`/`E0600` the
  process stops. This keeps the native backend free of landing pads and
  matches the "understandable allocation" requirement.
- **Unsafe surface:** deferred. Low-level access (raw pointers, manual
  allocation) arrives only with an explicit `unsafe` block design, after
  safe compound types exist.
- **Escalation path:** if real programs demonstrate that eliminating copies
  matters before borrowing does, ownership + borrowing may be layered on top
  as a later opt-in milestone. Value semantics is the floor, not the
  ceiling.

## Consequences

- `struct`, arrays, and tuples can be designed immediately with no lifetime
  syntax anywhere in the language.
- The checker's next enforcement duty is the **move rule**: using a moved
  variable is a compile-time error (`use-after-move`), mirroring the
  existing E0403 immutable-assignment check.
- Functions that need to read a large value without consuming it either take
  a copy (explicit, since moves are silent only at transfer points) or the
  language grows read-only borrows later under the escalation path.
- The interpreter's host-value representation and the IR's slot model already
  mirror this model; no backend rework is needed for compound types.
- docs/memory-model.md is promoted from "research only" to the decided model;
  the open questions there are answered or explicitly deferred above.
