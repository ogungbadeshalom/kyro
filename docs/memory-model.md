# Kyro Memory Model

Status: **research only.** Nothing in this document is enforced by the
implementation. Kyro currently makes **no memory-safety claim**: safe programs
do not yet have defined allocation, ownership, or aliasing rules, because
there are no references, no user-defined types, and no manual allocation in
the language.

This document records requirements, candidate designs, and the open questions
that must be answered before the model is frozen.

## Requirements (from the project brief)

1. Safe programs must not permit use-after-free.
2. Safe programs must not permit invalid memory access.
3. Safe concurrent programs must prevent data races.
4. Allocation behaviour must be understandable.
5. Resource destruction must be predictable.
6. Unsafe operations must be explicit.
7. Low-level memory access must remain possible for systems programming.

Non-goals: mandatory garbage collection, a heavyweight VM, and hidden global
allocator traffic on hot paths.

## Candidate approaches under evaluation

### A. Ownership and borrowing (Rust-style)

- Affine values; moves are explicit; shared (`&`) and unique (`&mut`)
  borrows checked by lifetimes.
- Strengths: proven sound; zero runtime cost; deterministic destruction.
- Costs: lifetime annotation burden, non-lexical lifetime complexity, steep
  learning curve. The brief explicitly asks us not to copy it unexamined.

### B. Generational references / liveness-checked pointers

- Handles carry an epoch; dereference checks against a side table.
- Strengths: far fewer annotations; easy to reason about.
- Costs: a runtime check on every dereference unless statically eliminated;
  side-table memory; not zero-cost without an optimizer that can prove
  liveness.

### C. Linear/affine types with explicit allocators (Vale/Zig-flavoured)

- Ownership is expressed by type modifiers; deallocation is tied to the
  allocator that produced the value; regions/arenas carry lifetimes as types.
- Strengths: direct control over arenas and custom allocators, which fits the
  performance goals; predictable destruction.
- Costs: needs a coherent answer for temporary borrows and for collections
  that grow.

### D. Reference counting (with or without cycle collection)

- Strengths: simple semantics, predictable destruction in acyclic code.
- Costs: per-copy atomics or non-atomic refcount churn; cycles; weaker fit for
  "predictable performance" unless made opt-in.

## Direction (tentative, not decided)

The working hypothesis is a hybrid: **ownership as the default**, with
**arena/region allocation as a first-class, explicit alternative** for
performance-sensitive lifetimes, and **opt-in reference counting** for shared
graphs. Generational references are kept as a fallback for parts where
static lifetimes prove too costly in ergonomics.

This is deliberately undecided. The model should be chosen only after the
type system (milestone 2) and IR (milestone 3) exist, so the cost of
enforcement can be measured rather than guessed. An ADR will record the
decision.

## Open questions

- **Move vs. copy:** which types are trivially copyable (`Int`, `Float`,
  `Bool`, `Char`, `Unit`, and later tuples/structs of them)? Is `String`
  always move-only?
- **Borrow ergonomics:** how much lifetime syntax is acceptable? Can regions
  replace most borrows for collection and request-scoped data?
- **Aliasing:** do we need a `&mut` uniqueness invariant to prove no data
  races, or a weaker rule based on generations?
- **Destruction ordering:** reverse declaration order (deterministic) vs.
  unspecified. Predictability requirement favours deterministic.
- **Panic/unwind:** what happens to owned resources on panic? Abort vs.
  unwind with drop.
- **FFI boundary:** how are non-Kyro pointers represented, and what is the
  minimal unsafe surface?
- **Static vs. dynamic enforcement:** what share of borrow checks can be
  static without lifetime annotations?

## What is true today

- Values are host-language values inside the interpreter; the host manages
  their memory.
- No Kyro code can allocate, take an address, alias, or free memory.
- Therefore the safety properties hold vacuously, not because they were
  designed or verified. Do not cite them as a Kyro feature.
