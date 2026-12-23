# Kyro Memory Model

Status: **decided (ADR-0005) — value semantics.** The candidate designs
below were evaluated and the decision is recorded in
[docs/decisions/0005-value-semantics-memory-model.md](decisions/0005-value-semantics-memory-model.md):
ownership is per-binding, small types copy, compound types (structs, arrays)
move, there are no references, aliasing is impossible by construction,
destruction is deterministic (reverse declaration order), panics abort, and
ownership + borrowing is kept as an explicit escalation path if real
programs show copies must be eliminated before borrowing is worth its cost.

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

## Direction (decided)

The candidates above were evaluated with the front end and IR in place (as
this document planned). The decision is **value semantics** — candidate C's
ownership core, without allocator plumbing, and without any reference
mechanism yet: every value has one owning binding, `Copy` types duplicate on
assignment and pass-through, compound types move, aliasing cannot occur, and
destruction is deterministic at scope exit. Rust-style borrowing (candidate
A) is the documented escalation path if measuring real programs shows copies
must be eliminated. See ADR-0005 for the full decision and rationale; the
open questions below are answered or deferred there.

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
- The checker enforces the ADR-0005 value-semantics rules that exist in the
  language so far: structs and enums have one owner and **move**
  (assignment `r = q`, `let q = p`, argument passing to a struct parameter,
  and `return` all transfer ownership; using a moved binding is the
  compile-time error `E0900`), `String` moves the same way (it owns heap
  memory; `print`, concat, string builtins, and comparisons take implicit
  read-copies and do not move), while the remaining built-in types
  (`Int`, `Float`, `Bool`, `Char`, `Unit`) copy freely. Assignment to a
  `var` gives the binding a fresh value and clears the moved state.
- Therefore use-after-move is impossible in checked programs; the other
  safety properties still hold vacuously (there is no heap access yet). Do
  not cite them as a Kyro feature.
- Drop order (M34): heap-owning bindings (`String` today) are dropped at
  scope exit in reverse declaration order, and before `return`, `break`,
  and `continue`. The IR carries an explicit `Drop` instruction; native
  codegen emits real `free` calls (string literals are copied into owned
  memory at binding time, so static data is never freed).
- Element-level unique copies (M35a): a `String` crossing into storage it
  does not own is copied at the boundary — array elements (literals,
  `push`/`set`/`insert`), struct and enum-payload fields, and arguments to
  user functions taking a `String` (the callee owns and drops its
  parameter). A `String` that escapes its binding never leaves a shared
  buffer behind, so scope-exit drops are always sound.
- Deep ownership for field strings (M35b): `String` field slots of struct
  bindings and struct params now drop at scope exit like top-level String
  bindings, with copy-before-drop on field assignment and field-wise move
  tracking on `return struct_var` (the returned struct's string fields move
  out raw instead of dropping). Enum payload strings drop with the match
  binding.
- Array-table drops (M35c): array bindings drop their table at scope exit
  like Strings, with copy-before-drop on reassignment and unique-handle
  copies (`arr_copy`, a shallow table copy) at every boundary — let/assign
  from a non-fresh source, struct fields of array type, and `Array<T>`
  parameters. Element buffers stay bump-arena: every builtin (`push`,
  `sort`, `concat`, ...) builds a fresh table and shares element words, so
  freeing elements would double-free; only the `{len, elems[len]}` record
  is freed. Leaks of element buffers remain possible, which is safe
  (leak ≠ use-after-free).
- Measured read-copy cost (Dec 2026): the `kyro-codegen-llvm` bench harness
  gained `string-pass` and `array-pass` suites that pass a `String` /
  `Array<String>` to a user function twice per loop iteration. Native
  release: ~220 ns per string copy, ~250 ns per table copy — string-pass
  runs ~5× slower and array-pass ~6× slower than the pure-int `arith-loop`
  at equal iteration counts. Read-copies on hot paths are therefore a real
  cost, and borrow ergonomics (read-only borrows that skip the copy) is the
  documented escalation path.
- Borrowed parameters (M36a): a parameter annotated `&Type` (e.g.
  `fn consume(s: &String)`, `fn head(items: &Array<String>)`) is a
  read-only view of the caller's value. The callee never takes ownership:
  call sites emit no `str_copy`/`arr_copy`, and the callee registers no
  drop, so the boundary copy disappears. Borrows are checked statically —
  assigning to a borrowed parameter is E0905, returning one is E0906, and
  `&` is only valid in parameter type position (E0200 elsewhere). The
  caller's value is not moved when passed to a `&T` parameter (only owned
  parameters move, per the rule above). Measured on the same bench: the
  borrowed `string-pass` runs 2.7× faster than the owned one (195 ms vs
  518 ms median at 300k iterations) with identical output. No `&mut`, no
  returned borrows, no field borrows — those stay future work.
