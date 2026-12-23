# Kyro Roadmap

Phases follow the master development guide. A phase is complete only when its
acceptance criteria are demonstrated by passing tests; `PROJECT_STATUS.md`
records the evidence.

| Phase | Scope | Milestone | Status |
|-------|-------|-----------|--------|
| 0 | Architecture, environment survey, workspace, spec, ADRs | M1 | **done** |
| 1 | Lexer with spans, literals, diagnostics | M1 | **done** |
| 2 | AST and parser with diagnostics | M1 | **done** |
| 3 | Minimal tree-walking interpreter | M1 | **done** |
| 4 | Static type system and name resolution (`kyro-semantics`) | M2 | **done** |
| 5 | Typed, validated Kyro IR (`kyro-ir`) | M3 | **done** |
| 6 | LLVM backend (`kyro-codegen-llvm`) | M4 | planned, blocked on LLVM install |
| 7 | Optimization profiles, benchmarks, LTO, runtime minimization | M5 | **done** (PGO deferred) |
| 8 | Standard library: strings, collections, files, I/O | M6 | string builtins + array `len`/`contains`/`index_of`/`reverse`/`sum`/`min`/`max`/`slice`/`sort`/`first`/`last`/`insert`/`remove`/`concat` + math `pow`/`round`/float `abs` + string `split`/`join`/`find`/`replace`/`substring`/`repeat`/`pad_left`/`pad_right`/`trim_start`/`trim_end`/`char_at`/`code_at`/`to_int`/`to_float` done; rest planned |
| 9 | Memory model enforcement, positive/negative compiler tests | M9 | move rule (structs/enums, then String in M33), drop order (M34), element-level unique copies (M35a), deep ownership for field strings (M35b), array-table drops (M35c) done; rest planned |
| 10 | Structs, enums, pattern matching, modules, generics, traits, closures | M8+ | structs done (M7); enums + match done (M10); modules done (M12); rest planned |
| 11 | Concurrency and FFI | later | planned |
| 12 | Package manager, formatter, test runner, LSP, debugging | later | planned |
| 13 | Desktop framework | after foundation | out of scope |

## Milestone 1 — Language foundation (done)

Acceptance evidence:

- [x] Repository builds (`cargo build --workspace`).
- [x] CLI reads `.kyro` files (`kyro run`, `kyro check`, `kyro new`).
- [x] Lexer, parser, and AST implemented with unit tests.
- [x] Source diagnostics render with code, location, caret, and help.
- [x] Variables (`let`/`var`, inference, annotations), arithmetic, functions,
      calls, `if`/`else`, `while`, `return` work.
- [x] `main()` executes and `print()` writes output.
- [x] Hello World example runs; all examples are asserted by CLI tests.
- [x] `cargo test --workspace` passes (86 tests at the time of writing).
- [x] Documentation reflects what is implemented and what is not.

## Milestone 2 — Static type checking (done)

- [x] New crate `kyro-semantics`: symbol tables, scopes, duplicate detection,
      function signatures, expression typing, return-path checking, static
      arity and type diagnostics.
- [x] `kyro check` reports semantic errors without running the program.
- [x] Negative test suite: one test per error code and rule (34 tests).
- [x] Interpreter consumes the checked program; undefined-variable and type
      errors can no longer happen at run time (its checks remain as defensive
      post-conditions).
- [x] `main` signature validated statically.

## Milestone 3 — Kyro IR (done)

- [x] `kyro-ir` with functions, blocks, typed instructions, terminators.
- [x] Lowering from the checked AST; an IR validator with its own tests
      (E0701–E0711); a temporary IR evaluator as a test oracle.
- [x] Faithfulness tests: AST interpreter and IR evaluator produce identical
      output on every example plus arithmetic, loops, recursion, strings,
      shadowing, short-circuit `&&`/`||`, `break`/`continue`, and error-code
      parity (23 tests).
- [x] No LLVM types in the IR.

## Milestone 3.5 — `break` and `continue` (done)

- [x] Lexer: `break`/`continue` no longer reserved; `for`/`in`/`loop` still
      are.
- [x] Parser: `break` and `continue` statements (E0202 remains for the other
      reserved keywords).
- [x] Semantics: `break`/`continue` outside a loop rejected (E0202) via a
      loop-depth counter.
- [x] Interpreter and IR lowering: `break` jumps to the loop's end block,
      `continue` to its condition block; both propagate correctly through
      nested `if` and nested loops.
- [x] Faithfulness tests cover `break`/`continue` (AST vs IR outputs match);
      the `control_flow` example now exercises both.

## Milestone 3.6 — `for ... in` integer ranges (done)

- [x] Lexer: `for`/`in` are keywords; `..` is a token.
- [x] Parser: `for name in start..end { }` with expression bounds.
- [x] Semantics: both bounds must be `Int` (E0400); the loop variable is
      immutable and scoped to the body (E0403/E0001 otherwise); `break`/
      `continue` work inside `for`.
- [x] Interpreter: exclusive range stepping by 1; `continue` advances,
      `break` exits, `return` propagates; equal bounds run zero times.
- [x] IR lowering: counter slot plus a separate step block so `continue`
      still advances the counter; faithful to the interpreter on nested
      loops, break/continue, and expression bounds.

## Milestone 4 — LLVM backend (done)

- [x] LLVM 17.0.6 installed and pinned (see ADR-0001 amendment).
- [x] `kyro-codegen-llvm`: lowers validated Kyro IR to textual LLVM IR and
      drives `clang` to produce object files and link a native executable
      (the planned `inkwell`/`llvm-sys` integration is impossible with the
      Windows installer — no static C++ libraries — so the backend emits IR
      text and uses the clang driver; recorded in the ADR amendment).
- [x] Native `kyro build` producing executables for the implemented subset.
- [x] Integration tests compare native output with the interpreter
      (hello world, arithmetic, control flow, `for`/`break`/`continue`,
      recursion).

## Milestone 5 — Performance foundation (done)

- [x] `kyro build --release` maps to `clang -O2` (default is `-O0`).
- [x] Full profile matrix: `kyro build --profile=debug|release|release-lto|size`
      (`debug` = `-O0`, `release` = `-O2`, `release-lto` = `-O2 -flto` linked
      with `lld-link`, `size` = `-Oz`); `--release` kept as an alias for
      `--profile=release`. All four profiles produce running executables
      verified by CLI tests. PGO is deferred: it needs a two-phase
      build/instrument/run/recompile driver, worth doing only once there are
      real programs and a benchmark suite that would benefit.
- [x] Reproducible benchmark harness
      (`cargo run -p kyro-codegen-llvm --example bench --release`): four
      fixed suites (arith-loop, fib-recursion, branching, structs), median of
      5 runs, environment (OS, arch, clang version) printed with results.
      Indicative medians on this machine (Windows x86-64, clang 17.0.6):
      interpreter 0.4–4.1 s vs native `-O2` 18–21 ms on the same suites
      (~25–200x depending on the suite).

## Milestone 5.5 — `loop` (done)

- [x] Lexer: `loop` moves from reserved to implemented.
- [x] Parser: `loop` block statement (`loop { ... }`).
- [x] Semantics: `break`/`continue` valid inside `loop` (loop-depth counter).
- [x] Interpreter, IR lowering (back-edge block), and native codegen all
      handle `loop`; faithfulness test compares AST, IR, and native output.

## Milestone 6 — built-in functions (done)

- [x] `abs`, `min`, `max` for `Int`; `sqrt`, `floor`, `ceil` for `Float`;
      `len` for `String`.
- [x] Statically typed in `kyro-semantics` (arity `E0300`, argument types
      `E0404`, redefinition `E0302`) with tests.
- [x] Executed by the interpreter and the IR evaluator; faithfulness tests
      compare both paths.
- [x] Native codegen: inline `select`/`icmp` for `Int` builtins, LLVM
      intrinsics for `sqrt`/`floor`/`ceil`, `strlen` runtime helper for
      `len`; native output test matches the interpreter.

## Milestone 7 — Structs (done)

- [x] Lexer/parser: `struct` declarations, struct literals `Name { x: 1, y: 2 }`,
      postfix field access `p.x`, and field assignment `c.x = v` (`struct` left
      the reserved list).
- [x] Semantics: struct table, field typing, literal completeness/duplicate/
      unknown-field checks, field access/assignment rules, struct-typed
      parameters and variables; struct names are nominal types (E0210–E0215).
- [x] Interpreter: `Value::Struct` with field-wise copy semantics for
      assignment, argument passing, and whole-struct reassignment.
- [x] IR: structs flatten to one typed slot per field (`p.x`), struct
      parameters expand to per-field parameters, struct arguments expand
      field-wise at call sites; the IR validator needs no new rules.
- [x] Native codegen works unchanged on the flattened IR; the native output
      test matches the interpreter.
- [x] Faithfulness tests: struct parameter passing, field assignment,
      copy/reassign (AST interpreter, IR evaluator, and native execution).

## Milestone 8 — Struct returns (done)

- [x] IR: `Function.rets` is a list, `Return` carries one value per field,
      and `Call` has one target per returned field — the mirror of how
      struct parameters and arguments already expanded field-wise.
- [x] Lowering: struct returns expand per field (from literals, variables,
      or call results); callers bind struct returns field-wise into the
      same flattened slot layout as M7; `make(3, 4).x` reads the matching
      target directly.
- [x] Validator: per-target call checks (E0705/E0708) and per-value return
      checks (E0710) against the new list signatures.
- [x] Native codegen: multi-field returns become an LLVM aggregate
      (`{ i64, i64, ... }` built with `insertvalue`, consumed with
      `extractvalue`); single-field returns unchanged.
- [x] Faithfulness tests: struct-returning functions through the AST
      interpreter, IR evaluator, and native executables (make, swap, field
      access on call results, struct-let/var binding of call results).
- This closes the Milestone 7 limitation: functions returning structs were
  interpreter-only before Milestone 8.

## Milestone 9 — Move rule (memory-model enforcement, first slice) (done)

- [x] `kyro-semantics` enforces the ADR-0005 move rule: struct bindings have
      one owner. `let q = p`, whole-struct assignment `r = q`, passing a
      struct to a struct-typed parameter, and `return p` all move the
      source; using it afterwards is `E0900` (use of moved value) with a
      help line. Field reads and field assignment do not move. Copy types
      (`Int`..`Unit`) never move, so non-struct programs are unaffected.
- [x] Assigning a fresh value to a `var` clears the moved state (the
      binding owns a new value again).
- [x] Negative tests: use after move via `let`, assignment, argument
      passing, argument to struct-returning call, and `return`; positive
      tests: every legal move shape (consume by move, rebind fields, fresh
      assignment, copy-type reuse).
- [x] The one M7 faithfulness test that reused a struct binding was
      rewritten to move-legal code; interpreter, IR, and native codegen are
      unchanged (flattened slots already transfer values).
- Deferred from phase 9: destructors/drop order (nothing owns heap memory
  yet), positive/negative suites beyond the move rule (they arrive with the
  features they test).

## Milestone 10a — Plain enums and match (done)

- [x] Lexer/parser: `enum` declarations (variants with optional positional
      payload types, parsed for M10b), the `match` expression, `=>`, and the
      `_` wildcard token (bare `_` is no longer an identifier). `enum`/
      `match` left the reserved list; reserved is now only `import pub const`.
- [x] Semantics: enum table and nominal typing; zero-payload variant
      construction through bare identifiers, payload constructors through
      call syntax (`E0222` arity, `E0223` payload types); `match` checking —
      target must be an enum (`E0225`), arms exhaustive (`E0224` names the
      first missing variant), arm result types unified (`E0400`), unknown
      pattern variants `E0226`, duplicate enum/variant `E0221`. Enums are
      copy-free: they **move** under the M9 rule.
- [x] Interpreter: `Value::Enum(type, variant, payloads)`; match evaluates
      the target once and runs the first matching arm; payload bindings are
      immutable and arm-scoped.
- [x] IR: a plain enum value is one `Int` slot (the variant tag) — variant
      names lower to tag constants, `match` lowers to a branch chain
      comparing the tag against each variant in source order (`_` matches
      unconditionally), arm results store into a shared slot loaded at the
      merge block, and returning arms terminate without a merge jump. The
      validator, IR evaluator, and native codegen need **no** enum awareness.
- [x] Faithfulness tests: AST interpreter, IR evaluator, and native
      executables agree on enums + match (exhaustive match returning
      Strings, match returning variants, wildcard arms, move integration).
- [x] M10b: payload enums execute end-to-end (constructors `Circle(2.0)`
      build tag + payload slots at their layout positions; pattern bindings
      `Circle(r)` read the active variant's payload slots; enum params/
      args/returns expand field-wise through the M8 multi-value machinery;
      match-on-binding reads the tag from the binding's `$tag` slot).
- [x] M10.1: match guards (`pattern if condition => body`) — guard must be
      `Bool` (`E0400`), runs with pattern bindings in scope, and a false
      guard continues matching with later arms. Conservative exhaustiveness:
      guarded arms do not count as coverage, so an unguarded fallback is
      still required (`E0224` otherwise); only unguarded duplicate arms are
      `E0221`. Lowered as a plain branch (guard-false jumps to the next
      arm), so validator/codegen are unchanged.
- [x] M11: methods — `impl Type { fn method(self, ...) -> T { ... } }`
      (design: `docs/superpowers/specs/2026-12-21-methods-design.md`).
      `Type.method` desugars to a free function `Type__method` whose first
      parameter is the receiver's flattened field list (M7 struct layout /
      M10 enum tag+payload layout); `recv.method(args)` lowers to that call
      with receiver fields prepended. The receiver passes field-wise — a
      copy, never moved (ADR-0005). Works on structs, payload enums, and
      plain enums, including call-result receivers (`make().describe()`).
      Error codes: E0240 unknown method, E0241 method on non-compound,
      E0242 wrong arity, E0243 duplicate method in one impl, E0244
      desugared-name clash, E0245 unknown impl type. Codegen unchanged
      (methods are plain functions after desugaring). Faithfulness tests
      cover interpreter vs IR vs native.
- [x] M12: modules and imports (design:
      `docs/superpowers/specs/2026-12-21-modules-design.md`). `import name`
      at the top of a file loads `name.kyro` from the importing file's
      directory (breadth-first, transitive, diamond-safe); everything is
      public and used by plain name; imports must precede other top-level
      items (`E0200`); missing module `E0250`, import cycle `E0251`;
      cross-file duplicates surface as E0302-class errors through the
      existing checker. Spans carry a file index
      (`kyro_diagnostics::set_file`); diagnostics render against the right
      file via `render_files`. `kyro run/check/build` all accept multi-file
      programs. Faithfulness tests cover interpreter vs IR on imported
      functions and imported structs with methods.

- [x] M13: minimal monomorphizing generics (design:
      `docs/superpowers/specs/2026-12-21-generics-design.md`). `fn`/`struct`/
      `enum` declarations take `<A, B>` type parameters; type arguments are
      inferred from call arguments and field/constructor expressions (no
      type-argument syntax anywhere; generic types cannot appear in
      annotations). The checker solves each call site, clones and re-checks
      the body per instantiation under its substitution (mangled
      `name__T1__T2`), appends one concrete copy per distinct argument list
      for structs/enums (enum variants renamed `{Enum}__{Variant}`), and
      rewrites call/literal/constructor/pattern sites so downstream stages
      see only concrete types. Deduplicated per argument list. Errors:
      E0950 cannot infer type argument, E0951 wrong type-argument count,
      E0952 duplicate type parameter, E0953 unknown/out-of-scope type
      parameter. E0405/E0900 apply per instantiation. Faithfulness tests
      cover interpreter vs IR (identity, structs, Option match, recursion,
      two instantiations of one generic enum) and native codegen.
      `kyro-semantics::check_and_lower_program` is the pipeline entry that
      returns the materialized concrete program.
## Milestone 14 — String builtins (Phase 8, first slice) (done)

- [x] `upper`, `lower`, `trim` (`String` -> `String`) and `contains`,
      `starts_with`, `ends_with` (`(String, String)` -> `Bool`). ASCII
      byte-wise, matching the single-byte `Char` model; every returning
      builtin produces a fresh value (value semantics, like String `+`).
- [x] Statically typed in `kyro-semantics`'s `BUILTINS` table (arity `E0300`,
      argument types `E0404`, redefinition `E0302` all apply unchanged).
- [x] Interpreter and IR evaluator implement them through the shared
      `eval_builtin` helper; IR signature maps (lowering + validation)
      register the six new signatures.
- [x] Native codegen: runtime helpers byte-compiled once — ASCII fold loops
      for `upper`/`lower`, a two-scan trim, and `memcmp`-based
      `starts_with`/`ends_with`/`contains` (declared `memcmp` reused).
- [x] Tests at every layer: checker acceptance, IR faithfulness (both
      execution paths agree, including empty-string and composition
      cases), and a native output test with exact expected text.

- [x] Desktop Phase 0 (FFI): `extern fn name(params) -> type` declarations
      (no body — the symbol comes from a linked host library, e.g. the
      kyro-desktop staticlib's `kd_*` C ABI). Checker registers the
      signature and enforces FFI-safe types (`E0954`: params Int/Float/
      Bool/String one-way; returns Int/Float/Bool only); duplicates are
      `E0302`. The IR lowers extern signatures and validates extern calls;
      codegen emits LLVM `declare` and links the host library
      (`kyro_desktop.lib`, path auto-discovered or `KYRO_DESKTOP_LIB`;
      `E0802` when missing). `kyro run` on an extern program fails cleanly
      with `E0954` — externs require `kyro build`.

## Milestone 15 — Array `len` (Phase 8, second slice) (done)

- [x] `len(arr: Array<T>) -> Int` — element count. The checker special-cases
      `len` on arrays before the static builtin table (String `len` keeps its
      table entry); arity is `E0300`, non-array non-string arguments are
      `E0404`.
- [x] Interpreter and IR evaluator implement it through the shared
      `eval_builtin` helper; the IR validator derives the result type
      (`Int`) from the array argument, bypassing the Str-only signature.
- [x] Native codegen: arrays are `{ i64 len, elems... }`, so `len` compiles
      to a load of the header field — no runtime call.
- [x] Fixed a latent codegen bug the new test exposed: `String` array
      elements are pointers, but the array helpers stored them into `i64`
      slots without `ptrtoint`/`inttoptr` conversions at the store and
      read-back boundaries (`__arr_new`, `__arr_get`, `push`, `set`).
- [x] Tests at every layer: checker acceptance + arity/type errors, IR
      faithfulness (interpreter and IR agree on `len` of pushed/set arrays,
      including `String` elements), and a native output test with exact
      expected text.

## Milestone 16 — Array `contains` + `index_of` (Phase 8, third slice) (done)

- [x] `contains(arr, value) -> Bool` and `index_of(arr, value) -> Int`
      (first matching position, `-1` when absent). Element-generic like
      `push`/`set`; the checker validates the element argument against the
      array's element type (`E0404`) and arity (`E0300`). String `contains`
      (M14) keeps routing through the static builtin table — the IR
      validator now routes by the first argument's type, not the name.
- [x] Interpreter and IR evaluator share the `eval_builtin` arms; IR
      lowering derives the scalar result type (`Bool`/`Int`) from the call.
- [x] Native codegen: one runtime helper `kyro_arr_index_of(arr, value,
      is_str, str_value)` serves both builtins — i64 slot equality for
      scalar elements, `kyro_str_cmp` per element for String arrays.
      Contains compares the result against `-1`; `index_of` returns it.
- [x] Latent Float-array bug fixed in native codegen (same class as M15's
      Str bug): Float elements were stored as raw double registers into
      the i64 slots. All four element boundaries (`__arr_new` store,
      `__arr_get` read, `push`/`set` widening, and the new needle
      widening) now `bitcast` between `double` and `i64`.
- [x] Tests at every layer: checker acceptance + arity/type errors, IR
      faithfulness across Int/String/Float arrays, and a native test with
      exact expected output (including the Float roundtrip that pins the
      bitcast fix).

## Milestone 17 — Array `reverse` (Phase 8, fourth slice) (done)

- [x] `reverse(arr: Array<T>) -> Array<T>`: a NEW array with the elements
      in reverse order (value semantics — the input is untouched).
      Element-generic; the checker joins the shared array-helper special
      case (`len`/`contains`/`index_of`/`reverse`), arity `E0300`, and the
      result type is the array's own type.
- [x] Interpreter and IR evaluator share the `eval_builtin` arm (clone,
      `Vec::reverse`, rewrap); IR lowering returns the array type from the
      first argument, and the validator treats it as a 1-arg array builtin.
- [x] Native codegen: one runtime helper `kyro_arr_reverse(arr)` — a fresh
      `kyro_arr_new` object plus a reverse-order i64 slot copy (elements
      move as raw slots, no per-type widening needed). Dispatch arm before
      the string/`len` arms.
- [x] Tests at every layer: checker acceptance (Int/Float/String arrays)
      + arity errors, IR faithfulness (order, input untouched, Str/Float
      elements, `len(reverse(a))` composition), and a native test with
      exact expected output.

## Milestone 18 — Math `pow` + `round` (Phase 8, fifth slice) (done)

- [x] `pow(x: Float, y: Float) -> Float` and `round(x: Float) -> Float`,
      following the static-signature path (`sqrt`/`floor`/`ceil` style):
      one `BUILTINS` table row, an `eval_builtin` arm (`f64::powf`/`f64::round`),
      IR signatures in lowering and validation, and LLVM intrinsics
      (`llvm.pow.f64`, `llvm.round.f64`) declared next to the existing float
      intrinsics. `round` is round-half-away-from-zero (Rust `f64::round`),
      not IEEE-754 roundTiesToEven — documented in the spec.
- [x] Latent bug fixed: unary minus on a `Float` emitted `sub double 0, x`
      (illegal integer constant for a double). Unary negation now emits
      `fneg double` for float operands.
- [x] Tests at every layer: checker acceptance, IR faithfulness (including
      `pow(9.0, 0.5) == sqrt(9.0)` and negative rounding), and a native test
      with exact expected output (which exposed the float-negation bug).

## Milestone 19 — String `split` + `join` (Phase 8, sixth slice) (done)

- [x] `split(s: String, sep: String) -> Array<Str>` and
      `join(arr: Array<Str>, sep: String) -> String` — the string↔array
      bridge. Static-signature path: `BUILTINS` rows (returning
      `Array<Str>`, the first builtin with an array result type),
      `eval_builtin` arms (empty separator is `E0402`; join maps
      non-string elements through their display form defensively),
      IR signatures for lowering and validation, and two runtime
      helpers: `kyro_str_split` (count scan + fill scan building
      NUL-terminated parts into an array object) and `kyro_arr_join`
      (size pass + copy pass).
- [x] Value semantics throughout: `split` and `join` always return fresh
      heap objects; the inputs are untouched.
- [x] Tests at every layer: checker acceptance (split results index and
      push like any `Array<Str>`; arity `E0300`, argument and element
      types `E0404`), IR faithfulness (AST and IR paths agree, including
      empty parts, `join([])`, composition with `push`, and the
      empty-separator `E0402` error parity), and a native test with
      exact expected output.

## Milestone 20 — String `find` + `replace` (Phase 8, seventh slice) (done)

- [x] `find(s: String, needle: String) -> Int` (first byte offset or
      `-1`; empty needle matches at `0`) and
      `replace(s, from, to) -> String` (every non-overlapping
      occurrence, left to right; empty `from` copies the input).
      Static-signature path: `BUILTINS` rows, `eval_builtin` arms,
      IR signatures for lowering and validation, and two runtime
      helpers: `kyro_str_find` (memcmp scan) and `kyro_str_replace`
      (two passes: count matches to size the output, then fill).
- [x] Native `split` now panics with the interpreter's exact `E0402`
      message on an empty separator (it previously returned one part),
      via a new shared `kyro_panic_msg` helper — native behavior stays
      aligned with the interpreter's diagnostics.
- [x] Tests at every layer: checker acceptance (results compose; arity
      `E0300`, argument types `E0404`), IR faithfulness (AST and IR
      paths agree across needle/edge cases including empty strings and
      shrinking replacements), and a native test with exact expected
      output.

## Milestone 21 — Array `sum` (Phase 8, eighth slice) (done)

- [x] `sum(arr: Array<Int>) -> Int` and `sum(arr: Array<Float>) -> Float`
      — element-generic like `len`/`reverse`: the checker special case
      dispatches on the first argument's element type (non-numeric
      elements are `E0404`), the result type follows the element.
      Empty arrays sum to `0` / `0.0`.
- [x] Interpreter: checked Int accumulation (`E0402` on overflow, like
      `+`) and raw f64 Float accumulation.
- [x] Native codegen: two runtime helpers (`kyro_arr_sum_int`,
      `kyro_arr_sum_float`) — Float elements are stored as their i64
      bits and read back with a bitcast.
- [x] Name resolution stays checker-consistent: a user `fn sum` (e.g.
      over a struct) takes the normal call path — lowering routes by
      whether the name is user-defined, not just by name. This fixed a
      regression where `sum(p: Point)` lost its struct-argument
      expansion (native printed a garbage register instead of the
      fields' sum).
- [x] Tests at every layer: checker acceptance (arity, non-numeric
      elements, user-`sum` shadowing), IR faithfulness (AST and IR paths
      agree, including push/set composition), and a native test with
      exact expected output.

## Milestone 22 — Array `min`/`max` (Phase 8, ninth slice) (done)

- [x] `min(arr: Array<Int|Float>)` and `max(arr: Array<Int|Float>)`
      returning the element type — extends the existing scalar
      `min(a, b)`/`max(a, b)` builtins by first-argument type (the same
      overload pattern as `len` on String vs Array). Non-numeric
      elements are `E0404`; an empty array is `E0402` (no element to
      return). Redefining `min`/`max` stays `E0302`.
- [x] Interpreter: a shared `min_max_of` fold (`Ordering::Less` for min,
      `Greater` for max), reusing the E0402 empty-array contract.
- [x] Native codegen: one helper per element type with a direction flag
      (`kyro_arr_minmax_int`/`kyro_arr_minmax_float`, icmp/fcmp on
      bitcast values); the empty-array branch panics with the E0402
      message via the shared `kyro_panic_msg` helper, keeping native
      behavior aligned with the evaluator.
- [x] Tests at every layer: checker acceptance (Int/Float arrays, arity,
      non-numeric elements, scalar builtins intact), IR faithfulness
      (AST and IR paths agree, including scalar+array calls in one
      expression), and a native test with exact expected output.

## Milestone 23 — Array `slice` (Phase 8, tenth slice) (done)

- [x] `slice(arr: Array<T>, start: Int, length: Int) -> Array<T>` — a NEW
      array of `length` elements starting at `start` (value semantics;
      the input is untouched). Out-of-bounds start or length is `E0232`,
      the same contract as indexing and `set`; zero-length slices are
      valid. Checker joins the shared array-helper special case (arity 3,
      Int argument types `E0400`); result type is the input array type.
- [x] Interpreter: bounds check then a range copy of the `Rc` contents.
      Native codegen: `kyro_arr_slice` (bounds check, `kyro_arr_new`,
      phi-loop copy of raw i64 slots — no per-type widening needed), with
      the out-of-bounds branch panicking via `kyro_panic_msg` so native
      behavior matches the evaluator's `E0232`.
- [x] Tests at every layer: checker acceptance (Int/Float/String arrays,
      arity, non-Int args), IR faithfulness (AST and IR paths agree,
      including composition with `len`/`sum` and error parity on the
      out-of-bounds `E0232`), and a native test with exact expected
      output.

## Milestone 24 — Array `sort` (Phase 8, eleventh slice) (done)

- [x] `sort(arr: Array<T>) -> Array<T>` — a NEW array with the elements
      in ascending order (value semantics; the input is untouched).
      Int/Float/Str elements order naturally; Bool/Char sort through
      their widening (false < true, code-point order). Checker joins
      the shared array-helper special case (arity 1, result is the
      input array type, non-comparable element types are `E0404`).
      Like `sum`, `sort` is a special-case name rather than a table
      builtin, so a user function named `sort` still wins when no
      array argument is passed.
- [x] Interpreter: type check then `sort_by` over the `Rc` contents
      (Int `cmp`, Float `partial_cmp`, Str byte order). Native codegen:
      three selection-sort helpers — `kyro_arr_sort_int` (raw i64 slot
      moves; Bool/Char ride it via their zext order),
      `kyro_arr_sort_float` (bits loaded then `bitcast` to double,
      since IEEE bits do not order as integers), and `kyro_arr_sort_str`
      (`kyro_str_cmp` on `inttoptr`'d slots) — each copies the array
      first and sorts the copy in place.
- [x] Tests at every layer: checker acceptance (Int/Float/String,
      arity, Bool elements rejected, scalar `min(3, 5)` still works,
      user `fn sort` still checks), IR faithfulness (AST and IR paths
      agree: unsorted/already-sorted/duplicates/negatives, Float and
      Str arrays, composition with `len`/`sum`), and a native test with
      exact expected output.

Further milestones are deliberately left coarse until the memory model
decision (see `memory-model.md`) is made.

## Milestone 25 — Array `first`/`last` (Phase 8, twelfth slice) (done)

- [x] `first(arr: Array<T>) -> T` and `last(arr: Array<T>) -> T` — the
      boundary element. Element-generic special-case names (like
      `sum`/`sort`: user functions may shadow them). Empty arrays are a
      runtime error (`E0402`), matching `min`/`max`'s empty rule.
- [x] Checker joins the shared array-helper special case (arity 1, result
      is the element type); interpreter arms return `items.first()/last()`
      with the `E0402` error; IR lowering/validation register the element
      result type.
- [x] Native codegen: one `kyro_arr_edge_{int,float,str}` helper per
      element read-back (direction flag picks first vs last; empty panics
      via the shared `kyro_panic_msg`). Bool/Char narrow through
      `trunc` at the call site; Float/Str read back through
      bitcast/inttoptr.
- [x] Tests at every layer: checker acceptance (composition with
      `sort`/`reverse`, arity, shadowing), IR faithfulness (all five
      element types, single-element arrays, plus the empty-`E0402` error
      parity via a zero-length `slice`), and a native test with exact
      expected output.

## Milestone 26 — String `substring` (Phase 8, thirteenth slice) (done)

- [x] `substring(s: String, start: Int, count: Int) -> String` — a fresh
      string holding `count` characters from `start` (bytes, matching the
      single-byte `Char` model). Static-signature path: one `BUILTINS`
      row, an `eval_builtin` arm, IR signatures for lowering and
      validation, and a runtime helper `kyro_str_substring` (bounds
      check → malloc → memcpy → NUL).
- [x] Bounds contract matches the array `slice`: negative `start`/`count`
      or `start + count` past the end panics `E0232` on every execution
      path (interpreter, IR evaluator, native).
- [x] Tests at every layer: checker acceptance (arity `E0300`, argument
      types `E0404`, composition with `find` and `+`), IR faithfulness
      (edges: zero length, whole string, `find`-offset composition, plus
      the out-of-bounds error parity), and a native test with exact
      expected output.

## Milestone 27 — String `repeat` + `pad_left`/`pad_right` (Phase 8, fourteenth slice) (done)

- [x] `repeat(s: String, n: Int) -> String` and
      `pad_left`/`pad_right(s: String, width: Int, fill: String) ->
      String` — fresh strings (value semantics), ASCII byte-wise like
      the rest of the string builtins. Static-signature path: `BUILTINS`
      rows, `eval_builtin` arms (`repeat` with a negative count is
      `E0402`; empty `fill` is `E0402`; `width <= len(s)` copies `s`),
      IR signatures for lowering and validation, and two runtime
      helpers: `kyro_str_repeat` (n memcpys into one buffer) and
      `kyro_str_pad` (one shared helper with an `%right` flag — cyclic
      fill bytes via `srem`, body copied first or last by side).
- [x] Tests at every layer: checker acceptance (arity `E0300`, argument
      types `E0404`), IR faithfulness (counts 0/1/n, cyclic fills
      `"-="`/`"ab"`, width <= len, composition), the negative-count
      error parity, and a native test with exact expected output.

## Milestone 28 — Float `abs` + `trim_start`/`trim_end` (Phase 8, fifteenth slice) (done)

- [x] `abs(x: Float) -> Float` — an overload of the existing Int `abs`,
      resolved by argument type (the `min`/`max` scalar-vs-array pattern).
      Checker: a Float first argument takes the Float overload before the
      `BUILTINS` table is consulted; interpreter gets an `f64::abs` arm;
      the IR derives the result type from the argument in both lowering
      and validation; native codegen emits `llvm.fabs.f64` (the
      declaration already existed for other float intrinsics).
- [x] `trim_start(s)` / `trim_end(s)` — one-sided trims, ASCII
      byte-wise like `trim`. Table builtins with fresh-result value
      semantics; native helpers reuse `kyro_is_space` with a single scan
      each (trim_start skips the lead, trim_end stops at the last
      non-space byte; all-whitespace input yields `""`).
- [x] Tests at every layer: checker acceptance (Float `abs` accepted,
      Int `abs(-1.5)` E0404 behavior preserved via the table), IR
      faithfulness (both execution paths agree on negative/positive
      floats, mixed whitespace, no-op trims, all-whitespace to empty),
      and a native test with exact expected output.

## Milestone 29 — Array `insert`/`remove` (Phase 8, sixteenth slice) (done)

- [x] `insert(arr: Array<T>, index: Int, value: T) -> Array<T>` and
      `remove(arr: Array<T>, index: Int) -> Array<T>` — the rest of the
      mutation family after `push`/`set`. Value semantics throughout;
      bounds are `E0232` (insert accepts 0..=len, remove 0..=len−1).
      Checker: both route through `check_array_builtin` (arity, Int
      index, element-type checks alongside `push`/`set`); interpreter:
      `Vec::insert`/`Vec::remove` on a cloned `Rc`; IR: element-generic
      lowering/validation with `array_ty` results; native: two helpers
      (`kyro_arr_insert` shifts right with a hole-fill copy loop,
      `kyro_arr_remove` shifts left via a per-slot +0/+1 select).
- [x] Native bugs found and fixed during testing: `kyro_arr_remove`'s
      source-offset select picked the INDEX instead of the shift step
      (reading `src[k+index]` instead of `src[k+1]`), corrupting every
      shifted read; `kyro_arr_insert`'s skip block also dropped the
      element at the hole (fixed to store the value and the shifted
      element, advancing the destination by two). Both diagnosed by
      reading the generated `.ll` and comparing against the AST output.
- [x] Tests at every layer: checker acceptance (arity `E0300`, index
      `E0400`, element `E0404`, insert-at-len appends), IR faithfulness
      (shift behavior in both directions, input untouched, Float/Str
      elements, composition, out-of-bounds `E0232` error parity), and a
      native test with exact expected output.

## Milestone 30 — String `char_at`/`code_at` (Phase 8, seventeenth slice) (done)

- [x] `char_at(s: String, index: Int) -> Char` and
      `code_at(s: String, index: Int) -> Int` — bounds-checked single-byte
      reads (the inverse direction of `chr`). Out-of-range indexes are
      `E0232`. Static-signature path: table rows, `eval_builtin` arms,
      IR signatures for lowering/validation, and native helpers
      `kyro_str_char_at` (returns i8) / `kyro_str_code_at` (zext to i64).
- [x] Codegen fix: the binary-compare arm emitted `icmp eq i64` on Char
      (i8) registers; Char operands are now zext'd to i64 before integer
      comparisons (Bool keeps its own i1 arm, Str the string-compare arm).
- [x] Tests at every layer: checker acceptance (`chr(code_at(...))`
      round-trip, arity `E0300`, argument types `E0404`), IR faithfulness
      (Char concat, code arithmetic, substring composition, out-of-bounds
      `E0232` error parity), and a native test with exact expected output.

## Milestone 31 — String `to_int`/`to_float` (Phase 8, eighteenth slice) (done)

- [x] `to_int(s: String) -> Int` and `to_float(s: String) -> Float` —
      parse a string into a number. Contract on every execution path:
      surrounding whitespace is skipped, then the whole remainder must
      parse (trim + strict parse); anything else yields `0`/`0.0`.
      Checker: `BUILTINS` rows; interpreter: `trim().parse().unwrap_or`;
      IR: signatures for lowering and validation.
- [x] Native codegen delegates to the CRT: `strtol` (base 10) and
      `strtod` with an end-pointer check — the parse must consume up to
      NUL or whitespace. Two lessons baked in: hand-rolled phi-loop
      parsers crashed clang 17's X86 selection-DAG pass (reproducible
      on a minimal extracted module), and win64 `long` is 32 bits, so
      `strtol` is declared `i32` and sign-extended to `i64`.
- [x] Whitespace contract aligned across all three paths after testing
      exposed a divergence (AST trimmed and parsed, the first native
      draft voided on leading spaces).
- [x] Tests at every layer: checker acceptance (arity `E0300`, argument
      types `E0404`), IR faithfulness (whole-string parses, negatives,
      garbage voids, whitespace, composition), and a native test with
      exact expected output.

## Milestone 32 — Array `concat` (Phase 8, nineteenth slice) (done)

- [x] `concat(a: Array<T>, b: Array<T>) -> Array<T>` — `a`'s elements
      followed by `b`'s, both inputs untouched. Checker: routed through
      `check_array_builtin` only when the first argument is an array
      (a user function named `concat` resolves normally — the sum/sort
      special-case lesson); element types must agree (`E0404`) and the
      second argument must be an array (`E0233`).
- [x] Interpreter: `Vec` clone + `extend`; IR: element-generic lowering
      and validation with `array_ty` results; native: a two-memcpy
      runtime helper (`kyro_arr_concat`) — raw i64 slot copies, no
      per-type widening.
- [x] Tests at every layer: checker acceptance (composition, arity,
      element mismatch, user-fn shadowing), IR faithfulness (Int/Float/
      Str elements, inputs untouched, slice-empties, sum/sort
      composition), and a native test with exact expected output
      (passed first run).

## Milestone 33 — String move semantics (done)

- [x] `String` joins the move rule: `moves()` now accepts Struct, Enum,
      AND String (ADR-0005: compound/heap-owning values move; Int/Float/
      Bool/Char/Unit stay Copy). A string binding used after a move is
      `E0900` — same machinery as structs: marked at `let` initializers,
      assignment values (assignment revives the binding), `return`
      values, and user-function call arguments.
- [x] Ergonomics decision (design doc approved by the user): reads are
      implicit copies at the consumers. `print`, string `+` concat, all
      string builtins (`len` through `to_float`), comparisons, and
      string-typed struct/enum/array payloads are read-only — they copy
      the value and the binding stays usable. Call-argument marking is
      gated to user functions: table builtins are not in `functions`,
      externs and `print` are excluded explicitly.
- [x] No `copy()` builtin, no drop order, no partial moves or borrows
      this slice (per the design doc; borrows remain ADR-0005's
      escalation path if read-copy ergonomics ever cost too much).
- [x] Tests: `string_moves_are_enforced` — legal moves (let/assign/
      user-call/return), `E0900` use-after-move in all four positions,
      the full read-only consumer list, `var` revival, and strings as
      read-only struct-field and array-element payloads.
- [x] Docs: language spec §6 move section, memory model "what is true
      today", this section, project status.

## Milestone 34 — Drop order (memory model) (done)

- [x] Heap-owning bindings (`String` today) drop at scope exit in reverse
      declaration order, and before `return`, `break`, and `continue`.
      The design (approved 2026-12-22) is ADR-0005's ownership core made
      real: static drops computed by the IR lowerer (which re-derives the
      owning bindings from let types and user-fn parameters — no checker
      transport needed), real `free` calls in native codegen, and no
      change to interpreter/evaluator semantics (their values are
      owned/Rc).
- [x] The IR carries an explicit `Drop { value, ty }` instruction so all
      three execution paths share the semantics; the validator checks
      the type; the evaluator treats it as a no-op.
- [x] Uniqueness on the native path: every String binding is bound
      through a lowering-internal `str_copy` call (→ `kyro_str_copy`)
      unless the value is already a fresh owned allocation, and `var`
      assignment drops the old buffer before overwriting. This is what
      makes `free` safe — literals are copied off static data, rebinding
      never aliases. `return name` moves the slot's buffer out and is
      excluded from the return-path drops.
- [x] Scope call (ponytail): aggregates (`Array<Str>`, structs with
      string fields) and unbound expression temporaries are deferred —
      array/struct elements share buffers through shallow copies, so
      deep ownership needs element-level copies first (M35).
- [x] Tests: IR faithfulness for drops at plain/loop/conditional scope
      exits and early returns (`drops_run_at_scope_exit`), aliasing
      patterns (`string_copy_on_rebind_stays_faithful`), a native
      drop-pressure test (50 iterations of bind/rebind/concat through a
      loop, functions consuming strings — runs to completion with exit 0
      and matches the interpreter), and the full existing suite (372
      tests) unchanged — drops are invisible except through memory
      behavior.

## Milestone 35a — Element-level unique copies (done)

- [x] A `String` crossing into storage it does not own is copied at the
      boundary, all in the IR lowerer (type-driven: only Str registers are
      copied, via the lowering-internal `str_copy`; no new IR ops, no
      validator/codegen changes). Entry points: array literals and
      `push`/`set`/`insert` element args, struct and enum-payload fields
      (let, whole-struct assign, `FieldAssign`, constructor binding, struct
      argument expansion), and arguments to user functions taking a
      `String` parameter (`ParamKind::Base` now carries the param type).
      This fixes three latent native-path bugs found while designing:
      array/struct entry shared a binding's buffer (use-after-free at the
      binding's scope drop), and a `String` argument to a user call freed
      the caller's live buffer (double free — M34's native test had this
      path only in dead code).
- [x] Assignment copy-before-drop: a String `var` assignment computes its
      unique copy before dropping the old buffer (self-assignment
      `s = s` and field-sharing sources are safe).
- [x] Scope-exit double drop fixed: `emit_scope_drops` no longer emits a
      second drop pass when the block is already terminated (Return's
      `emit_all_drops` drops first, then the scope-exit pass dropped the
      same buffers again — latent since M34, invisible to the IR evaluator
      where Drop is a no-op, and fatal in native).
- [x] Aggregates themselves (array tables, struct field slots) are still
      not dropped (bump-arena): inner strings leak, which is safe. Deep
      ownership (dropping aggregate contents) remains future work.
- [x] Tests: IR faithfulness for aggregate ownership
      (`aggregate_string_ownership_stays_faithful`) and String arguments
      through loops/literals/array elements
      (`string_args_to_user_calls_stay_faithful`), a native
      aggregate-ownership test (50-iteration loop building arrays and
      structs from bindings, String args, `push` chains — exit 0, matches
      the interpreter), full workspace suite 375 green.

## Milestone 35b — Deep ownership for field strings (done)

- [x] `String` field slots of struct bindings and struct parameters now
      drop at scope exit like top-level String bindings (registered in
      `drop_scopes` as qualified `name.field` slots). A struct parameter
      receives unique copies from the caller (M35a's `expand_struct_arg`),
      so the callee's field drops are sound. Enum payload strings drop
      with their match binding, which already owns a unique copy.
- [x] Copy-before-drop for field writes: `FieldAssign` and whole-struct
      assignment compute the incoming value's unique copy before loading
      and dropping the old field buffer (self-assign `p.name = p.name`
      is safe).
- [x] Field-wise move tracking at return: `return struct_var` moves the
      struct's string field slots out raw (excluded from the return-path
      drops); returned field buffers stay valid for the caller, who
      re-copies them into its own binding via M35a boundary copies.
- [x] Arrays remain bump-arena (their table and inner strings leak, which
      is safe) — array-table drops are the next slice (M35c).
- [x] Tests: IR faithfulness for struct field ownership
      (`struct_field_string_ownership_stays_faithful`) and struct returns
      with payload enums
      (`struct_return_and_payload_enum_ownership_stay_faithful`), a
      native field-drop test (50-iteration drop-pressure loop with
      struct lets, field assigns, self-assign, twins, struct params and
      returns, and enum payloads — exit 0, matches the interpreter),
      full workspace suite 378 green.

## Milestone 35c — Array-table drops (done)

- [x] Array bindings drop their table at scope exit (registered in
      `drop_scopes` like Strings), with copy-before-drop on reassignment.
      The table record `{len, elems[len]}` is freed; element buffers stay
      bump-arena — every builtin (`push`, `sort`, `concat`, `slice`, ...)
      builds a fresh table and shares element words across tables, so
      freeing elements would double-free.
- [x] Unique-handle copies at boundaries: the new lowering-internal
      `arr_copy` call (shallow table copy, no-op in the evaluator,
      `kyro_arr_copy` native helper). Applied on let/assign from a
      non-fresh source; fresh sources skip the copy — array literals,
      `split`, and the value-returning builtins (`push`, `set`, `slice`,
      `sort`, `reverse`, `insert`, `remove`, `concat`) produce tables no
      other slot owns.
- [x] `Array<T>` parameters: callers hand unique handles to the callee,
      which drops the parameter at function exit. Struct fields of array
      type drop at scope exit (M35b registration generalized to all
      heap-owning field types); `return struct_var` moves array fields
      out raw like string fields.
- [x] Element strings read out of a table (`arr[0]`, `push(arr, s)`,
      struct fields) still cross boundaries through M35a `str_copy`, so
      table drops and element escapes stay independent.
- [x] Tests: IR faithfulness for array-table ownership under builtins
      pressure (`array_table_ownership_stays_faithful`), error parity
      under drop pressure (`array_table_ownership_error_parity`), and a
      native drop test (50-iteration loop over `Array<Str>` and
      `Array<Int>` with push/sort/slice/concat/param/return — exit 0,
      matches the interpreter), full workspace suite 381 green.

## Milestone 35d — Read-copy cost measured (done)

- [x] Added `string-pass` and `array-pass` suites to the bench harness
      (`crates/kyro-codegen-llvm/examples/bench.rs`): a `String` /
      `Array<String>` passed to a user function twice per iteration.
- [x] Result (native release, 300k iterations, median of 5): string copy
      ≈ 220 ns per boundary copy, table copy ≈ 250 ns; `string-pass` runs
      ~5× and `array-pass` ~6× slower than the int-only `arith-loop`.
- [x] Conclusion: ADR-0005's escalation condition ("if measuring shows
      copies must be eliminated") is met. Read-only borrow ergonomics is
      now the top memory-model follow-up; its design (borrow syntax vs.
      regions, static vs. dynamic enforcement) needs language-level input
      before implementation — recorded in `memory-model.md`.

## Milestone 36a — Borrowed parameters (done)

- [x] `&Type` parameter annotations (e.g. `fn consume(s: &String)`,
      `fn head(items: &Array<String>)`): read-only views of the caller's
      value. Lexer gained `&` (parameter type position only — E0200
      elsewhere); parser folds `&` into the annotation; checker resolves
      the inner type and records the borrow.
- [x] Semantics: assigning to a borrowed parameter is E0905, returning
      one is E0906, and arguments bound to `&T` parameters do not move
      (the caller keeps using the value; owned parameters still move per
      the M27 rule).
- [x] Lowering/codegen: call sites emit no `str_copy`/`arr_copy` for
      borrowed arguments and the callee registers no drop — the boundary
      copy disappears. Interpreter, validator, and native backend needed
      no further changes (IR is the contract).
- [x] Measured payoff (bench, 300k iterations): borrowed `string-pass`
      195 ms vs owned 518 ms median — **2.7× faster** with identical
      output.
- [x] Tests: 9 new (checker E0905/E0906/move-exemption/`&`-position,
      IR faithfulness for `&String`/`&Array<String>`/pass-through, native
      200-iteration drop-pressure). Full suite 393 green.

## Milestone 37 — File I/O builtins (done)

- [x] Four whole-file builtins: `read_file(path) -> String` (missing or
      unreadable file is runtime error E0802), `write_file(path,
      contents) -> Bool` (create/truncate; `false` when the file cannot
      be opened), `append_file(path, contents) -> Bool` (create-if-needed,
      never truncates), `file_exists(path) -> Bool`. Arguments are
      read-only consumers (no move rule involvement).
- [x] All four backends: checker signature table, interpreter
      (`std::fs`), IR lowering + validator tables, and native codegen
      (libc `fopen`/`fread`/`fwrite`/`fclose` helpers in the runtime IR;
      `fclose(NULL)` guarded — it is a fastfail UB on Windows).
- [x] Tests: interpreter roundtrip/append/exists/E0802 (+4), IR
      faithfulness AST-vs-IR parity incl. filesystem-state reset between
      engines (+1), native write+append+read+exists roundtrip (+1). Full
      suite 400 green.

## Milestone 38 — Directory listing (done)

- [x] `read_dir(path: String) -> Array<Str>`: the entry names of a
      directory, sorted, `.` / `..` skipped (dotfiles kept). Missing or
      unreadable directory is runtime error E0802. Read-only consumer
      like the other file builtins.
- [x] All four backends: checker signature table, interpreter
      (`std::fs::read_dir` + sort), IR lowering + validator tables, and
      native codegen (`FindFirstFileA`/`FindNextFileA`/`FindClose` +
      `qsort` in the runtime IR — two-pass count/fill over the same
      handle, `WIN32_FIND_DATAA::cFileName` at offset 44).
- [x] Tests: interpreter sorted-listing/E0802 (+2), IR faithfulness
      parity (+1), native roundtrip (+1). Full suite 404 green.

## Milestone 39 — Environment and file management (done)

- [x] `env_get(name: String) -> String`: the environment variable's
      value, `""` when unset (no error path). `remove_file(path:
      String) -> Bool`: deletes a file, `false` when it does not exist
      or cannot be deleted.
- [x] All four backends: checker signature table, interpreter
      (`std::env::var` / `std::fs::remove_file`), IR lowering +
      validator tables, native codegen (`getenv` with NULL→"" mapping,
      C `remove`).
- [x] Tests: interpreter set/unset + remove roundtrip (+2), IR
      faithfulness parity (+1), native roundtrip (+1). Full suite
      408 green. Interpreter tests now isolate their temp dirs per
      test thread (parallel tests shared one path before).

Further milestones are deliberately left coarse; the next memory-model
candidates (no `&mut`, no returned borrows, no field borrows) and
Phase 10 traits/closures await design input.

## Milestone 40 — Time builtins (done)

- [x] `now_unix() -> Int` (seconds since the epoch), `now_ms() -> Int`
      (milliseconds since the epoch), `sleep_ms(ms) -> Unit` (negative
      sleeps are clamped to nothing, no error). Wall-clock reads for
      logs, unique names, and simple timing.
- [x] All four backends: checker signature table, interpreter
      (`SystemTime`/`thread::sleep`), IR lowering + validator tables,
      and native codegen (`_time64` helper; `_ftime64_s` FILETIME
      rebased to the Unix epoch; Win32 `Sleep`).
- [x] Tests: interpreter sanity (+1), IR faithfulness shape parity
      (+1), native shape roundtrip (+1). Full suite 411 green.

Further milestones are deliberately left coarse; the next memory-model
candidates (no `&mut`, no returned borrows, no field borrows) and
Phase 10 traits/closures await design input.
