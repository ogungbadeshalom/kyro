# Kyro Language Specification — Implemented Subset

Version: 0.1 (milestone 1, pre-release, unstable)

This document describes what the current compiler **actually accepts and
executes**. Planned features are listed at the end and are not part of the
language yet.

## 1. Program structure

A program is a sequence of top-level function declarations. There is no
`main`-less program: execution starts at `fn main()`.

```kyro
fn add(a: Int, b: Int) -> Int {
    return a + b
}

fn main() {
    print(add(10, 20))
}
```

- `main` takes no parameters and declares no return type (or `-> Unit`).
- Functions may be declared in any order; mutual recursion is allowed.
- Function names must be unique across the whole program, including imported
  files (`E0302`).
- **Modules (Milestone 12)**: a program may span several files. `import name`
  at the top of a file loads `name.kyro` from the same directory and merges
  its top-level items into the program (see §10).

## 2. Lexical structure

- **Whitespace**: spaces, tabs, and `\r` are ignored. `\n` terminates a
  statement.
- **Comments**: `//` to end of line. Block comments are not implemented.
- **Identifiers**: ASCII letter or `_`, followed by ASCII letters, digits, or
  `_`.
- **Keywords (implemented)**: `fn struct enum impl match let var return if
  else while for in break continue loop true false import`.
- **Keywords (reserved, rejected with `E0202`)**: `pub const`.
- **New operators**: `=>` separates a match pattern from its arm body. The
  bare `_` is the wildcard pattern (§6).
- **Integer literals**: decimal digits with optional `_` separators, must fit
  in `Int` (signed 64-bit). Hex literals `0x` followed by hex digits
  (optionally `_`-separated) are also `Int`; a bare `0x` is an error.
- **Float literals**: `1.5`, `1e10`, `1.5e-3` — a `.` is part of the number
  only when followed by a digit. Must fit in a finite `f64`.
- **String literals**: double-quoted, may span no lines. Escapes: `\n \t \r \0
  \\ \" \'`.
- **Character literals**: single-quoted, exactly one character or one escape.

## 3. Types and values

See [type-system.md](type-system.md). The six built-in types are `Int`,
`Float`, `Bool`, `String`, `Char`, `Unit`, plus user-defined `struct` types
(Milestone 7) and `enum` types (Milestone 10).

## 4. Statements

Statements are terminated by a newline or by the closing `}` of a block.

### 4.1 Bindings

```kyro
let name = "Kyro"          // immutable
let age: Int = 25          // immutable, annotated
var score: Float = 98.5    // mutable
```

- `let` creates an immutable binding; assigning to it is `E0403`.
- `var` creates a mutable binding; assignment must keep the same type.
- Every binding must have an initializer.
- A type annotation is checked when the binding is created (`E0404`), and the
  type name must be one of the built-in types (`E0406`).
- Bindings are lexically scoped to the enclosing block. Inner blocks may
  shadow outer bindings. A later `let` in the same scope replaces the earlier
  binding.

### 4.2 Assignment

```kyro
score = score + 1.0
```

Only existing `var` bindings can be assigned to.

### 4.3 `return`

`return expr` returns a value; `return` alone returns `Unit`. A function's
returned value must match its declared return type (`E0405`). A function
without a return type returns `Unit`, and returning a value from it is
`E0405`.

### 4.4 `if` / `else`

```kyro
if age >= 18 {
    print("Adult")
} else if age >= 13 {
    print("Teen")
} else {
    print("Minor")
}
```

The condition must be `Bool`; there is no truthiness. `else` may start on the
same line as `}` or on the next line.

### 4.5 `while`

```kyro
while running {
    update()
}
```

The condition must be `Bool`. `break` exits the loop immediately; `continue`
skips the rest of the body and re-tests the condition. Both are valid inside
`while`, `for`, and `loop`; using them elsewhere is a compile-time error.

### 4.6 `loop`

```kyro
var i = 0
loop {
    i = i + 1
    if i > 3 {
        break
    }
}
```

An unbounded loop: the body repeats until `break` (or a `return`) exits it.
`continue` jumps back to the top. Since there is no condition, `break` is the
only way out; a `loop` body that contains no `break` or `return` never
terminates. `break` and `continue` are valid inside `loop` as in the other
loop forms.

### 4.7 `for ... in` integer ranges

```kyro
for i in 0..5 {
    print(i)
}
```

Iterates `i` from `start` up to but not including `end`, stepping by 1. Both
bounds must be `Int` (E0400 otherwise). The loop variable is immutable and
scoped to the body: assigning to it is `E0403`, and reading it after the loop
is `E0001`. Equal bounds run the body zero times. `break` and `continue`
work as in `while`; `continue` still advances the counter.

### 4.8 `break` and `continue`

```kyro
while true {
    if done {
        break
    }
    if skip {
        continue
    }
    step()
}
```

`break` and `continue` are statements, not expressions; they produce no value
and take no operands. The checker rejects them outside any loop (`E0202`),
including inside an `if` that is itself not in a loop.

### 4.9 Expression statements

A call such as `print(x)` is an expression statement. Any other expression is
evaluated and discarded.

## 5. Structs (Milestone 7)

```kyro
struct Point {
    x: Int,
    y: Int
}

fn sum(p: Point) -> Int {
    return p.x + p.y
}

fn main() {
    let p = Point { x: 3, y: 4 }
    print(sum(p))
    var c = Point { x: 1, y: 1 }
    c.x = c.x + 41
    print(c.x)
}
```

- **Declaration**: `struct Name { field: Type, ... }` at top level. Field
  types must be the built-in types — nested struct fields are not supported
  yet (`E0210` for an unknown field type name).
- **Literals**: `Name { field: expr, ... }`. Every declared field must appear
  exactly once (`E0212` missing, `E0211` duplicated); unknown fields are
  `E0213`; field value types must match the declaration (`E0404`); an
  unknown struct name is `E0210`.
- **Field access**: `p.x` reads a field. A field that does not exist is
  `E0213`; accessing a field on a non-struct value is `E0214`.
- **Field assignment**: `c.x = expr` on a `var` struct binding; assigning to
  a field of a `let` binding is `E0403`, a wrong value type is `E0404`.
- **Structs as values**: structs have one owner and **move**. `let q = p`
  transfers ownership — `p` cannot be used afterwards (`E0900`); the same
  applies to whole-struct assignment (`r = q` on a `var`), passing a struct
  to a function, and returning one. Copy-type variables (`Int`, `Float`,
  `Bool`, `Char`, `Unit`) are unaffected. `String` also **moves** (it owns
  heap memory): binding it, assigning it, returning it, or passing it to a
  user function transfers ownership — use afterwards is `E0900`, and
  assigning a fresh value to a `var` revives the binding. Read-only
  consumers take an implicit copy and do not move: `print`, string
  concatenation (`s + t`), every string builtin (`len`, `upper`, `trim`,
  `split`, ...), and comparisons. Strings inside structs, enums, and
  arrays are read-only payloads — reading a field or element copies.
  Assigning a new value
  to a `var` (`r = Point { ... }`) gives it a fresh owner and makes it
  usable again. Reading a field (`q.x`) copies that field and does not move
  the struct.
- **Drop order (M34)**: a binding that owns heap memory (`String` today) is
  **dropped** — its buffer is released — when its scope exits, in reverse
  declaration order; drops also run before `return`, `break`, and
  `continue`. A moved binding is not dropped again (the move rule already
  prevents use-after-move, so no double free is possible in checked
  programs). String literals are copied into owned memory when bound, so
  dropping never releases static data.
- **Boundary copies (M35a)**: a `String` crossing into storage it does not
  own is copied at that boundary — array elements (literals,
  `push`/`set`/`insert`), struct and enum-payload fields, and arguments to
  user functions taking a `String` parameter (the callee owns and drops
  its parameters). Copies are invisible to program behavior; they exist
  so the scope-exit drops of the source binding can never free a buffer an
  aggregate or callee still holds.
- **Deep ownership for field strings (M35b)**: `String` fields of struct
  bindings and struct parameters are dropped at scope exit like top-level
  String bindings (a struct parameter receives unique copies from the
  caller, so the callee's drops are sound). Field assignment and
  whole-struct assignment copy the incoming value before dropping the old
  field buffer. Returning a struct by name (`return box`) moves its string
  fields out raw instead of dropping them, so returned field buffers stay
  valid for the caller. Enum payload strings drop with their match
  binding.
- **Array-table drops (M35c)**: array bindings drop their table at scope
  exit like Strings, with copy-before-drop on reassignment and
  unique-handle copies (`arr_copy`, a shallow table copy) at boundaries —
  let/assign from a non-fresh source (literals, `split`, and the
  value-returning builtins are fresh and skip the copy), struct fields of
  array type, and `Array<T>` parameters. Element buffers stay bump-arena:
  builtins share element words across tables, so freeing them would
  double-free; only the table record is freed. Element buffers may leak,
  which is safe.
- **Borrowed parameters (M36a)**: a parameter annotated `&Type` (`fn
  consume(s: &String)`, `fn head(items: &Array<String>)`) is a read-only
  view of the caller's value: the call site copies nothing and the callee
  drops nothing. Assigning to a borrowed parameter is E0905; returning one
  is E0906; `&` is only legal in parameter type position (E0200 anywhere
  else). Passing an argument to a `&T` parameter does not move it — the
  caller keeps full use of the value (borrowed arguments are exempt from
  the move rule). Measured: the borrowed string-pass benchmark runs 2.7×
  faster than the owned one with identical output.
- **Structs as parameters**: structs pass by field-wise copy, like the rest
  of the language (everything is copied by value).
- **Structs as return values** (Milestone 8): a function whose return type is
  a struct returns all fields at once (`return Point { x: 1, y: 2 }` or
  `return p`), and callers get a struct-typed value they can bind, pass on,
  assign to, or read fields from (`make(3, 4).x` works directly). The IR
  represents this as one return value per field; native codegen uses an
  LLVM aggregate.
- **Not supported yet**: nested struct fields, methods.

## 6. Enums and match (Milestone 10a: plain enums)

```kyro
enum Color {
    Red,
    Green,
    Blue
}

enum Toggle {
    On,
    Off
}

fn name(c: Color) -> String {
    return match c {
        Red => "red"
        Green => "green"
        Blue => "blue"
    }
}

fn main() {
    let c = Green
    print(name(c))
}
```

- **Declaration**: `enum Name { Variant, ... }` at top level, variants
  comma-separated (trailing comma allowed). Variant names are unique within
  one enum (`E0221`); a name colliding with another enum, struct, or
  function is also `E0221`.
- **Construction**: a bare variant name (`Red`) constructs the value. No
  `::` qualifier — variant names live in one global namespace, so a variant
  used in an annotation or pattern is resolved by name (`E0226` if no enum
  declares it). Enum types are nominal: two enums with identical variant
  lists are different types.
- **Payloads** (Milestone 10b): a variant may declare positional payload
  types — `Shape { Circle(Float), Rectangle(Float, Float), Point }`.
  Constructing with the wrong arity is `E0222`, wrong payload types `E0223`.
  Matching binds payloads to pattern idents (`Circle(r) => ...`), which are
  immutable and scoped to the arm body. In the IR the value is the tag plus
  one slot per payload, laid out in variant order — only the active
  variant's slots are ever read.
- **Match is an expression**: `match expr { pattern => expr ... }`. Arms are
  newline-separated (commas optional); each arm body is an expression, and
  all arms must have the same type (`E0400`). The match's value is the taken
  arm's value. A match usually appears as `return match ...` — a bare
  trailing match is not implicitly returned.
- **Patterns**: a variant name, or `_` (wildcard, conventionally last). A
  pattern naming an unknown variant is `E0226`; matching on a non-enum value
  is `E0225`.
- **Guards** (Milestone 10.1): an arm may add `pattern if condition => expr`.
  The arm runs only when the pattern matches **and** the condition is `Bool`
  true (`E0400` otherwise); guards see the arm's pattern bindings, and a
  false guard makes matching continue with later arms. Guards are
  conservative for exhaustiveness: a guarded arm does not count as covering
  its variant — an unguarded fallback (`_` or an unguarded variant arm) is
  still required, so `E0224` fires when only guarded arms cover a variant.
  Only unguarded duplicate variant arms are `E0221`; a guarded arm followed
  by an unguarded arm for the same variant is legal (first match wins).
- **Exhaustiveness**: a match must cover every variant of the target's enum
  (`E0224` names the first missing one). `_` covers everything (unless
  guarded — see Guards).
- **Pattern bindings**: pattern idents (payload binding, M10b) are
  immutable and scoped to the arm body (guards included).
- **Enums have value semantics**: they **move** exactly like structs
  (`E0900` on use after move, fresh assignment revives a `var`). In the IR a
  plain enum value is one `Int` slot holding the variant tag, so the
  validator and native codegen need no enum awareness.

## 7. Methods (Milestone 11)

```kyro
struct Rect {
    w: Float,
    h: Float
}

impl Rect {
    fn area(self) -> Float {
        return self.w * self.h
    }

    fn widen(self, amount: Float) -> Float {
        return (self.w + amount) * self.h
    }
}

fn main() {
    let r = Rect { w: 3.0, h: 4.0 }
    print(r.area())
    print(r.widen(1.0))
}
```

- **Declaration**: `impl Type { fn method(self, ...) -> T { ... } }` at top
  level. `Type` must be a declared struct or enum (`E0245` otherwise). The
  first parameter is the bare `self` receiver, typed with the impl's type.
- **Calls**: `receiver.method(args)` — including on call results
  (`make().describe()`). The receiver must be a struct or enum value
  (`E0241` otherwise); an unknown method is `E0240`; the wrong argument
  count is `E0242`.
- **Receiver semantics**: `self` is a **field-wise copy** of the receiver
  (ADR-0005: read-only access takes an explicit copy). Calling a method
  never moves the receiver — `r.area()` twice is legal. Mutating a value
  through a method is not supported; mutate fields directly
  (`c.x = c.x + 1`).
- **Implementation** (visible in diagnostics): a method `Type.name`
  desugars to a free function `Type__method`; `recv.method(args)` lowers
  to that call with the receiver's fields prepended. Defining a free
  function that collides with a desugared name is `E0244`; two methods
  with the same name in one `impl` are `E0243`. Methods work on structs
  and payload/plain enums alike; inside a method body, `match self { ... }`
  works like any match.
- **Not supported**: no `Self` keyword, no `&self`/`&mut self`, no
  visibility modifiers, no associated functions without a receiver, no
  generics or traits.

## 8. Expressions

Precedence from lowest to highest:

| Level | Operators | Associativity |
|-------|-----------|---------------|
| 1 | `\|\|` | left |
| 2 | `&&` | left |
| 3 | `==` `!=` | left |
| 4 | `<` `<=` `>` `>=` | left |
| 5 | `+` `-` | left |
| 6 | `*` `/` `%` | left |
| 7 | unary `-` `!` | prefix |
| 8 | call `f(...)`, struct literal `Name { ... }`, field access `p.x`, grouping `( ... )` | — |

- `&&` and `||` short-circuit and require `Bool` operands.
- An expression may continue on the next line after a binary operator, and
  inside `( ... )`.
- Calls take a function name, not an arbitrary expression. Functions are not
  first-class values yet.

## 9. Built-in functions

| Function | Semantics |
|----------|-----------|
| `print(value)` | Writes `value` followed by a newline to standard output. Returns `Unit`. Exactly one argument (`E0300`). |
| `abs(n: Int) -> Int` | Absolute value. Overflow negating `i64::MIN` is a runtime error (`E0402`). |
| `abs(x: Float) -> Float` | Absolute value (overload: the argument type picks the form). |
| `min(a: Int, b: Int) -> Int` | The smaller of the two. |
| `max(a: Int, b: Int) -> Int` | The larger of the two. |
| `sqrt(x: Float) -> Float` | Square root (IEEE; negative input yields `NaN`). |
| `floor(x: Float) -> Float` | Largest integer value not greater than `x`, as a `Float`. |
| `ceil(x: Float) -> Float` | Smallest integer value not less than `x`, as a `Float`. |
| `pow(x: Float, y: Float) -> Float` | `x` raised to the power `y` (`x^y`). |
| `round(x: Float) -> Float` | Nearest integer value as a `Float`. Halfway values round away from zero (`round(2.5)` is `3`, `round(-2.5)` is `-3`). |
| `len(s: String) -> Int` | Number of characters in `s`. |
| `chr(n: Int) -> Char` | The character with code point `n`. Out-of-range codes are a runtime error (`E0402`). |
| `char_at(s: String, index: Int) -> Char` | The character at byte position `index`. Out-of-range `index` is a runtime error (`E0232`). |
| `code_at(s: String, index: Int) -> Int` | The code point at byte position `index` (inverse of `chr`). Out-of-range `index` is `E0232`. |
| `to_int(s: String) -> Int` | Parses `s` as an integer after trimming surrounding whitespace; the whole remainder must parse or the result is `0`. |
| `to_float(s: String) -> Float` | Parses `s` as a float after trimming surrounding whitespace; the whole remainder must parse or the result is `0.0`. |
| `char_at(s: String, index: Int) -> Char` | The character at byte `index` of `s` (single-byte model). Out-of-range `index` is a runtime error (`E0232`). |
| `code_at(s: String, index: Int) -> Int` | The code point at byte `index` of `s`. Out-of-range `index` is `E0232`. |
| `upper(s: String) -> String` | A NEW string with ASCII letters folded to uppercase (`s` is untouched). |
| `lower(s: String) -> String` | A NEW string with ASCII letters folded to lowercase (`s` is untouched). |
| `trim(s: String) -> String` | A NEW string with leading and trailing ASCII whitespace removed (`s` is untouched). |
| `trim_start(s: String) -> String` | A NEW string with leading ASCII whitespace removed. |
| `trim_end(s: String) -> String` | A NEW string with trailing ASCII whitespace removed. |
| `contains(s: String, needle: String) -> Bool` | Whether `needle` occurs anywhere in `s`. |
| `starts_with(s: String, prefix: String) -> Bool` | Whether `s` begins with `prefix`. |
| `ends_with(s: String, suffix: String) -> Bool` | Whether `s` ends with `suffix`. |
| `split(s: String, sep: String) -> Array<Str>` | A NEW array of the parts of `s` between non-overlapping occurrences of `sep`. An empty `sep` is a runtime error (`E0402`). |
| `join(arr: Array<Str>, sep: String) -> String` | The elements of `arr` concatenated with `sep` between them. An empty array joins to `""`. |
| `find(s: String, needle: String) -> Int` | Byte offset of the FIRST occurrence of `needle` in `s`, or `-1` when absent. An empty `needle` matches at `0`. |
| `replace(s: String, from: String, to: String) -> String` | A NEW string with every non-overlapping occurrence of `from` swapped for `to` (left to right). An empty `from` never matches (`s` is copied). |
| `substring(s: String, start: Int, count: Int) -> String` | A NEW string holding `count` characters of `s` beginning at `start`. A negative `start`/`count`, or one reaching past the end, is a runtime error (`E0232`). |
| `repeat(s: String, n: Int) -> String` | A NEW string with `n` copies of `s` concatenated. A negative `n` is a runtime error (`E0402`); `n <= 0` yields `""`. |
| `pad_left(s: String, width: Int, fill: String) -> String` | A NEW string justified to `width` bytes with a cyclic `fill` on the left. An empty `fill` is a runtime error (`E0402`); `width <= len(s)` returns a copy of `s`. |
| `pad_right(s: String, width: Int, fill: String) -> String` | The same, justified on the right. |
| `push(arr: Array<T>, value: T) -> Array<T>` | A NEW array with `value` appended (value semantics: `arr` is untouched). |
| `set(arr: Array<T>, index: Int, value: T) -> Array<T>` | A NEW array with slot `index` replaced. Out-of-range `index` is a runtime error (`E0232`). |
| `insert(arr: Array<T>, index: Int, value: T) -> Array<T>` | A NEW array with `value` at `index`, later elements shifted right. `index` 0..=len is legal (len appends); anything else is `E0232`. |
| `remove(arr: Array<T>, index: Int) -> Array<T>` | A NEW array without the element at `index`, later elements shifted left. Out-of-range `index` is `E0232`. |
| `concat(a: Array<T>, b: Array<T>) -> Array<T>` | A NEW array with `a`'s elements followed by `b`'s (value semantics: both inputs untouched). Both arrays must hold the same element type. |
| `len(arr: Array<T>) -> Int` | Number of elements in `arr`. `len` on a `String` returns its character count. |
| `contains(arr: Array<T>, value: T) -> Bool` | Whether any element of `arr` equals `value`. Also exists on `String`s (substring search). |
| `index_of(arr: Array<T>, value: T) -> Int` | Index of the FIRST element equal to `value`, or `-1` when absent. |
| `reverse(arr: Array<T>) -> Array<T>` | A NEW array with the elements in reverse order (value semantics: `arr` is untouched). |
| `first(arr: Array<T>) -> T` | The first element of `arr`. An empty array is a runtime error (`E0402`). |
| `last(arr: Array<T>) -> T` | The last element of `arr`. An empty array is a runtime error (`E0402`). |
| `slice(arr: Array<T>, start: Int, length: Int) -> Array<T>` | A NEW array of `length` elements starting at `start`. Out-of-bounds `start`/`length` is a runtime error (`E0232`). |
| `sum(arr: Array<Int>) -> Int` | The sum of the elements (`0` for an empty array). Int accumulation checks for overflow (`E0402`). |
| `sum(arr: Array<Float>) -> Float` | The sum of the elements (`0.0` for an empty array). |
| `min(arr: Array<Int>) -> Int` | The smallest element. Empty and non-numeric arrays are errors (`E0402`/`E0404`). |
| `max(arr: Array<Int>) -> Int` | The largest element. Empty and non-numeric arrays are errors (`E0402`/`E0404`). |
| `min(arr: Array<Float>) -> Float` | The smallest element. |
| `max(arr: Array<Float>) -> Float` | The largest element. |
| `sort(arr: Array<Int>) -> Array<Int>` | A NEW array with the elements in ascending order (value semantics: `arr` is untouched). |
| `sort(arr: Array<Float>) -> Array<Float>` | A NEW array with the elements in ascending order. |
| `sort(arr: Array<String>) -> Array<String>` | A NEW array with the elements in ascending (lexicographic) order. |

### 9.2 File I/O and environment (Milestones 37–40)

| Signature | Behavior |
|-----------|----------|
| `read_file(path: String) -> String` | The file's whole text as one string. A file that cannot be read (missing, no permission, not UTF-8) is a runtime error (`E0802`). |
| `write_file(path: String, contents: String) -> Bool` | Creates or truncates `path` and writes `contents`. Returns `true` on success, `false` when the file could not be opened for writing (e.g. a missing parent directory). |
| `append_file(path: String, contents: String) -> Bool` | Creates `path` if needed, then appends `contents` (never truncates). Same `Bool` result. |
| `file_exists(path: String) -> Bool` | Whether `path` names an openable file. Missing permission or an I/O error counts as `false`. |
| `read_dir(path: String) -> Array<Str>` | The entry names of directory `path`, sorted, without `.` / `..` (dotfiles like `.gitignore` are kept). A directory that cannot be read (missing, no permission) is a runtime error (`E0802`). |
| `now_unix() -> Int` | Seconds since the Unix epoch (wall clock). |
| `now_ms() -> Int` | Milliseconds since the Unix epoch (wall clock). |
| `sleep_ms(ms: Int) -> Unit` | Pause the program for `ms` milliseconds. Negative values sleep not at all (no error). |
| `env_get(name: String) -> String` | The environment variable's value; an unset variable reads as `""` (no error path — branch on emptiness). |
| `remove_file(path: String) -> Bool` | Deletes the file at `path`. `true` on success, `false` when the file does not exist or cannot be deleted (does not remove directories). |

File paths are strings; forward slashes work on Windows. The builtins are
read-only consumers of their arguments (like `print` — arguments do not
move). UTF-8 is assumed for `read_file`'s contents.

Builtins are checked statically like user functions: arity violations are
`E0300`, argument type violations are `E0404`, and redefining a builtin with
`fn` is `E0302`.

## 9.1 Arrays (collections)

`Array<T>` is a dynamic, growable sequence of a built-in value type
(`Int`, `Float`, `Bool`, `String`, or `Char` — struct/enum elements are not
supported yet).

```kyro
let a: Array<Int> = [10, 20, 30]   // literal; element type inferred from
                                   // the elements when not annotated
print(a[0])                        // index read: 10
var b = push(a, 40)                // [10, 20, 30, 40] — a NEW array
b = set(b, 0, 99)                  // [99, 20, 30, 40]
print(len(b))                      // 4 (also works on strings)
```

- **Value semantics**: arrays behave like every other Kyro value. `push` and
  `set` return a new array; the input is never modified. Assigning an array
  to another variable copies the handle; observable behavior is as if the
  whole sequence were copied.
- **Element typing**: all elements of a literal must share one element type
  (`E0231`); only built-in value types may be elements (`E0230` for an
  empty literal with no annotation, `E0231` for mixed elements).
- **Indexing**: `arr[i]` requires an `Int` index (`E0400` otherwise) and
  checks bounds at runtime — out of range is `E0232`, matching the
  interpreter and native code.
- **Only `Array<T>` reads index**: other types are not indexable (`E0233`).

Values print as: `Int` in decimal; `Float` in shortest round-trip form without
a forced `.0` (`1.0` prints as `1`); `Bool` as `true`/`false`; `String`
verbatim; `Char` as itself; `Unit` as `()`.

## 10. Modules and imports (Milestone 12)

A Kyro program may span multiple files. One file is the entry point (the one
named on the command line); it and everything it transitively imports are
merged into one program before name resolution.

```kyro
// main.kyro
import math_utils
import shapes

fn main() {
    print(double(21))
    let p = origin()
    print(p.distance())
}
```

- **Syntax**: `import name` — one module per line, at the top of the file,
  before any other top-level item (`E0200` otherwise).
- **Resolution**: `name` names `name.kyro` in the same directory as the
  importing file. Imports are transitive: if `a` imports `b` and `b` imports
  `c`, then `a` can use `b`'s and `c`'s items.
- **Visibility**: everything is public. There is no `pub` keyword and no
  selective import.
- **No qualified names**: items are used by plain name (`double(21)`), as if
  declared in the importing file.
- **Diamond imports are safe**: a module imported by two files is loaded once.
- **Cycles** are errors (`E0251`); a missing module file is `E0250` with the
  expected path in the help text.
- **Name collisions** across files are duplicate-definition errors (`E0302`
  for functions, `E0211` for structs, `E0221`-class for enums and methods).
- `main` must exist exactly once, in the entry file (`E0500` otherwise).
- Diagnostics from any file point at that file's name and source line.

## 11. Generics (Milestone 13)

Kyro has minimal monomorphizing generics: generic functions, structs, and
enums. There are no bounds or `where` clauses; a type parameter stands for
exactly one concrete type per instantiation.

```kyro
fn id<T>(x: T) -> T {
    return x
}

struct Pair<A, B> {
    first: A,
    second: B
}

enum Option<T> {
    Some(T),
    None
}
```

- **Syntax**: `<A, B>` after the name of a `fn`, `struct`, or `enum`
  declaration. Empty `<>` is `E0200`; a duplicate parameter name is `E0952`.
- **Inference only**: there is no type-argument syntax. Type arguments come
  from call arguments (functions) and field/constructor expressions (structs
  and enums): `id(41)` instantiates `id__Int`; `Pair { first: 1, second: "s" }`
  instantiates `Pair__Int__Str`; `Some(5)` instantiates `Option__Int`.
- **No generic types in annotations**: a type annotation is a bare
  identifier, so `Option<T>` or `Pair<Int, String>` cannot be written
  anywhere. Generic values flow by inference: construct them and match on
  them in the same scope, or pass them to a generic function whose parameter
  is a bare type parameter (`fn f<T>(x: T)`). A generic function can only
  `match` on a bare `T` when `T` is instantiated with an enum type — the
  checker must know the matched value is an enum.
- **Under-determined arguments** are `E0950` ("cannot infer type argument")
  with help pointing at an annotation or argument that would determine them.
- **Instantiation model**: the checker solves each call site's type arguments,
  clones the generic body under the substitution, and checks the clone as a
  concrete function (name-mangled `name__T1__T2`, the `Type__method`
  convention). Generic structs and enums get one concrete copy per distinct
  argument list in the struct/enum tables; their variants are renamed
  `{Enum}__{Variant}` so variant names stay globally unique. Instantiations
  are deduplicated — one `fib__Int` no matter how many call sites.
- Bodies are checked per instantiation against concrete types; errors point
  at the instantiation. The move rule (`E0900`) applies per instantiation.
- **Scope**: type parameters are in scope only inside their declaration.
  An unknown or out-of-scope type parameter is `E0953` (a single-capital
  unknown name is also `E0953`; other unknown names stay `E0406`).
- After checking, the program contains only concrete types; the interpreter,
  IR, and native codegen see no generics.
- Wrong type-argument count is `E0951` (internal consistency check).
- Deferred: generic `impl` blocks, bounds/traits, const generics, explicit
  turbofish syntax `f::<Int>(x)`.

## 12. Execution model (current)

`kyro run` runs the program through the full front end, then interprets it:

1. Loader — reads the entry file and every transitively imported file
   (Milestone 12), merging them into one program.
2. Lexer and parser — lexical and syntax errors stop the pipeline.
3. `kyro-semantics` — resolves names, checks scopes, annotations, call
   signatures, argument types, return types, return paths on every branch,
   operator operand types, and the `main` signature. Any diagnostic stops the
   pipeline; nothing is executed.
4. Tree-walking interpreter — executes the checked program.

```text
$ kyro check main.kyro     # lex + parse + static checks, nothing executed
$ kyro run main.kyro       # all of the above, then execute
```

`kyro check` reports the same semantic diagnostics as `kyro run` (E0001,
E03xx, E04xx, E0500) without running anything.

Rules enforced statically:

- Every variable must be declared before use and is scoped to its block
  (`E0001`); inner blocks may shadow outer bindings.
- Assignments require a `var` binding (`E0403`) and the same type (`E0400`).
- Type annotations, arguments, conditions, operands, and return values must
  match the rules in [type-system.md](type-system.md).
- A function with a non-`Unit` return type must return on every path
  (`E0405`).
- Duplicate functions (`E0302`), duplicate parameters (`E0303`), redefining
  `print` (`E0302`), and an invalid or missing `main` (`E0500`) are errors.
- Unknown type names are `E0406`.

Runtime errors that remain:

- Integer overflow (`E0402`) and integer division/remainder by zero
  (`E0401`).
- Call depth above 512 frames (`E0600`).

Notes:

- Evaluation order: left to right, except that `&&`/`||` may skip the right
  operand. Both operands are still type-checked.
- `print` output produced before a runtime error is still written.
- A function call's result may be discarded; `Unit` results cannot be used as
  operands (`E0400`).

## 13. Not implemented (planned)

arrays, slices, tuples, traits, closures,
first-class functions, string interpolation, block comments, fixed
width integer types, floats of other widths, `Option`, `Result`, concurrency,
FFI. (Static type checking is implemented as of Milestone 2; `break`/
`continue` as of Milestone 3.5; `for ... in` integer ranges as of Milestone
3.6; `loop` as of Milestone 5.5; native code generation as of Milestone 4;
structs — declaration, literals, field access, field assignment, struct
parameters and copies — as of Milestone 7; struct-returning functions as of
Milestone 8; the move rule (structs have one owner; use-after-move is
compile-time error `E0900`, per ADR-0005 value semantics) as of Milestone 9;
plain enums and the match expression as of Milestone 10a; enum payloads
(constructors, pattern bindings) as of Milestone 10b; match guards as of
Milestone 10.1; methods (`impl` blocks, desugared `Type__method`) as of
Milestone 11; modules and imports as of Milestone 12; generics (functions,
structs, enums; monomorphized at call sites) as of Milestone 13; FFI as of
Desktop Phase 0 (`extern fn`); dynamic arrays (`Array<T>`, literals,
indexing, `push`/`set` with value semantics) as of the collections
milestone. Not yet: arrays of structs/enums, slices, selective imports,
qualified names (`mod::item`), `pub`, packages.)

See [roadmap.md](roadmap.md).
