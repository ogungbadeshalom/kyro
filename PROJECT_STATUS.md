# Project Status

Last updated: 2026-12-23

## Current milestone

**Milestone 40 — time builtins: complete** (M14 string
builtins, M15 array `len`, M16 searches, M17 reverse, M18 `pow`/`round`, M19
`split`/`join`, M20 `find`/`replace`, M21 `sum`, M22 `min`/`max`, M23
`slice`, M24 `sort`, M25 `first`/`last`, M26 `substring`, M27
`repeat`/`pad_left`/`pad_right`, M28 float `abs` + one-sided trims, M29
`insert`/`remove`, M30 `char_at`/`code_at`, M31 `to_int`/`to_float`, M32
`concat`, M33 string move semantics, M34 drop order, M35a element-level
copies, M35b field-string drops, M35c array-table drops, M35d copy-cost
measurement, M36a borrowed parameters, M37 file I/O, M38 read_dir,
M39 env_get/remove_file, M40 time —
twenty stdlib slices plus six post-ADR-0005 memory-model slices).
Kyro programs can now touch the filesystem, environment, and clock:
`read_file` (whole file, E0802 when unreadable),
`write_file`/`append_file` (return success), `file_exists`, `read_dir`
(sorted `Array<Str>` of names, E0802 when unreadable), `env_get` (`""`
when unset), `remove_file` (Bool), `now_unix`/`now_ms` (wall-clock
timestamps), and `sleep_ms` (clamped) — all working identically in the
interpreter, IR evaluator, and native builds. `&Type` parameters (M36a)
remain read-only views with no boundary copy; the borrowed string-pass
bench runs 2.7× faster than the owned one (195 ms vs
518 ms, 300k iterations). Phase 8 tooling is also shipped:
`kyro new --desktop` scaffolds a windowed app and `kyro dev` gives a
save-to-rebuild hot-reload loop.
`kyro new --desktop <dir>` scaffolds a windowed app (kd_* externs,
event loop, animated draw) that passes `kyro check` and compiles with
`kyro build` to a native exe against the kyro-desktop host library.
Next: continue stdlib growth (dir listing, env vars, more math), or the
next language feature (Phase 10 traits/closures, `&mut` borrows) — each
needs design input.

## Completed features

- Rust workspace with nine crates: `kyro-diagnostics`, `kyro-lexer`,
  `kyro-ast`, `kyro-parser`, `kyro-semantics`, `kyro-interpreter`, `kyro-ir`,
  `kyro-codegen-llvm`, `kyro-cli`.
- Lexer: keywords, reserved keywords, identifiers, `Int`/`Float`/`String`/
  `Char` literals with escapes, operators, punctuation, newline tokens, line
  comments, spans, and lexical diagnostics (E0100–E0106).
- Parser: functions with parameters and return types, `let`/`var` with
  optional annotations, assignment, field assignment (`c.x = v`), `return`,
  `if`/`else if`/`else`, `while`, `for ... in` integer ranges, `break`,
  `continue`, calls, struct declarations, struct literals, postfix field
  access, enum declarations, the `match` expression with `=>` and the `_`
  wildcard, grouping, unary and binary operators with precedence, newline
  handling, and brace-aware error recovery (E0200–E0203).
- Diagnostics: coded errors with file:line:column, source line, caret span,
  and `help:` lines; rendered by the CLI.
- Static semantics (`kyro-semantics`): name resolution with block scoping and
  shadowing, duplicate function/parameter detection, `print` and builtin
  redefinition rejection, type resolution and checking of annotations,
  operands, conditions, arguments, and return values, return-path analysis
  for non-`Unit` functions, `main` signature validation, arity checks, and
  immutable-assignment detection (E0001, E0300–E0303, E0400, E0403–E0406,
  E0500). `break`/`continue` outside a loop are rejected with `E0202`; `for`
  range bounds must be `Int` (E0400), and the loop variable is immutable and
  scoped to the body. All three loop forms (`while`, `for`, `loop`) are
  checked.
- Built-in functions: `abs`, `min`, `max` (`Int`), `sqrt`, `floor`, `ceil`,
  `pow`, `round` (`Float`; `round` is half-away-from-zero), `len`
  (`String` -> `Int`), `chr` (`Int` -> `Char`), and the
  string builtins `upper`, `lower`, `trim` (`String` -> `String`, fresh
  result, input untouched) and `contains`, `starts_with`, `ends_with`
  (`(String, String)` -> `Bool`), statically typed and checked by
  `kyro-semantics`, executed by the interpreter and the IR evaluator, and
  lowered through the IR to native code (inline `select`/`icmp` for `Int`
  builtins, LLVM intrinsics for `sqrt`/`floor`/`ceil`, runtime helpers for
  the string builtins: byte-wise `memcmp` searches and ASCII fold/trim
  loops; string helpers are ASCII-only, matching the single-byte `Char`
  model).
- Structs (Milestone 7): `struct` declarations with base-type fields,
  struct literals, field access (`p.x`), field assignment (`c.x = v`) on
  `var` bindings, structs as parameters and struct-typed variables with
  field-wise copy semantics. Checked statically by `kyro-semantics`
  (E0210–E0215, E0001, E0403, E0404); the interpreter carries
  `Value::Struct`; the IR flattens every struct to one slot per field
  (`p.x`), struct parameters expand to per-field parameters, and struct
  arguments expand field-wise at call sites, so the validator and the
  LLVM backend work unchanged. Struct-returning functions (Milestone 8):
  a struct return is one IR value per field, calls get one target per
  field, callers bind results field-wise, `make(3, 4).x` works directly,
  and native codegen passes multi-field returns as an LLVM aggregate.
- Move rule (Milestone 9): struct bindings have one owner (ADR-0005 value
  semantics). Moves happen at `let q = p`, whole-struct assignment,
  struct-typed argument passing, and struct `return`; using a moved binding
  is the compile-time error `E0900` with a help line. Field reads/assignment
  do not move; copy types never move; fresh assignment to a `var` revives
  the binding. Verified by positive and negative tests, and by the CLI
  (`kyro check` renders E0900 with source location and caret). Enums move
  under the same rule (Milestone 10). String move semantics (Milestone 33):
  `String` joins the move rule — heap-owning values move at `let`/assign/
  `return`/user-function arguments (`E0900` on use after move), while
  `print`, concat, all string builtins, comparisons, and string-typed
  payloads take implicit read-copies (binding stays usable). Drop order
  (Milestone 34): String bindings drop at scope exit in reverse
  declaration order and before `return`/`break`/`continue` — an explicit
  IR `Drop` instruction, real `free` in native codegen, `str_copy` at
  binding time so literals and shared pointers never alias (double-free
  impossible in checked programs). Element-level unique copies (Milestone
  35a): a String crossing into an array element, a struct/enum-payload
  field, or a user-function `String` parameter is copied at that boundary
  (the callee owns and drops its String params), so scope-exit drops are
  always sound. Deep ownership (M35b/M35c): struct/enum-payload String
  fields and array tables drop at scope exit too (`arr_copy` handles at
  boundaries; element buffers stay bump-arena — they leak, which is safe).
- Enums and match (Milestone 10a): `enum` declarations with variants
  (payload types parsed for M10b), bare-variant construction, and the
  `match` expression — target evaluated once, arms in source order, `_`
  wildcard, exhaustiveness enforced statically (`E0224` names the first
  missing variant), arm result types unified (`E0400`), error codes
  E0220–E0226. Enum values are `Value::Enum(type, variant, payloads)` in
  the interpreter; in the IR a plain enum is one `Int` slot (the variant
  tag), so the validator, IR evaluator, and native codegen need no enum
  awareness. Payload enums (Milestone 10b): constructors `Circle(2.0)`
  build tag + payload slots at their layout positions; pattern bindings
  `Circle(r)` read the active variant's payload slots; enum params/args/
  returns expand field-wise through the M8 multi-value machinery. Match
  guards (Milestone 10.1): `pattern if condition => body` — guards are
  `Bool` (`E0400`), run with pattern bindings in scope, and a false guard
  continues matching with later arms; guarded arms do not count toward
  exhaustiveness, so an unguarded fallback is still required. Methods
  (Milestone 11): `impl Type { fn method(self, ...) -> T { ... } }` blocks;
  `Type.method` desugars to a free function `Type__method` with the
  receiver's flattened field list as first parameter, `recv.method(args)`
  passes the receiver field-wise (a copy — the receiver is never moved),
  and call-result receivers (`make().describe()`) work. Error codes
  E0240–E0245. Modules (Milestone 12): `import name` merges `name.kyro`
  into one program — transitive, diamond-safe, cycle-checked; spans carry
  a file index; diagnostics render per file. Generics (Milestone 13):
  `fn`/`struct`/`enum` type parameters `<A, B>`; type arguments inferred
  from call arguments and field/constructor expressions (no type-argument
  syntax; generic types cannot appear in annotations); the checker
  materializes one deduplicated concrete copy per instantiation
  (`Pair__Int__Str`, mangled enum variants) and rewrites call sites, so
  interpreter/IR/codegen see only concrete types. Error codes E0950–E0953.
- Interpreter: `Int` (i64, checked), `Float` (f64), `Bool`, `String`, `Char`,
  `Unit`; scopes and shadowing; immutability; recursion; `print`;
  `break`/`continue` in `while`, `for`, and `loop`; runtime checks kept as
  defensive post-conditions (E0401, E0402, E0600). Its value arithmetic
  (`apply_binary`/`apply_unary`, `Value`, `ValueType`) is shared with the IR
  evaluator so both execution paths compute identically.
- Kyro IR (`kyro-ir`): typed SSA-like IR with `ValueId`/`SlotId`/`BlockId`,
  constants, named typed slots, instructions (Const, Load, Store, Binary,
  Unary, Call), terminators (Return, Jump, Branch), and a
  `FunctionBuilder`/`lower()` front door. Short-circuit `&&`/`||` lower to
  branches so the right operand is only evaluated when needed; blocks whose
  `if` arms all return get no unreachable merge. `break`/`continue` lower to
  jumps to the loop's end/step blocks via a loop stack; `for` ranges lower
  to a counter slot with a separate step block so `continue` still advances
  the counter; `loop` lowers to a body block with a back edge.
- IR validator: proves every slot/value/parameter is typed, every block has
  a terminator, jumps target existing blocks, operands match operator rules,
  calls match signatures, and return types match declarations (E0701–E0711;
  the former E0700 untyped-slot check was removed — Unit-typed mutable slots
  are legal, and E0701/E0705 cover real type mismatches).
  Runs on every lowered module in tests and before every native build.
- IR evaluator: a test oracle that executes IR and mirrors the AST
  interpreter (32 MiB thread, depth cap 512, same error codes), used by the
  IR faithfulness tests.
- LLVM backend (`kyro-codegen-llvm`): lowers the validated Kyro IR to textual
  LLVM IR, then drives the installed `clang` to produce object code and link
  a native executable (LLVM 17.0.6, `x86_64-pc-windows-msvc`). A tiny
  runtime prints each value type through `printf`. `print` dispatches on the
  argument's type at codegen time. String literals are interned as module
  globals. Codegen diagnostics: E0800 (compile/link failure with clang
  stderr), E0801 (clang not found), E0802 (host library for extern calls
  not found — build kyro-desktop or set `KYRO_DESKTOP_LIB`).
- CLI: `kyro run`, `kyro check` (lex + parse + static semantics),
  `kyro build [--release] [--profile=P]` (IR -> LLVM IR -> clang -> native
  executable next to the source file), `kyro new`, `kyro version`,
  `kyro help`. `test`, `fmt`, `clean` print "not implemented yet" and exit 2.
- Build profiles (Milestone 5): `--profile=debug` (`-O0`, the default),
  `--profile=release` / `--release` (`-O2`), `--profile=release-lto`
  (`-O2 -flto`, linked with `lld-link` because the MSVC linker cannot
  consume LTO bitcode; the explicit `/MD` CRT flag is omitted under LTO —
  lld-link links the dynamic CRT by default), and `--profile=size` (`-Oz`).
  PGO is deferred (a two-phase instrumentation driver needs real programs
  to profile).
- Benchmark harness (`cargo run -p kyro-codegen-llvm --example bench
  --release`): four fixed suites — `arith-loop` (hot while loop),
  `fib-recursion`, `branching` (classify + string ops), and `structs`
  (make/sum/field updates) — each timed as the median of 5 runs for the
  AST interpreter and native builds under every profile, printing the
  platform and clang version. Indicative result on this machine: the
  interpreter needs 0.4–4.1 s per suite; native `-O2` finishes in 18–25 ms
  (~25–200x by suite; output identical across all profiles).
- Examples: `hello_world`, `variables`, `functions`, `control_flow`,
  `modules`, `generics`, each verified by CLI integration tests (the native
  codegen tests cover the earlier four; `modules` and `generics` are
  verified manually and by the loader/IR tests).
  loader/IR tests).
- Modules and imports (Milestone 12): multi-file programs. `import name`
  loads `name.kyro` from the importing file's directory, transitively and
  diamond-safe; items are public and used by plain name; imports must
  precede other items (E0200); missing module E0250, import cycle E0251;
  cross-file duplicates are E0302-class checker errors. Spans carry a file
  index and diagnostics render against the right file. `kyro run/check/build`
  all accept multi-file programs.
- Generics (Milestone 13): monomorphizing generics over functions, structs,
  and enums. Type parameters `<T, U>` after a declaration's name; type
  arguments are inferred from call arguments and field/constructor
  expressions — there is no type-argument syntax, and a generic type cannot
  appear in an annotation. The checker instantiates each call site (cloned,
  re-checked body under the substitution, mangled `name__T1__T2`), dedups
  per argument list, and materializes a fully concrete program for the
  interpreter, IR, and codegen. Errors: E0950 (cannot infer), E0951
  (wrong type-argument count), E0952 (duplicate type parameter), E0953
  (unknown/out-of-scope type parameter).
- Kyro Desktop Phase 0 (FFI): `extern fn` declarations call host C-ABI
  functions from a linked static library (the separate `kyro-desktop`
  repo provides `kd_*`). Checker validation `E0954`, codegen `declare` +
  host-library link (`E0802` when missing), `kyro run` refuses extern
  programs cleanly. End-to-end proven: a Kyro program printing
  `kd_version()` builds natively and runs.
- Kyro Desktop Phase 2 (GDI rendering): hex integer literals (`0x` prefix,
  `_` separators, E0103 on bare `0x`) for colors; `examples/paint`
  demonstrates the full draw surface — animated bouncing rects, text,
  lines, click counting, ~60 fps via `kd_frame_wait`.
- Kyro Desktop Phases 3-5 (layout, components, styling/interaction):
  `examples/layout` (box-in-box centered layout under resize),
  `examples/button` (hover/press state machine), `examples/form` (text
  input via polled key chars + `chr` appending, backspace, Submit with
  hover/press/submitted states). String building across backends: mixed
  `String`/`Char` concat (`+`), `chr(Int) -> Char` builtin, native
  runtime helpers for concat and string comparison (`kyro_str_concat`,
  `kyro_str_cmp` — previously native `Str + Str` would have added
  pointers). Host-side (kyro-desktop repo): WM_CHAR queue, focus
  tracking, and a red/blue-swapped framebuffer packing fixed.
- Kyro Desktop Phase 6 (native OS integration): `extern fn ... -> String`
  is now legal — the host returns a borrowed `const char*` and the
  native call site copies it immediately (`kyro_str_copy`), so Kyro
  never holds host memory. Host functions (kyro-desktop repo): native
  open-file dialog (`kd_file_open`), file reading with host-side line
  splitting (`kd_file_read`/`kd_slot_line`/`kd_slot_line_count`),
  borrowed-string fetch (`kd_slot_text`), clipboard
  (`kd_clipboard_has_text/read/write`), system colors (`kd_system_color`),
  message boxes (`kd_alert`). `examples/viewer` — the exit-criterion
  app — opens a real file dialog and renders the chosen file line by
  line (verified end-to-end with synthetic-message automation).
- Collections (dynamic arrays): `Array<T>` for the five built-in element
  types, with `[a, b, c]` literals, `arr[i]` index reads (bounds-checked,
  runtime `E0232`), and value-semantics `push`/`set` builtins that return
  a new array (the input is never mutated — same model as String `+`).
  Implemented across every layer: parser (`Array<T>` annotations folded
  to one name, `[...]` literals, `[i]` postfix), checker (`Type::Array`
  element codes, E0230/E0231/E0232/E0233), IR (`ValueType::Array(code)`
  opaque handle, `__arr_new`/`__arr_get` builtin lowering with
  element-type derivation, validator special cases), interpreter
  (copy-on-write `Value::Array`), and native codegen (runtime helpers
  `kyro_arr_new/get/push/set` over a `{len, elems[]}` malloc'd object;
  out-of-bounds reports E0232 and traps). Checker writes inferred
  annotations back onto un-annotated array `let`s so the IR keeps
  element types. Faithful across interpreter/IR/native (all three
  agree, including the out-of-bounds error).
- String builtins (M14): `upper`/`lower`/`trim` (`String` -> `String`,
  fresh results, ASCII) and `contains`/`starts_with`/`ends_with`
  (`(String, String)` -> `Bool`), typed in the builtin table, implemented
  in the interpreter/IR evaluator, and byte-compiled as LLVM runtime
  helpers (ASCII fold loops, two-scan trim, `memcmp` searches).
- Array `len` (M15): `len(arr: Array<T>) -> Int` — element count,
  special-cased in the checker for arrays (String `len` unchanged),
  IR result derived from the element code, and native codegen reads the
  array header directly (`{len, elems[]}` layout). Exposed and fixed a
  latent codegen bug: `String` array elements needed
  `ptrtoint`/`inttoptr` at the helper store/read boundaries.
- Array searches (M16): `contains(arr, value) -> Bool` and
  `index_of(arr, value) -> Int` (first match, `-1` when absent),
  element-generic like `push`/`set`; one native runtime helper serves both
  (`strcmp` for String elements, widened i64 equality for scalars). Fixed
  the Float sibling of M15's latent bug: Float array elements now
  `bitcast` between `double` and `i64` at every store/read boundary.
- Array `reverse` (M17): `reverse(arr: Array<T>) -> Array<T>` — a fresh
  array with the elements in reverse order (value semantics). Checker
  joins the shared array-helper special case; native helper copies i64
  slots in reverse (no per-type widening needed).
- Math builtins (M18): `pow(x, y)` and `round(x)` on `Float`, via LLVM
  intrinsics (`llvm.pow.f64`, `llvm.round.f64`); `round` is
  round-half-away-from-zero. Fixed latent float-negation bug: unary minus
  on a `Float` now emits `fneg double` instead of an illegal
  `sub double 0, x`.
- String `split`/`join` (M19): the string↔array bridge.
  `split(s, sep) -> Array<Str>` (empty separator is `E0402`) and
  `join(arr, sep) -> String` (empty array joins to `""`). First builtins
  with an array result type; native helpers `kyro_str_split` (count +
  fill scans, NUL-terminated parts) and `kyro_arr_join` (size + copy
  passes).
- String `find`/`replace` (M20): `find(s, needle) -> Int` (first offset
  or `-1`) and `replace(s, from, to) -> String` (non-overlapping, left
  to right). Native `kyro_str_find`/`kyro_str_replace` helpers; a shared
  `kyro_panic_msg` helper now keeps native `split`'s empty-separator
  panic aligned with the interpreter's `E0402` message.
- Array `sum` (M21): `sum(arr: Array<Int>) -> Int` and
  `sum(arr: Array<Float>) -> Float` — element-generic, checked Int
  accumulation (`E0402` on overflow), raw f64 Float accumulation.
  Name resolution stays checker-consistent: a user `fn sum` takes the
  normal call path (the fix uncovered a struct-argument expansion
  regression in the lowering shortcut).
- Array `min`/`max` (M22): extend the scalar `min(a, b)`/`max(a, b)`
  builtins by first-argument type — `min`/`max` over `Array<Int|Float>`
  return the element type. Non-numeric elements `E0404`, empty array
  `E0402`. Native helpers carry a direction flag (one helper per
  element type) and panic with the E0402 message on empty input,
  matching the evaluator.
- Array `slice` (M23): `slice(arr, start, length) -> Array<T>` — a fresh
  array of `length` elements from `start` (value semantics). Out-of-bounds
  is `E0232`, the same contract as indexing and `set`; zero-length slices
  are valid. Native helper copies raw i64 slots (no per-type widening).
- Array `sort` (M24): `sort(arr: Array<T>) -> Array<T>` — ascending order,
  fresh array (value semantics). Int/Float/Str order naturally;
  Bool/Char sort through their widening. Native selection sort in three
  helpers (int/float/str — float compares as doubles, str via
  `kyro_str_cmp`), each copying the array before sorting.
- Array `first`/`last` (M25): the boundary element, typed as the element
  type. Empty arrays are a runtime error (`E0402`), matching
  `min`/`max`. Element-generic special-case names (shadowable by user
  functions, like `sum`/`sort`); native `kyro_arr_edge_{int,float,str}`
  helpers with a direction flag; Bool/Char narrow via `trunc` at the
  call site.
- String `substring` (M26): `substring(s, start, count) -> String` — a
  fresh string of `count` characters from `start`. Bounds contract
  matches array `slice` (`E0232` on every path); native helper is a
  bounds check → malloc → memcpy → NUL.
- String `repeat`/`pad_left`/`pad_right` (M27): fresh strings, ASCII
  byte-wise. `repeat` with a negative count and padding with an empty
  `fill` are `E0402`; `width <= len(s)` copies `s`. Native helpers:
  `kyro_str_repeat` (n memcpys) and a shared `kyro_str_pad` with a side
  flag (cyclic fill via `srem`).
- Float `abs` + one-sided trims (M28): `abs` is an argument-type overload
  (Float goes through `llvm.fabs.f64`; the checker, IR lowering, and IR
  validation all derive the result from the argument). `trim_start`/
  `trim_end` strip one side, ASCII byte-wise like `trim`.
- Array `insert`/`remove` (M29): the rest of the mutation family.
  `insert(a, i, v)` shifts right (index len appends), `remove(a, i)`
  shifts left; both fresh arrays, bounds `E0232`. Two native helper bugs
  fixed during testing (remove's shift select picked the index; insert's
  skip block dropped the hole element).
- String `char_at`/`code_at` (M30): bounds-checked single-byte reads —
  the inverse of `chr`. Char comparisons in native codegen zext i8
  operands to i64 before integer compares.
- String `to_int`/`to_float` (M31): trim + strict parse on every
  execution path; garbage or trailing text yields 0/0.0. Native helpers
  delegate to CRT `strtol`/`strtod` with end-pointer validation
  (hand-rolled phi parsers crashed clang 17; win64 `long` is 32-bit —
  declared i32, sign-extended).
- Array `concat` (M32): `concat(a, b) -> Array<T>` joins two same-element
  arrays into a fresh one (both inputs untouched). Checker routes by
  first-argument type so a user `fn concat` still resolves; native
  helper is two memcpys.
- String `char_at`/`code_at` (M30): bounds-checked single-byte reads
  (the inverse of `chr`), `E0232` on out-of-range. Fixed the binary
  compare arm to zext Char (i8) operands before integer comparisons.
- Documentation: language spec (incl. Generics section), grammar, type
  system, memory model research,
  compiler architecture, optimization strategy, runtime design, roadmap,
  four ADRs (0001 amended for the backend pivot).

## In-progress features

Kyro Desktop Phases 7–7b (performance and stability) COMPLETE —
host-side, in the kyro-desktop repo: profiling harness (startup ~35 ms
to first present, ~1400 fps uncapped, leak-clean 200-window soak),
handle-leak and close/resume tests, a rect-clipping panic the harness
exposed is fixed, and the Electron/Tauri comparison is published (Tauri
~19.7 MB working set / 8 MB exe, Electron ~262 MB / 357.7 MB dist, both
vsync-capped; kyro-desktop single-digit MB, uncapped). See its
docs/benchmarks.md. Phase 8 tooling shipped there too (`kyro new
--desktop`, `kyro dev`), and Phase 9a/9b cross-platform work is
CI-green: both repos run GitHub Actions with Windows full test suites
and Linux jobs (kyro-desktop type-checks its stub backend exposing the
same 28 kd_* ABI symbols; kyro's linux job runs the full portable
suite — only the host-library extern tests are skipped, since the time
and directory builtins gained POSIX runtime flavors: gettimeofday/
nanosleep/opendir-readdir with the gettimeofday tz-aliasing bug fixed).
Portability fixes landed on the way: the runtime IR splits Win32 vs
POSIX helper flavors behind cfg, Linux native links get `-lm` and
`-no-pie`, and ReleaseLto uses `lld` instead of `lld-link` outside
Windows. Real Linux/macOS rendering backends remain future work.

## Not implemented

- Mutable borrows (`&mut`), returned borrows, field borrows
  (read-only `&T` parameters shipped in M36a); heap allocation by hand;
  element-buffer drops for aggregates (aggregate tables/fields own their
  copies as of M35a–M35c; the buffers themselves stay bump-arena, leaks
  are safe).
- Nested struct fields; struct methods that mutate through `self`
  (`self` is a field-wise copy); associated functions without a receiver;
  `Self` keyword.
- Arrays of structs/enums, tuples, slices, selective imports, qualified
  names (`mod::item`), `pub`, packages, generic bounds/traits and generic
  `impl` blocks, closures, block comments.
- Full standard library beyond the M37–M40 file-I/O, environment, and
  time basics (date formatting, more math), concurrency, FFI, package
  manager, formatter, test runner, LSP.
- PGO profile (deferred — needs a two-phase driver and real programs).

## Test results

`cargo test --workspace` — **411 passed, 0 failed** (2026-12-23, Windows
x86-64, Rust 1.100.0, LLVM 17.0.6):

| Crate | Tests |
|-------|-------|
| kyro-diagnostics (unit + files) | 9 |
| kyro-lexer | 22 |
| kyro-parser (lib) | 33 |
| kyro-parser (loader) | 9 |
| kyro-semantics | 112 |
| kyro-interpreter | 55 |
| kyro-ir (faithfulness) | 88 |
| kyro-ir (generics) | 5 |
| kyro-ir (modules) | 2 |
| kyro-ir (externs) | 2 |
| kyro-codegen-llvm (native execution) | 46 |
| kyro-cli (integration) | 28 |

## Performance measurements

Benchmark harness in `crates/kyro-codegen-llvm/examples/bench.rs`
(`cargo run -p kyro-codegen-llvm --example bench --release`). Four fixed
suites, each run 5 times with the median reported (methodology in
`docs/optimization-strategy.md`):

| Suite | AST interpreter | Native (`-O2`) |
|-------|-----------------|----------------|
| arith-loop (hot while loop) | ~3.7–4.1 s | ~17–18 ms |
| fib-recursion (fib 25) | ~680 ms | ~19–21 ms |
| branching (classify + strings) | ~372 ms | ~18–25 ms |
| structs (make/sum/field updates) | ~2.5 s | ~19–21 ms |

`shortcut: single-machine wall-clock medians with std Instant, no
distributions; indicative numbers only. Broader suites deferred until the
standard library exists.`

## Known limitations

- Integer overflow (`E0402`), integer division by zero (`E0401`), and the
  call-depth limit (`E0600`) are runtime errors; everything else is caught
  statically. Native builds share the checked-arithmetic panic behavior via
  the interpreter's semantics for `div`/`rem` guards — see the codegen
  crate for the current division/remainder handling.
- The backend emits textual LLVM IR and drives `clang` as a subprocess; it
  does not link against LLVM's C++ API (the Windows installer ships no
  static LLVM libraries — see ADR-0001 amendment). This adds a clang
  dependency at build time.
- `kyro build` defaults to `--profile=debug` (`-O0`); `release` maps to
  clang `-O2`, `release-lto` to `-O2 -flto` (linked with `lld-link`), and
  `size` to `-Oz`. There is no pass-level control beyond that.
- `kyro build` requires LLVM 17.0.6 installed at `C:\Program Files\LLVM`
  (or `clang` on PATH).
- Runtime error parity between interpreter and native code is verified only
  for the cases covered by tests (overflow/division/depth are partially
  guarded natively; the native path treats division by zero differently —
  guarded at codegen).
- `print` output written before a runtime error is kept.
- Floats print with `%.17g`, so `1.0` may print as `1` (matches the
  interpreter's shortest round-trip form for common values).
- Identifiers are ASCII; string and character literals accept Unicode.
- No block comments.

## Architecture decisions

- ADR-0001: LLVM backend. Amended in Milestone 4: the planned `inkwell` /
  `llvm-sys` integration is impossible with the official Windows LLVM
  installer (no static C++ libraries); the backend instead emits textual
  LLVM IR and drives `clang`. LLVM 17.0.6 pinned.
- ADR-0002: no external dependencies for the foundation.
- ADR-0003: `Int` = i64, overflow panics in every profile, no implicit
  conversions.
- ADR-0004: interpreter validates the front end before static checking and
  LLVM. The static checker (Milestone 2) supersedes its runtime checks as
  the primary enforcement point; the interpreter keeps them as defensive
  post-conditions.

## Next tasks

1. Borrow ergonomics base shipped (M36a: read-only `&T` parameters, no
   copy/no drop, E0905/E0906, 2.7× bench win). Follow-ups when design
   input lands: `&mut`, returned borrows, field borrows.
2. Phase 8 complete: `kyro new --desktop`, `kyro dev` hot-reload, and
   screenshot-style regression via the host's `kd_draw_read_pixel` ABI
   (native tests pin exact framebuffer checksums). Nothing open here
   except optional polish.
3. Grow the standard library beyond the string builtins (incl.
   `split`/`join`/`find`/`replace`/`substring`/`repeat`/`pad_left`/
   `pad_right`/`trim_start`/`trim_end`/`char_at`/`code_at`/`to_int`/`to_float`), array
   `len`/`contains`/`index_of`/`reverse`/`sum`/`min`/`max`/`slice`/`sort`/`first`/`last`/`insert`/`remove`/`concat`,
   math `pow`/`round`/float `abs`, and file I/O
   `read_file`/`write_file`/`append_file`/`file_exists` (M37),
   `read_dir` (M38), `env_get`/`remove_file` (M39)
   (remaining candidates: more math); decide
   what deserves builtin status versus user-land code.
4. Optimizer depth beyond `-O2`: LTO, `--codegen-opt` passthrough, or
   IR-level passes of our own if profiling justifies them.
