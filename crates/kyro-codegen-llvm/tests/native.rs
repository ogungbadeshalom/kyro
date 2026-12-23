//! Native compilation faithfulness: Kyro source -> LLVM IR -> clang -> exe.
//! The compiled program's stdout must match the interpreter's.

use kyro_codegen_llvm::compile;

fn source_to_module(src: &str) -> kyro_ir::Module {
    let lexed = kyro_lexer::lex(src);
    let parsed = kyro_parser::parse(&lexed.tokens);
    let (diagnostics, program) = kyro_semantics::check_and_lower_program(&parsed.program);
    assert!(diagnostics.is_empty(), "semantics: {diagnostics:?}");
    kyro_ir::lower(&program).expect("lowering failed")
}

fn native_output(src: &str, name: &str) -> String {
    let module = source_to_module(src);
    let out = std::env::temp_dir().join(name);
    compile(&module, &out).expect("compile failed");
    let output = std::process::Command::new(&out)
        .output()
        .expect("run compiled exe");    // Windows printf translates \n to CRLF; the interpreter writes LF.
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

fn interpreter_output(src: &str) -> String {
    let lexed = kyro_lexer::lex(src);
    let parsed = kyro_parser::parse(&lexed.tokens);
    let (_, program) = kyro_semantics::check_and_lower_program(&parsed.program);
    kyro_interpreter::run(&program).output
}

#[test]
fn builds_hello_world_native() {
    let src = "fn main() {\nprint(\"Hello from Kyro!\")\n}\n";
    let native = native_output(src, "kyro-native-hello.exe");
    let interp = interpreter_output(src);
    assert_eq!(native, "Hello from Kyro!\n", "native output was {native:?}");
    assert_eq!(native, interp, "native {native:?} != interpreter {interp:?}");
}

#[test]
fn builds_arithmetic_native() {
    let src = "fn main() {\nprint(1 + 2 * 3)\nprint(7 / 2)\nprint(1.5 + 2.5)\n}\n";
    assert_eq!(native_output(src, "kyro-native-arith.exe"), "7\n3\n4\n".replace("\r\n", "\n"));
    assert_eq!(native_output(src, "kyro-native-arith.exe"), interpreter_output(src));
}

#[test]
fn builds_control_flow_native() {
    let src = "\
fn classify(n: Int) -> String {
    if n < 0 {
        return \"negative\"
    } else if n == 0 {
        return \"zero\"
    } else {
        return \"positive\"
    }
}

fn main() {
    print(classify(-5))
    print(classify(0))
    print(classify(5))
    var i = 0
    while i < 3 {
        i = i + 1
    }
    print(i)
}
";
    let expected = "negative\nzero\npositive\n3\n";
    assert_eq!(native_output(src, "kyro-native-flow.exe"), expected);
    assert_eq!(native_output(src, "kyro-native-flow.exe"), interpreter_output(src));
}

#[test]
fn builds_for_and_break_native() {
    let src = "\
fn main() {
    for i in 1..10 {
        if i % 2 == 0 {
            continue
        }
        if i > 7 {
            break
        }
        print(i)
    }
}
";
    let expected = "1\n3\n5\n7\n";
    assert_eq!(native_output(src, "kyro-native-for.exe"), expected);
    assert_eq!(native_output(src, "kyro-native-for.exe"), interpreter_output(src));
}

#[test]
fn builds_loop_native() {
    let src = "\
fn main() {
    var i = 0
    loop {
        i = i + 1
        if i % 2 == 0 {
            continue
        }
        if i > 7 {
            break
        }
        print(i)
    }
}
";
    let expected = "1\n3\n5\n7\n";
    assert_eq!(native_output(src, "kyro-native-loop.exe"), expected);
    assert_eq!(native_output(src, "kyro-native-loop.exe"), interpreter_output(src));
}

#[test]
fn builds_recursion_native() {
    let src = "\
fn fib(n: Int) -> Int {
    if n <= 1 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}

fn main() {
    print(fib(15))
}
";
    assert_eq!(native_output(src, "kyro-native-fib.exe"), "610\n".replace("\r\n", "\n"));
    assert_eq!(native_output(src, "kyro-native-fib.exe"), interpreter_output(src));
}

#[test]
fn builds_structs_native() {
    let src = "\
struct Point { x: Int, y: Int }

fn sum(p: Point) -> Int {
    return p.x + p.y
}

fn main() {
    let p = Point { x: 3, y: 4 }
    print(p.x + p.y)
    print(sum(p))
    var c = Point { x: 1, y: 1 }
    c.x = c.x + 41
    print(c.x)
}
";
    let expected = "7\n7\n42\n".replace("\r\n", "\n");
    assert_eq!(native_output(src, "kyro-native-structs.exe"), expected);
    assert_eq!(native_output(src, "kyro-native-structs.exe"), interpreter_output(src));
}

#[test]
fn builds_struct_returns_native() {
    let src = "\
struct Point { x: Int, y: Int }

fn make(x: Int, y: Int) -> Point {
    return Point { x: x, y: y }
}

fn swap(p: Point) -> Point {
    return Point { x: p.y, y: p.x }
}

fn main() {
    let p = make(3, 4)
    print(p.x + p.y)
    let s = swap(p)
    print(s.x)
    print(s.y)
    print(make(10, 20).x)
}
";
    let expected = "7\n4\n3\n10\n".replace("\r\n", "\n");
    assert_eq!(native_output(src, "kyro-native-structret.exe"), expected);
    assert_eq!(native_output(src, "kyro-native-structret.exe"), interpreter_output(src));
}

#[test]
fn builds_enums_native() {
    let src = "\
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
        Red => \"red\"
        Green => \"green\"
        Blue => \"blue\"
    }
}

fn flip(t: Toggle) -> Toggle {
    return match t {
        On => Off
        Off => On
    }
}

fn label(t: Toggle) -> String {
    return match t {
        On => \"on\"
        _ => \"off\"
    }
}

fn main() {
    print(name(Red))
    print(name(Green))
    print(name(Blue))
    let t = flip(On)
    print(label(t))
    print(label(flip(Off)))
    print(label(On))
}
";
    let expected = "red\ngreen\nblue\noff\non\non\n".replace("\r\n", "\n");
    assert_eq!(native_output(src, "kyro-native-enums.exe"), expected);
    assert_eq!(native_output(src, "kyro-native-enums.exe"), interpreter_output(src));
}

#[test]
fn builds_payload_enums_native() {
    let src = "\
enum Shape {
    Circle(Float),
    Rect(Float, Float),
    Point
}

fn area(s: Shape) -> Float {
    return match s {
        Circle(r) => 3.0 * r * r
        Rect(w, h) => w * h
        Point => 0.0
    }
}

fn unit() -> Shape {
    return Circle(2.0)
}

fn main() {
    print(area(Circle(1.0)))
    print(area(Rect(3.0, 4.0)))
    print(area(Point))
    let s = unit()
    print(area(s))
    print(area(Rect(2.0, 5.0)))
}
";
    let expected = "3\n12\n0\n12\n10\n".replace("\r\n", "\n");
    assert_eq!(native_output(src, "kyro-native-payloadenums.exe"), expected);
    assert_eq!(
        native_output(src, "kyro-native-payloadenums.exe"),
        interpreter_output(src)
    );
}

#[test]
fn builds_match_guards_native() {
    let src = "\
enum Shape {
    Circle(Float),
    Rect(Float, Float),
    Point
}

fn area(s: Shape) -> Float {
    return match s {
        Circle(r) if r > 10.0 => 100.0
        Circle(r) => 3.0 * r * r
        Rect(w, h) if w == h => w * h
        Rect(w, h) => w * h + 1.0
        Point => 0.0
    }
}

fn main() {
    print(area(Circle(1.0)))
    print(area(Circle(20.0)))
    print(area(Rect(3.0, 3.0)))
    print(area(Rect(3.0, 4.0)))
    print(area(Point))
}
";
    let expected = "3\n100\n9\n13\n0\n".replace("\r\n", "\n");
    assert_eq!(native_output(src, "kyro-native-guards.exe"), expected);
    assert_eq!(
        native_output(src, "kyro-native-guards.exe"),
        interpreter_output(src)
    );
}

#[test]
fn builds_methods_native() {
    let src = "\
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

enum Shape {
    Circle(Float),
    Point
}

impl Shape {
    fn describe(self) -> String {
        return match self {
            Circle(_) => \"circle\"
            Point => \"point\"
        }
    }
}

fn make() -> Shape {
    return Circle(2.0)
}

fn main() {
    let r = Rect { w: 3.0, h: 4.0 }
    print(r.area())
    print(r.area())
    print(r.widen(1.0))
    print(make().describe())
    let s = Point
    print(s.describe())
}
";
    // 3*4=12 (twice), (3+1)*4=16, circle, point.
    let expected = "12\n12\n16\ncircle\npoint\n".replace("\r\n", "\n");
    assert_eq!(native_output(src, "kyro-native-methods.exe"), expected);
    assert_eq!(
        native_output(src, "kyro-native-methods.exe"),
        interpreter_output(src)
    );
}

#[test]
fn builds_builtins_native() {    let src = "\
fn main() {
    print(abs(-5))
    print(min(3, -2))
    print(max(3, -2))
    print(sqrt(4.0))
    print(floor(2.7))
    print(ceil(2.1))
    print(pow(2.0, 10.0))
    print(round(2.5))
    print(round(-2.5))
    print(len(\"Kyro\"))
    print(upper(\"KyRo\"))
    print(lower(\"KyRo\"))
    print(trim(\"   padded   \"))
    print(contains(\"kyro language\", \"age\"))
    print(contains(\"kyro language\", \"xy\"))
    print(starts_with(\"kyro language\", \"kyro\"))
    print(ends_with(\"kyro language\", \"age\"))
}
";
    // Floats print via %.17g: sqrt(4.0)=2, floor(2.7)=2, ceil(2.1)=3,
    // pow(2,10)=1024, round(2.5)=3, round(-2.5)=-3 (round-half-away-from-zero).
    let expected = "5\n-2\n3\n2\n2\n3\n1024\n3\n-3\n4\nKYRO\nkyro\npadded\ntrue\nfalse\ntrue\ntrue\n";
    assert_eq!(
        native_output(src, "kyro-native-builtins.exe"),
        expected.replace("\r\n", "\n")
    );
    assert_eq!(
        native_output(src, "kyro-native-builtins.exe"),
        interpreter_output(src)
    );
}

#[test]
fn builds_generics_native() {
    let src = "\
fn id<T>(x: T) -> T {
    return x
}

struct Pair<A, B> {
    first: A,
    second: B
}

fn main() {
    print(id(41) + 1)
    print(id(\"hi\"))
    let p = Pair { first: 1, second: \"s\" }
    print(p.first)
    print(p.second)
    let q = Pair { first: \"a\", second: 2 }
    print(q.first)
    print(q.second)
}
";
    let expected = "42\nhi\n1\ns\na\n2\n".replace("\r\n", "\n");
    assert_eq!(native_output(src, "kyro-native-generics.exe"), expected);
    assert_eq!(
        native_output(src, "kyro-native-generics.exe"),
        interpreter_output(src)
    );
}

#[test]
fn builds_string_concat_native() {
    // Runtime concat through the malloc-backed helper: constants,
    // variables, and every Str/Char mix. The exe's output must match
    // the interpreter's.
    let src = "\
fn main() {
    let a = \"foo\"
    let b = \"bar\"
    print(a + b)
    print(a + \"!\")
    print(\"?\" + b)
    print(chr(97) + chr(98))
    let built = \"x\" + a + b
    print(built)
    print(built == \"xfoobar\")
    print(\"abc\" < \"abd\")
}
";
    assert_eq!(
        native_output(src, "kyro-native-concat.exe"),
        interpreter_output(src)
    );
}

#[test]
fn builds_chr_native() {
    let src = "\
fn main() {
    print(chr(65))
    print(chr(97))
    let letter = chr(66)
    print(letter + \"!\")
}
";
    assert_eq!(
        native_output(src, "kyro-native-chr.exe"),
        interpreter_output(src)
    );
}

#[test]
fn builds_extern_native() {
    // Phase 0 FFI: a Kyro program calls kd_version() from the linked
    // kyro-desktop static library. The interpreter cannot execute foreign
    // code â€” only `kyro build` can.
    let src = "\
extern fn kd_version() -> Int

fn main() {
    print(kd_version())
}
";
    assert_eq!(native_output(src, "kyro-native-extern.exe"), "1\n");
}

#[test]
fn builds_arrays_native() {
    // Collections: literals, indexing, push/set (value semantics), and
    // out-of-bounds behavior live in the native runtime helpers.
    let src = "\
fn sum(items: Array<Int>) -> Int {
    var total = 0
    var i = 0
    while i < 3 {
        total = total + items[i]
        i = i + 1
    }
    return total
}

fn main() {
    let a: Array<Int> = [10, 20, 30]
    print(a[0])
    print(a[2])
    print(sum(a))
    var b: Array<Int> = [1, 2]
    b = push(b, sum(a))
    print(b[2])
    b = set(b, 0, 100)
    print(b[0])
    print(b[1])
    print(len(b))
    let words = push([\"go\"], \"kyro\")
    print(len(words))
}
";
    assert_eq!(
        native_output(src, "kyro-native-arrays.exe"),
        "10\n30\n60\n60\n100\n2\n3\n2\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_contains_native() {
    // contains/index_of scan the array in a runtime helper; Str elements
    // compare by content (strcmp), Float elements by widened bits.
    let src = "\
fn main() {
    let a = [1, 2, 3]
    print(contains(a, 2))
    print(contains(a, 9))
    print(index_of(a, 3))
    print(index_of(a, 9))
    let words = [\"alpha\", \"beta\"]
    print(contains(words, \"beta\"))
    print(contains(words, \"gamma\"))
    print(index_of(words, \"beta\"))
    print(index_of(words, \"zeta\"))
    let f = [1.5, 2.5]
    print(contains(f, 2.5))
    print(f[1] + 0.5)
}
";
    assert_eq!(
        native_output(src, "kyro-native-arrfind.exe"),
        "true\nfalse\n2\n-1\ntrue\nfalse\n1\n-1\ntrue\n3\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_reverse_native() {
    // reverse copies elements in reverse order into a fresh array; the
    // input is untouched. Str and Float elements move as raw i64 slots.
    let src = "\
fn main() {
    let a = [1, 2, 3]
    let r = reverse(a)
    print(r[0])
    print(r[2])
    print(a[0])
    let words = [\"alpha\", \"beta\"]
    print(reverse(words)[0])
    let f = [1.5, 2.5]
    print(reverse(f)[1])
    print(len(reverse(a)))
}
";
    assert_eq!(
        native_output(src, "kyro-native-arrrev.exe"),
        "3\n1\n1\nbeta\n1.5\n3\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_split_join_native() {
    // split -> fresh Array<Str> of NUL-terminated parts; join concatenates
    // the string elements with the separator between them.
    let src = "\
fn main() {
    let parts = split(\"a,b,c\", \",\")
    print(len(parts))
    print(parts[0])
    print(parts[2])
    print(join(parts, \"-\"))
    print(join([\"\"], \",\"))
    let words = split(\"one two three\", \" \")
    print(join(words, \"\"))
    print(split(\"a,,b\", \",\")[1] == \"\")
    print(len(split(\"single\", \",\")))
    let doubled = push(split(\"x\", \",\"), \"y\")
    print(join(doubled, \"+\"))
}
";
    assert_eq!(
        native_output(src, "kyro-native-splitjoin.exe"),
        "3\na\nc\na-b-c\n\nonetwothree\ntrue\n1\nx+y\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_find_replace_native() {
    // find returns the first byte offset or -1 (empty needle matches at
    // 0); replace swaps every non-overlapping occurrence (empty `from`
    // copies the input).
    let src = "\
fn main() {
    print(find(\"hello\", \"ll\"))
    print(find(\"hello\", \"z\"))
    print(find(\"hello\", \"\"))
    print(find(\"aaa\", \"aa\"))
    print(replace(\"a,b,c\", \",\", \"-\"))
    print(replace(\"x x x\", \"x\", \"yy\"))
    print(replace(\"aaa\", \"aa\", \"b\"))
    print(replace(\"abc\", \"\", \"z\"))
    print(replace(\"abc\", \"z\", \"q\"))
    let fixed = replace(\"x x\", \"x\", \"y\")
    print(find(fixed, \"y\") + 1)
}
";
    assert_eq!(
        native_output(src, "kyro-native-findreplace.exe"),
        "2\n-1\n0\n0\na-b-c\nyy yy yy\nba\nabc\nabc\n1\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_substring_native() {
    // substring copies s[start, start+count) into a fresh NUL-terminated
    // buffer; negative or past-the-end ranges panic with E0232.
    let src = "\
fn main() {
    print(substring(\"hello\", 1, 3))
    print(substring(\"kyro\", 0, 2) + \"!\")
    print(substring(\"abc\", 0, 0))
    print(len(substring(\"abcdef\", 2, 2)))
    let at = find(\"abc\", \"b\")
    print(substring(\"abc\", at, 1))
    print(substring(\"edge\", 1, 3))
    print(substring(\"solo\", 0, 4))
}
";
    assert_eq!(
        native_output(src, "kyro-native-substring.exe"),
        "ell\nky!\n\n2\nb\ndge\nsolo\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_repeat_pad_native() {
    // repeat concatenates n copies; pad justifies with a cyclic fill
    // (ASCII byte-wise); width <= len copies the input.
    let src = "\
fn main() {
    print(repeat(\"ab\", 3))
    print(repeat(\"x\", 1))
    print(repeat(\"q\", 0))
    print(len(repeat(\"abc\", 4)))
    print(pad_left(\"7\", 3, \"0\"))
    print(pad_left(\"42\", 2, \"0\"))
    print(pad_right(\"7\", 3, \".\"))
    print(pad_right(\"a\", 5, \"-=\"))
    print(pad_left(\"x\", 4, \"ab\"))
    print(\"[\" + pad_left(\"5\", 4, \" \") + \"]\")
}
";
    assert_eq!(
        native_output(src, "kyro-native-repeatpad.exe"),
        "ababab\nx\n\n12\n007\n42\n7..\na-=-=\nabax\n[   5]\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_char_at_code_at_native() {
    // Bounds-checked single-byte reads: char_at yields the Char, code_at
    // its i64 code. Out-of-range indexes panic with E0232.
    let src = "\
fn main() {
    print(char_at(\"kyro\", 0))
    print(char_at(\"kyro\", 3))
    print(code_at(\"A\", 0))
    print(code_at(\"z\", 0))
    print(chr(code_at(\"a\", 0)) == char_at(\"sausage\", 2))
    print(char_at(\"x\", 0) + char_at(\"y\", 0))
    print(code_at(\"abc\", 2) - code_at(\"abc\", 0))
    print(char_at(substring(\"hello\", 1, 3), 1))
}
";
    assert_eq!(
        native_output(src, "kyro-native-charat.exe"),
        "k\no\n65\n122\nfalse\nxy\n2\nl\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_to_int_to_float_native() {
    // Parsing is trim+strict: surrounding whitespace is skipped, then the
    // whole remainder must parse; trailing garbage voids (0 / 0.0).
    let src = "\
fn main() {
    print(to_int(\"42\"))
    print(to_int(\"-7\") + 1)
    print(to_int(\"12abc\"))
    print(to_int(\"abc\"))
    print(to_int(\"\"))
    print(to_float(\"2.5\") * 2.0)
    print(to_float(\"-3.25\"))
    print(to_float(\"10\"))
    print(to_float(\"nope\"))
    print(to_int(\"  99\"))
    print(len(\"x\") + to_int(\"2\"))
}
";
    assert_eq!(
        native_output(src, "kyro-native-toint.exe"),
        "42\n-6\n0\n0\n0\n5\n-3.25\n10\n0\n99\n3\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_float_abs_and_trim_variants_native() {
    // Float abs goes through llvm.fabs; trim_start/trim_end strip one
    // side only. All-whitespace inputs trim to "".
    let src = "\
fn main() {
    print(abs(-2.5))
    print(abs(3.25))
    print(abs(-7) + abs(2))
    print(trim_start(\"  hi \"))
    print(trim_end(\"  hi \"))
    print(trim_start(\"\\t\\n x\"))
    print(trim_end(\"x \\r\\n\"))
    print(trim_start(\"nospace\"))
    print(trim_end(\"nospace\"))
    print(len(trim_start(\"   \")))
}
";
    assert_eq!(
        native_output(src, "kyro-native-floatabs.exe"),
        "2.5\n3.25\n9\nhi \n  hi\nx\nx\nnospace\nnospace\n0\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_insert_remove_native() {
    // insert shifts elements right (index len appends); remove shifts
    // left. Both return fresh arrays; raw i64 slot moves.
    let src = "\
fn main() {
    let a = [1, 2, 3]
    let b = insert(a, 1, 9)
    print(b[0])
    print(b[1])
    print(b[2])
    print(b[3])
    print(a[1])
    let tail = insert(a, 3, 4)
    print(tail[3])
    print(len(tail))
    let head = insert(a, 0, 0)
    print(head[0])
    let g = remove(a, 0)
    print(g[0])
    print(g[1])
    print(len(g))
    let last = remove(a, 2)
    print(last[0])
    print(len(last))
    let f = [1.5, 2.5]
    print(insert(f, 1, 9.5)[2])
    let w = [\"x\", \"y\"]
    print(remove(w, 0)[0])
    print(len(remove(insert(a, 1, 9), 0)))
}
";
    assert_eq!(
        native_output(src, "kyro-native-insrem.exe"),
        "1\n9\n2\n3\n2\n4\n4\n0\n2\n3\n2\n1\n2\n2.5\ny\n3\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_concat_native() {
    // concat joins two same-element arrays into a fresh one; both inputs
    // untouched; composition with sum/sort works.
    let src = "\
fn main() {
    let a = [1, 2]
    let b = [3, 4]
    let c = concat(a, b)
    print(len(c))
    print(c[0])
    print(c[3])
    print(a[0])
    let f = concat([1.5], [2.5])
    print(f[1])
    let w = concat([\"x\"], [\"y\", \"z\"])
    print(w[2])
    print(len(concat(slice(a, 0, 0), slice(b, 0, 0))))
    print(sum(concat(a, [10])))
    print(sort(concat(b, [0]))[0])
}
";
    assert_eq!(
        native_output(src, "kyro-native-concat.exe"),
        "4\n1\n4\n1\n2.5\nz\n0\n13\n0\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_sum_native() {
    // Int sums accumulate as i64; Float sums as f64 (elements stored as
    // their i64 bits, read back with a bitcast).
    let src = "\
fn main() {
    let a = [1, 2, 3]
    print(sum(a))
    let f = [1.5, 2.5]
    print(sum(f))
    let scaled = set([5, 5], 1, 7)
    print(sum(scaled))
    let neg = [-1, -2, 3]
    print(sum(neg))
    let pushed = push([10], 20)
    print(sum(pushed))
}
";
    assert_eq!(
        native_output(src, "kyro-native-arrsum.exe"),
        "6\n4\n12\n0\n30\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_min_max_native() {
    // min/max fold over numeric elements (Int via icmp, Float via fcmp
    // on bitcast values); empty arrays panic E0402 like the evaluator.
    let src = "\
fn main() {
    let a = [3, 1, 2]
    print(min(a))
    print(max(a))
    let f = [1.5, 2.5]
    print(min(f))
    print(max(f))
    print(max(f) - min(f))
    let singles = set([7], 0, 9)
    print(min(singles))
    let neg = [-5, 2]
    print(max(neg))
    print(min(max(a), 2))
    let scaled = push(a, 10)
    print(max(scaled))
    print(min(3, 5))
    print(max(3, 5))
}
";
    assert_eq!(
        native_output(src, "kyro-native-arrminmax.exe"),
        "1\n3\n1.5\n2.5\n1\n9\n2\n2\n10\n3\n5\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_slice_native() {
    // slice copies `count` elements from `start` into a fresh array;
    // raw i64 slot moves (Str/Float included). Out-of-bounds panics.
    let src = "\
fn main() {
    let a = [1, 2, 3, 4, 5]
    let mid = slice(a, 1, 3)
    print(mid[0])
    print(mid[2])
    print(len(mid))
    print(a[0])
    let f = [1.5, 2.5, 3.5]
    print(slice(f, 1, 2)[0])
    let words = [\"alpha\", \"beta\", \"gamma\"]
    print(slice(words, 1, 2)[1])
    print(len(slice(a, 0, 0)))
    print(sum(slice(a, 2, 3)))
}
";
    assert_eq!(
        native_output(src, "kyro-native-arrslice.exe"),
        "2\n4\n3\n1\n2.5\ngamma\n0\n12\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_sort_native() {
    // Selection sort ascending into a fresh array; the input is untouched.
    // Int/Float/Str helpers; Bool/Char ride the int helper (zext order).
    let src = "\
fn main() {
    let a = [3, 1, 2]
    let s = sort(a)
    print(s[0])
    print(s[2])
    print(a[0])
    let f = [2.5, 1.5, 3.5]
    print(sort(f)[1])
    let words = [\"pear\", \"apple\", \"fig\"]
    print(sort(words)[0])
    let neg = [-2, 7, -5]
    print(sort(neg)[0])
    let dup = [2, 2, 1]
    print(sort(dup)[1])
    let sorted = [1, 2, 3]
    print(len(sort(sorted)))
    print(sum(sort([5, 1, 3])))
}
";
    assert_eq!(
        native_output(src, "kyro-native-arrsort.exe"),
        "1\n3\n3\n2.5\napple\n-5\n2\n3\n9\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_array_first_last_native() {
    // first/last return the boundary element widened on store, narrowed
    // back on read (Bool/Char trunc, Str inttoptr, Float bitcast). Empty
    // arrays panic E0402 like the evaluator.
    let src = "\
fn main() {
    let a = [3, 1, 2]
    print(first(a))
    print(last(a))
    let f = [1.5, 2.5]
    print(first(f) + last(f))
    let words = [\"x\", \"y\"]
    print(last(words))
    let b: Array<Bool> = [true, false]
    print(first(b))
    print(last(b))
    let c: Array<Char> = ['m', 'n']
    print(first(c))
    print(first(sort(a)))
    print(last(reverse(a)))
    let single = [9]
    print(first(single) == last(single))
}
";
    assert_eq!(
        native_output(src, "kyro-native-arredge.exe"),
        "3\n2\n4\ny\ntrue\nfalse\nm\n1\n3\ntrue\n".replace("\r\n", "\n")
    );
}

#[test]
fn builds_extern_string_return_native() {
    // Phase 6: an extern returning String copies the host's borrowed
    // pointer at the call site. Pairs with the kyro-desktop slot cache.
    let src = "\
extern fn kd_slot_text(handle: Int) -> String
extern fn kd_file_read(handle: Int, path: String) -> Bool
extern fn kd_window_create(title: String, w: Int, h: Int) -> Int
extern fn kd_window_destroy(handle: Int)

fn main() {
    let h = kd_window_create(\"probe\", 32, 24)
    if kd_file_read(h, \"C:/Users/NEW USER/AppData/Local/Temp/kyro_sample.txt\") {
        print(\"loaded\")
    } else {
        print(\"missing\")
    }
    let text = kd_slot_text(h)
    print(text)
    kd_window_destroy(h)
}
";
    // The sample file is created by the kyro-desktop test run; when it
    // exists the first line is alpha.
    let sample = std::env::temp_dir().join("kyro_sample.txt");
    if sample.is_file() {
        assert_eq!(native_output(src, "kyro-native-extstr.exe"), "loaded\n\n".replace("\r\n", "\n"));
    } else {
        assert_eq!(native_output(src, "kyro-native-extstr.exe"), "missing\n\n".replace("\r\n", "\n"));
    }
}

#[test]
fn builds_extern_line_staging_native() {
    // The viewer's flow: read a file, stage a cached line, borrow it.
    let src = "\
extern fn kd_slot_text(handle: Int) -> String
extern fn kd_file_read(handle: Int, path: String) -> Bool
extern fn kd_slot_line(handle: Int, index: Int) -> Bool
extern fn kd_slot_line_count(handle: Int) -> Int
extern fn kd_window_create(title: String, w: Int, h: Int) -> Int
extern fn kd_window_destroy(handle: Int)

fn main() {
    let h = kd_window_create(\"probe\", 32, 24)
    if kd_file_read(h, \"C:/Users/NEW USER/AppData/Local/Temp/kyro_sample.txt\") {
        print(kd_slot_line_count(h))
        if kd_slot_line(h, 0) {
            print(kd_slot_text(h))
        }
    }
    kd_window_destroy(h)
}
";
    let sample = std::env::temp_dir().join("kyro_sample.txt");
    if sample.is_file() {
        assert_eq!(native_output(src, "kyro-native-lines.exe"), "3\nalpha\n".replace("\r\n", "\n"));
    }
}


#[test]
fn builds_drop_order_native() {
    // Drop-order pressure: strings bound in loops, conditionally moved,
    // revived, and passed to functions. The exe must run to completion
    // (exit 0 — a double-free or use-after-free aborts) and match the
    // interpreter exactly.
    let src = "\
fn main() {
    var greeting = \"loop\"
    var i = 0
    while i < 50 {
        let per = repeat(\"x\", 3)
        greeting = greeting + per
        i = i + 1
    }
    print(len(greeting))
    print(greeting == greeting)
    let revived = \"before\"
    var revived = revived
    revived = \"after\"
    print(revived)
}

fn consume(word: String) -> Int {
    let n = len(word)
    if n > 3 {
        return n
    }
    return 0
}

fn main2() {
    let big = repeat(\"ab\", 10)
    print(consume(big))
    let small = \"no\"
    print(consume(small))
}
";
    assert_eq!(
        native_output(src, "kyro-native-drop.exe"),
        interpreter_output(src)
    );
}


#[test]
fn builds_aggregate_ownership_native() {
    // M35a: element-level unique copies. Strings entering arrays and struct
    // fields, and String arguments into user calls (which drop their String
    // parameters), must be owned copies on the native path. Shared buffers
    // would be use-after-free (binding scope-drop) or double-free (callee
    // parameter drop); either aborts the exe. Must run clean and match the
    // interpreter exactly.
    let src = "\
fn main() {
    var i = 0
    var total = 0
    while i < 50 {
        let tag = \"item\"
        let words = [tag, \"const\"]
        total = total + measure(words[0])
        let box = Label { text: tag, size: 2 }
        total = total + len(box.text)
        i = i + 1
    }
    print(total)
    let one = \"solo\"
    let one = \"solo\"
    let held = push([one, one], one)
    print(held[1])
    print(measure(\"literal\"))
}

fn measure(word: String) -> Int {
    let marker = word + \"!\"
    return len(marker)
}

struct Label { text: String, size: Int }
";
    assert_eq!(
        native_output(src, "kyro-native-aggregate.exe"),
        interpreter_output(src)
    );
}

#[test]
fn drops_struct_field_strings_native() {
    // M35b deep ownership: String field slots drop at scope exit and on
    // overwrite. Under drop pressure (loops building structs from
    // bindings, FieldAssign overwrite, struct arguments, struct return,
    // payload-enum payload) every buffer must be freed exactly once — a
    // use-after-free or double-free aborts the exe with a heap error.
    let src = "\
fn main() {
    var i = 0
    var total = 0
    while i < 50 {
        var name = \"ada\"
        var box = Label { text: name, size: 1 }
        total = total + len(box.text)
        box.text = \"grace\"
        total = total + len(box.text)
        box.text = box.text
        let twin = box
        total = total + len(twin.text)
        let rebuilt = Label { text: twin.text + \"!\", size: 2 }
        total = total + len(rebuilt.text)
        let n = consume(twin)
        total = total + n
        let made = make(name)
        total = total + len(made.text)
        name = \"bob\"
        let held = Held(name)
        total = total + unpack(held)
        i = i + 1
    }
    print(total)
}
fn consume(box: Label) -> Int {
    return len(box.text)
}

fn make(word: String) -> Label {
    let box = Label { text: word + \"-made\", size: 2 }
    return box
}

fn unpack(shape: Shape) -> Int {
    return len(match shape {
        Held(v) => v,
        Empty => \"none\",
    })
}

enum Shape {
    Held(String),
    Empty
}

struct Label { text: String, size: Int }
";
    assert_eq!(
        native_output(src, "kyro-native-field-drops.exe"),
        interpreter_output(src)
    );
}

#[test]
fn drops_array_tables_native() {
    // M35c: array tables free at scope exit (shared-element model: tables
    // are unique, element buffers are bump-arena). A 50-iteration
    // drop-pressure loop over Array<Str> and Array<Int> — literals, push,
    // sort, slice, concat, a shared handle copy, an Array<Str> param, and
    // an Array return. Must exit cleanly (real frees, no heap error) and
    // match the interpreter.
    let src = "\
fn main() {
    var words = [\"alpha\", \"beta\", \"gamma\"]
    var i = 0
    var total = 0
    while i < 50 {
        let fresh = [\"x\" + \"y\", words[0]]
        let pushed = push(fresh, words[1])
        let sorted = sort(pushed)
        let sliced = slice(sorted, 1, 3)
        let joined = concat(sliced, words)
        total = total + len(joined[0]) + len(joined[2])
        let copy = sorted
        let built = build(words)
        total = total + len(built[3])
        let nums = [1, 2, 3]
        let more = push(nums, i)
        total = total + more[3]
        words = push(words, \"tick\")
        i = i + 1
    }
    print(total)
    print(len(words))
}

fn build(items: Array<String>) -> Array<String> {
    return push(items, \"tail\")
}
";
    assert_eq!(
        native_output(src, "kyro-native-arr-drops.exe"),
        interpreter_output(src)
    );
}
#[test]
fn borrowed_string_params_native_no_double_free() {
    // A borrowed param skips the call-site copy AND the callee-side
    // drop: heavy pressure must not free the caller's buffer.
    let src = "fn consume(s: &String) -> Int {\n    return len(s) + code_at(s, 0)\n}\nfn main() {\n    var total = 0\n    for i in 0..200 {\n        let tag = \"iteration\"\n        total = total + consume(tag) + consume(tag)\n    }\n    print(total)\n    let again = \"more\"\n    print(consume(again))\n    print(len(again))\n}";
    let native = native_output(src, "m36a_borrowed_native");
    let interp = interpreter_output(src);
    assert_eq!(native, interp, "native vs interpreter mismatch");
}
#[test]
fn builds_draw_pixel_checksum_native() {
    // Phase 8c regression: draw a deterministic scene, read pixels back
    // through the host ABI (single-pixel form), print a checksum. The
    // framebuffer is software, so the result is stable with no window
    // ever shown.
    let src = "\
extern fn kd_window_create(title: String, w: Int, h: Int) -> Int
extern fn kd_window_destroy(handle: Int)
extern fn kd_draw_clear(handle: Int, color: Int)
extern fn kd_draw_rect(handle: Int, x: Int, y: Int, w: Int, h: Int, color: Int)
extern fn kd_draw_read_pixel(handle: Int, x: Int, y: Int) -> Int

fn main() {
    let h = kd_window_create(\"probe\", 8, 6)
    kd_draw_clear(h, 0x112233)
    kd_draw_rect(h, 1, 1, 3, 2, 0xFF0000)
    var total = 0
    var y = 0
    while y < 6 {
        var x = 0
        while x < 8 {
            total = total + kd_draw_read_pixel(h, x, y)
            x = x + 1
        }
        y = y + 1
    }
    print(total)
    kd_window_destroy(h)
}
";
    let output = native_output(src, "kyro-native-drawpx.exe");
    // Deterministic: cleared background BGRA(0x112233) = 0xFF112233 on
    // 42 pixels, 3x2 rect BGRA(0xFF0000) = 0xFFFF0000 on 6 pixels
    // (x..x+w, y..y+h exclusive). Checksum is the sum of the signed i64
    // words the ABI returns.
    let bg = 0xFF112233_u32 as i64;
    let rect = 0xFFFF0000_u32 as i64;
    let expected = bg * 42 + rect * 6;
    assert_eq!(output, format!("{expected}\n").replace("\r\n", "\n"));
}

#[test]
fn file_io_roundtrips_native() {
    // Each test run gets a fresh temp file; the Kyro program writes,
    // appends, reads back, and checks existence — all through the
    // native helpers (@kyro_file_write/append/read/exists).
    let dir = std::env::temp_dir().join(format!("kyro_native_io_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("native_io.txt").to_string_lossy().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    print(file_exists(\"{path}\"))\n    print(write_file(\"{path}\", \"one\"))\n    print(append_file(\"{path}\", \"two\"))\n    print(read_file(\"{path}\"))\n    print(file_exists(\"{path}\"))\n}}"
    );
    let output = native_output(&src, "kyro-native-fileio.exe");
    assert_eq!(output, "false\ntrue\ntrue\nonetwo\ntrue\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn read_dir_roundtrips_native() {
    // The native @kyro_read_dir helper (FindFirstFileA/FindNextFileA)
    // must match the interpreter: sorted names, no "." / "..".
    let dir = std::env::temp_dir().join(format!("kyro_native_dir_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    std::fs::write(dir.join("beta.txt"), "b").unwrap();
    std::fs::write(dir.join("alpha.txt"), "a").unwrap();
    let good = dir.to_string_lossy().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    let names = read_dir(\"{good}\")\n    print(len(names))\n    print(names[0])\n    print(names[1])\n}}"
    );
    let output = native_output(&src, "kyro-native-readdir.exe");
    assert_eq!(output, "2\nalpha.txt\nbeta.txt\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn env_and_remove_roundtrip_native() {
    // The native @kyro_env_get (getenv + NULL->"" mapping) and
    // @kyro_remove_file (C remove) must match the interpreter.
    std::env::set_var("KYRO_NATIVE_VAR", "native-env");
    let dir = std::env::temp_dir().join(format!("kyro_native_rm_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("doomed.txt").to_string_lossy().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    print(env_get(\"KYRO_NATIVE_VAR\"))\n    print(remove_file(\"{path}\"))\n    write_file(\"{path}\", \"x\")\n    print(remove_file(\"{path}\"))\n    print(file_exists(\"{path}\"))\n}}"
    );
    let output = native_output(&src, "kyro-native-envrm.exe");
    assert_eq!(output, "native-env\nfalse\ntrue\nfalse\n");
    std::env::remove_var("KYRO_NATIVE_VAR");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn time_builtins_native() {
    // Native @kyro_now_unix/_time64, @kyro_now_ms (_ftime64_s FILETIME
    // rebased to the Unix epoch), and @kyro_sleep_ms (Win32 Sleep) must
    // match the interpreter's shape: guards pass, clock runs.
    let src = "fn main() {\n    let a = now_unix()\n    print(a > 1700000000)\n    sleep_ms(20)\n    let b = now_ms()\n    print(b > 0)\n}";
    let output = native_output(src, "kyro-native-time.exe");
    assert_eq!(output, "true\ntrue\n");
}