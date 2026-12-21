# Generics design (M13)

## Intent

Kyro programs duplicate code whenever a function or type must work over more
than one concrete type. This milestone adds minimal monomorphizing generics:
generic functions, generic structs, and generic enums. After checking, the
program contains only concrete types, so every later stage (interpreter, IR,
native codegen) is unchanged.

## Approach

Three options were considered:

- **A. Elaborate in `kyro-semantics` (chosen).** The checker solves type
  arguments at each call site, clones the generic body with the substitution
  applied, checks the clone as a concrete function (name-mangled
  `name__T1__T2`, the `Type__method` convention), and appends it to the
  program; call sites are rewritten to the mangled name. Generic structs and
  enums get a concrete copy per instantiation in the struct/enum tables.
  Interpreter, IR, and codegen see only concrete types — zero changes there.
- **B. Monomorphize in `kyro-ir`.** The AST stays pristine but `kyro run`'s
  interpreter cannot execute generic programs, and the checker still has to
  understand generic bodies — two stages each doing half the work.
- **C. Type erasure / boxing.** One compiled function per generic behind
  runtime tags. Performance-first Kyro rejects this; it also conflicts with
  the field-flattened IR.

## Design

- Syntax: `fn name<T, U>(params) -> T`; `struct Pair<A, B> { ... }`;
  `enum Option<T> { Some(T), None }`. Type params are capital-letter
  identifiers in scope only inside their declaration.
- Inference: type arguments come from call arguments and value expressions —
  call args for functions, field/constructor expressions for structs and
  enums. There is **no type-argument syntax in annotations** (`Pair<Int,
  String>` is not valid Kyro; the type grammar stays bare identifiers), so a
  generic instance binds through inference: `let p = Pair { first: 1,
  second: "s" }` instantiates `Pair__Int__Str`. Under-determined → E0950
  "cannot infer type argument" with help. Generic enum constructors
  (`Some(5)`) infer `T` from the payload expression, else E0950.
- Instantiations are deduplicated (one `fib__Int` regardless of call sites).
- Bodies are checked per instantiation against concrete types; errors point
  at the instantiation site. No bounds, no `where` clauses (deferred).
- Wrong type-argument count → E0951; duplicate type params → E0952;
  unknown/unscoped type param → E0953.
- The move rule (E0900) applies per instantiation automatically.
- Out of scope (deferred): generic `impl` blocks, bounds/traits, const
  generics, explicit turbofish syntax `f::<Int>(x)`.

## New diagnostics

- E0950 cannot infer type argument
- E0951 wrong number of type arguments
- E0952 duplicate type parameter
- E0953 unknown type parameter

## Tests

Generic identity, generic struct with mixed args, `Option<T>` enum with
match + payload binding, recursive generic with dedup, moves through
generics (E0900 on instantiation), inference failures (E0950), arity and
unknown-field errors at instantiation, E0952/E0953, interpreter/IR/native
faithfulness. All existing tests stay green; pipelines beyond the checker
untouched.

## Out of scope (deferred)

Generic impl blocks, bounds/traits, const generics, turbofish syntax.
