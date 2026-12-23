//! Lowering, validation, and faithfulness tests.
//!
//! Every program here runs through two paths that must agree exactly:
//! AST interpreter, and Kyro IR (lower -> validate -> evaluate).

use kyro_interpreter::{self as ast_interp};
use kyro_ir::{self as ir, lower, validate, ValueType};

fn source_to_program(src: &str) -> kyro_ast::Program {
    let lexed = kyro_lexer::lex(src);
    assert!(
        lexed.diagnostics.is_empty(),
        "lexer: {:?}",
        lexed.diagnostics
    );
    let parsed = kyro_parser::parse(&lexed.tokens);
    assert!(
        parsed.diagnostics.is_empty(),
        "parser: {:?}",
        parsed.diagnostics
    );
    let diagnostics = kyro_semantics::check(&parsed.program);
    assert!(
        diagnostics.is_empty(),
        "semantics: {:?}",
        diagnostics
    );
    parsed.program
}

fn both_outputs(src: &str) -> (String, String) {
    let program = source_to_program(src);
    let ast = ast_interp::run(&program);

    let module = lower(&program).expect("lowering failed");
    let ir_diagnostics = validate(&module);
    assert!(
        ir_diagnostics.is_empty(),
        "IR validation failed: {ir_diagnostics:?}"
    );
    let ir = ir::run(&module);

    (ast.output, ir.output)
}

fn assert_same_output(src: &str) {
    let (ast, ir) = both_outputs(src);
    assert_eq!(ast, ir, "AST and IR outputs diverge");
}

fn assert_same_error(src: &str) -> (&'static str, &'static str) {
    let program = source_to_program(src);
    let ast = ast_interp::run(&program);
    let module = lower(&program).expect("lowering failed");
    let ir_diagnostics = validate(&module);
    assert!(
        ir_diagnostics.is_empty(),
        "IR validation failed: {ir_diagnostics:?}"
    );
    let ir = ir::run(&module);
    let ast_code = ast.error.expect("expected an AST error").code;
    let ir_code = ir.error.expect("expected an IR error").code;
    assert_eq!(ast_code, ir_code, "AST and IR errors diverge");
    (ast_code, ir_code)
}

fn read_example(name: &str) -> String {
    let mut path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.pop(); // crates
    path.pop(); // repository root
    path.push("examples");
    path.push(name);
    path.push("main.kyro");
    std::fs::read_to_string(path).expect("example exists")
}

#[test]
fn lowers_and_matches_on_hello_world() {
    assert_same_output(&read_example("hello_world"));
}

#[test]
fn lowers_and_matches_on_variables() {
    assert_same_output(&read_example("variables"));
}

#[test]
fn lowers_and_matches_on_functions() {
    assert_same_output(&read_example("functions"));
}

#[test]
fn lowers_and_matches_on_control_flow() {
    assert_same_output(&read_example("control_flow"));
}

#[test]
fn lowers_and_matches_arithmetic_and_precedence() {
    assert_same_output(
        "fn main() {\nprint(1 + 2 * 3)\nprint(10 - 3 - 2)\nprint(7 / 2)\nprint(7 % 2)\nprint(1.5 + 2.5)\nprint((1 + 2) * 3)\n}",
    );
}

#[test]
fn lowers_and_matches_while_loop() {
    assert_same_output("\
fn main() {
    var i = 1
    var total = 0
    while i <= 10 {
        total = total + i
        i = i + 1
    }
    print(total)
}
");
}

#[test]
fn lowers_and_matches_break_and_continue() {
    assert_same_output("\
fn main() {
    var i = 0
    var seen = 0
    while true {
        i = i + 1
        if i == 3 {
            continue
        }
        if i > 6 {
            break
        }
        seen = seen + i
    }
    print(i)
    print(seen)
}
");
}

#[test]
fn lowers_and_matches_loop_blocks() {
    assert_same_output("\
fn main() {
    var i = 0
    loop {
        i = i + 1
        if i % 2 == 0 {
            continue
        }
        if i > 6 {
            break
        }
        print(i)
    }
}
");
}

#[test]
fn lowers_and_matches_builtins() {
    assert_same_output("\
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
    print(pow(9.0, 0.5) == sqrt(9.0))
    print(len(\"Kyro\"))
    print(abs(min(-9, 4)))
    print(upper(\"KyRo\"))
    print(lower(\"KyRo\"))
    print(trim(\"   padded   \"))
    print(contains(\"kyro language\", \"age\"))
    print(contains(\"kyro language\", \"xy\"))
    print(starts_with(\"kyro language\", \"kyro\"))
    print(starts_with(\"kyro language\", \"age\"))
    print(ends_with(\"kyro language\", \"age\"))
    print(ends_with(\"kyro language\", \"kyro\"))
    print(upper(\"\") + lower(\"Z\") + trim(\"  a b  \"))
}
");
}

#[test]
fn lowers_and_matches_builtins_in_user_functions() {
    assert_same_output("\
fn distance(a: Float, b: Float) -> Float {
    return sqrt((a - b) * (a - b))
}

fn main() {
    print(distance(3.0, 1.0))
    print(len(\"\") + max(1, 2))
}
");
}

#[test]
fn lowers_and_matches_break_in_nested_if() {
    assert_same_output("\
fn main() {
    var i = 0
    while i < 100 {
        i = i + 1
        if i % 7 == 0 {
            break
        }
    }
    print(i)
}
");
}

#[test]
fn lowers_and_matches_for_loop() {
    assert_same_output("\
fn main() {
    var total = 0
    for i in 0..5 {
        total = total + i
    }
    print(total)
}
");
}

#[test]
fn lowers_and_matches_for_loop_with_break_and_continue() {
    assert_same_output("\
fn main() {
    for i in 0..10 {
        if i % 2 == 0 {
            continue
        }
        if i > 5 {
            break
        }
        print(i)
    }
}
");
}

#[test]
fn lowers_and_matches_nested_for_loops() {
    assert_same_output("\
fn main() {
    for i in 0..3 {
        for j in 0..3 {
            if j > i {
                continue
            }
            print(i * 10 + j)
        }
    }
}
");
}

#[test]
fn for_loop_with_expression_bounds() {
    assert_same_output("\
fn limit() -> Int {
    return 4
}

fn main() {
    var n = 1
    for i in n..limit() {
        print(i)
    }
}
");
}

#[test]
fn lowers_and_matches_recursion() {
    assert_same_output("\
fn fib(n: Int) -> Int {
    if n <= 1 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}

fn main() {
    print(fib(15))
}
");
}

#[test]
fn lowers_and_matches_nested_if_else() {
    assert_same_output("\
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
}
");
}

#[test]
fn lowers_and_matches_string_operations() {
    assert_same_output("fn main() {\nprint(\"Hello, \" + \"Kyro\")\nprint(\"a\" < \"b\")\n}");
}

#[test]
fn lowers_and_matches_shadowing() {
    assert_same_output("\
fn main() {
    let x = 1
    if true {
        let x = 2
        print(x)
    }
    print(x)
}
");
}

#[test]
fn drops_run_at_scope_exit() {
    // Drops are invisible to output (they free memory), but the program
    // must behave identically on all three paths with drops interleaved:
    // normal scope exit, early return past live bindings, and break out
    // of a loop that owns strings.
    assert_same_output("\
fn main() {
    let a = \"one\"
    if true {
        let inner = \"two\"
        print(inner)
    }
    print(a)
    var b = \"seed\"
    var i = 0
    while i < 3 {
        let per = \"turn\"
        print(per + a)
        i = i + 1
        if i == 2 {
            break
        }
    }
    print(b)
}

fn early(s: String) -> Int {
    let n = len(s)
    let marker = \"x\"
    if n > 2 {
        return n
    }
    return 0
}

fn main2() {
    print(early(\"hello\"))
    print(early(\"ab\"))
}
");
}

#[test]
fn string_copy_on_rebind_stays_faithful() {
    // Every String binding owns a unique copy on the native path; these
    // aliasing patterns must not change observable behavior. Rebinding a
    // string moves it (M33), so the source is used once, then revived by
    // assignment to a fresh value.
    assert_same_output("\
fn main() {
    let s = \"shared\"
    let t = s
    print(t)
    var u = \"first\"
    u = \"second\"
    print(u)
    print(t)
}

fn echo(word: String) -> String {
    let doubled = word + word
    return doubled
}

fn main2() {
    print(echo(\"ab\"))
    let got = echo(\"z\")
    print(got)
}
");
}

#[test]
fn lowers_and_matches_short_circuit() {
    assert_same_output("fn main() {\nprint(false && (1 == 2))\nprint(true || (1 == 2))\n}");
}

#[test]
fn lowers_and_matches_short_circuit_inside_if_arm() {
    // Regression: an `&&` inside an if-arm left the arm's true tail block
    // (not its entry block) unterminated, because the merge jump was
    // emitted into the entry block instead of the tail.
    assert_same_output("\
fn main() {
    var pressed = false
    var clicks = 0
    if pressed && clicks > 0 {
        clicks = clicks + 1
    }
    pressed = false
    print(clicks)
    if !pressed || clicks == 1 {
        print(\"second\")
    }
}");
}

#[test]
fn lowers_and_matches_unary_operators() {
    assert_same_output("fn main() {\nprint(-5)\nprint(-1.5)\nprint(!false)\n}");
}

#[test]
fn lowers_and_matches_structs() {
    assert_same_output("\
struct Point { x: Int, y: Int }

fn sum(p: Point) -> Int {
    return p.x + p.y
}

fn main() {
    let p = Point { x: 3, y: 4 }
    print(p.x + p.y)
    print(sum(p))
}
");
}

#[test]
fn lowers_and_matches_struct_field_assignment() {
    assert_same_output("\
struct Counter { n: Int }

fn main() {
    var c = Counter { n: 1 }
    c.n = c.n + 9
    print(c.n)
}
");
}

#[test]
fn lowers_and_matches_struct_copy_and_reassign() {
    assert_same_output("\
struct Pair { a: Int, b: Int }

fn main() {
    let p = Pair { a: 1, b: 2 }
    let q = p
    print(q.a + q.b)
    var r = Pair { a: 10, b: 20 }
    r = q
    print(r.a + r.b)
}
");
}

#[test]
fn lowers_and_matches_struct_returns() {
    assert_same_output("\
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
    var r = make(1, 1)
    r = swap(r)
    print(r.x)
}
");
}

#[test]
fn lowers_and_matches_struct_return_from_literal_binding() {
    // Returning a struct held in a variable, not a literal.
    assert_same_output("\
struct Counter { n: Int }

fn bump(c: Counter) -> Counter {
    var out = c
    out.n = out.n + 1
    return out
}

fn main() {
    let c = bump(Counter { n: 41 })
    print(c.n)
}
");
}

#[test]
fn lowers_and_matches_plain_enums() {
    // Plain enums are Int tags in the IR: constructors, match arms in
    // source order, wildcard, match in let position, enum params/returns.
    assert_same_output("\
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
    let c = Green
    print(name(c))
}
");
}

#[test]
fn lowers_and_matches_payload_enums() {
    // Payload enums flatten to [tag, ...payload slots]; constructors build
    // the layout field-wise and pattern bindings read the active variant's
    // payloads.
    assert_same_output("\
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
");
}

#[test]
fn lowers_and_matches_match_guards() {
    // Guards: `pattern if condition => body`. A false guard falls through
    // to later arms; the interpreter, IR evaluator, and native code must
    // all agree on which arm wins.
    assert_same_output("\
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
");
}

#[test]
fn lowers_and_matches_methods() {
    // Methods desugar to `Type__method`; the receiver passes field-wise
    // (a copy — the binding stays owned by the caller).
    assert_same_output("\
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
");
}

#[test]
fn matches_integer_overflow_error() {
    let (ast_code, ir_code) = assert_same_error("fn main() {\nprint(9223372036854775807 + 1)\n}");
    assert_eq!(ast_code, "E0402");
    assert_eq!(ir_code, "E0402");
}

#[test]
fn matches_division_by_zero_error() {
    let (ast_code, ir_code) = assert_same_error("fn main() {\nprint(1 / 0)\n}");
    assert_eq!(ast_code, "E0401");
    assert_eq!(ir_code, "E0401");
}

#[test]
fn matches_runaway_recursion_error() {
    let (ast_code, ir_code) = assert_same_error("fn f() -> Int {\nreturn f()\n}\nfn main() {\nprint(f())\n}");
    assert_eq!(ast_code, "E0600");
    assert_eq!(ir_code, "E0600");
}

#[test]
fn ir_validator_accepts_every_example() {
    for name in ["hello_world", "variables", "functions", "control_flow"] {
        let program = source_to_program(&read_example(name));
        let module = lower(&program).expect("lowering failed");
        let diagnostics = validate(&module);
        assert!(
            diagnostics.is_empty(),
            "{name}: IR validation failed: {diagnostics:?}"
        );
    }
}

#[test]
fn every_function_block_is_terminated() {
    let program = source_to_program(&read_example("control_flow"));
    let module = lower(&program).expect("lowering failed");
    for function in &module.functions {
        for (index, block) in function.blocks.iter().enumerate() {
            assert!(
                block.terminator.is_some(),
                "{} block {} has no terminator",
                function.name,
                index
            );
        }
    }
}

#[test]
fn values_are_typed_and_unique() {
    let program = source_to_program(&read_example("functions"));
    let module = lower(&program).expect("lowering failed");
    let factorial = module
        .functions
        .iter()
        .find(|f| f.name == "factorial")
        .expect("factorial exists");
    assert!(!factorial.value_types.is_empty());
    assert!(factorial
        .value_types
        .iter()
        .all(|ty| !matches!(ty, ValueType::Unit)));
}

#[test]
fn validator_catches_a_missing_terminator() {
    use kyro_ast::BinaryOp;
    use kyro_diagnostics::Span;
    use kyro_ir::{Constant, FunctionBuilder, Instruction, ValueType};

    // Build a function whose block has instructions but no terminator.
    let mut builder = FunctionBuilder::new("broken", Span::point(0), vec![ValueType::Int]);
    let value = builder.constant(Constant::Int(1), Span::point(0));
    let doubled = builder.binary(BinaryOp::Add, value, value, Span::point(0));
    assert_eq!(doubled, kyro_ir::ValueId(1));
    builder.emit(Instruction::Const {
        target: kyro_ir::ValueId(2),
        value: Constant::Int(3),
        span: Span::point(0),
    });

    let function = builder.finish();
    let module = kyro_ir::Module {
        functions: vec![function],
        externs: Vec::new(),
    };
    let diagnostics = validate(&module);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "E0703"),
        "expected E0703, got {diagnostics:?}"
    );
}

#[test]
fn validator_catches_type_mismatch_in_store() {
    use kyro_diagnostics::Span;
    use kyro_ir::{Constant, FunctionBuilder, ValueType};

    let mut builder = FunctionBuilder::new("mismatch", Span::point(0), vec![ValueType::Unit]);
    let slot = builder.add_slot("text", ValueType::Str, true, Span::point(0));
    let number = builder.constant(Constant::Int(1), Span::point(0));
    builder.store(slot, number, Span::point(0));
    let unit = builder.constant(Constant::Unit, Span::point(0));
    builder.ret(vec![unit], Span::point(0));

    let function = builder.finish();
    let module = kyro_ir::Module {
        functions: vec![function],
        externs: Vec::new(),
    };
    let diagnostics = validate(&module);
    assert!(
        diagnostics.iter().any(|d| d.code == "E0705"),
        "expected E0705, got {diagnostics:?}"
    );
}

#[test]
fn validator_catches_an_untyped_slot_reference() {
    use kyro_diagnostics::Span;
    use kyro_ir::{Constant, FunctionBuilder, ValueType};

    let mut builder = FunctionBuilder::new("badload", Span::point(0), vec![ValueType::Unit]);
    let missing = kyro_ir::SlotId(99);
    let loaded = builder.load(missing, Span::point(0));
    let _ = loaded;
    let unit = builder.constant(Constant::Unit, Span::point(0));
    builder.ret(vec![unit], Span::point(0));

    let function = builder.finish();
    let module = kyro_ir::Module {
        functions: vec![function],
        externs: Vec::new(),
    };
    let diagnostics = validate(&module);
    assert!(
        diagnostics.iter().any(|d| d.code == "E0702"),
        "expected E0702, got {diagnostics:?}"
    );
}

// ---- String ops: concat forms, chr, string comparison ----

#[test]
fn lowers_and_matches_char_concat_forms() {
    // Str+Str, Str+Char, Char+Str, Char+Char: all yield String.
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = \"ab\"\n\
        \x20   let b = \"cd\"\n\
        \x20   print(a + b)\n\
        \x20   print(a + \"e\")\n\
        \x20   print(\"f\" + a)\n\
        \x20   print(chr(120) + chr(121))\n\
        }",
    );
}

#[test]
fn lowers_and_matches_chr_builtin() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(chr(65))\n\
        \x20   print(chr(97))\n\
        \x20   let letter = chr(66)\n\
        \x20   print(letter + \"!\")\n\
        }",
    );
}

#[test]
fn lowers_and_matches_string_comparison() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(\"apple\" < \"banana\")\n\
        \x20   print(\"same\" == \"same\")\n\
        \x20   print(\"same\" != \"other\")\n\
        \x20   print(\"zeta\" > \"alpha\")\n\
        \x20   if \"apple\" < \"banana\" {\n\
        \x20       print(\"ordered\")\n\
        \x20   }\n\
        }",
    );
}
#[test]
fn lowers_and_matches_array_literals_and_indexing() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a: Array<Int> = [10, 20, 30]\n\
        \x20   print(a[0])\n\
        \x20   print(a[2])\n\
        \x20   let words: Array<String> = [\"alpha\", \"beta\"]\n\
        \x20   print(words[1])\n\
        \x20   let flags: Array<Bool> = [true, false, true]\n\
        \x20   print(flags[1])\n\
        }",
    );
}

#[test]
fn lowers_and_matches_array_push_set_len() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   var a: Array<Int> = [1, 2]\n\
        \x20   a = push(a, 3)\n\
        \x20   a = push(a, 4)\n\
        \x20   print(a[0] + a[1] + a[2] + a[3])\n\
        \x20   a = set(a, 1, 100)\n\
        \x20   print(a[1])\n\
        \x20   print(a[0])\n\
        \x20   print(len(a))\n\
        \x20   let words = push([\"x\"], \"yy\")\n\
        \x20   print(len(words))\n\
        }",
    );
}

#[test]
fn lowers_and_matches_array_contains_index_of() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [1, 2, 3]\n\
        \x20   print(contains(a, 2))\n\
        \x20   print(contains(a, 9))\n\
        \x20   print(index_of(a, 3))\n\
        \x20   print(index_of(a, 9))\n\
        \x20   let words = [\"alpha\", \"beta\"]\n\
        \x20   print(contains(words, \"beta\"))\n\
        \x20   print(contains(words, \"gamma\"))\n\
        \x20   print(index_of(words, \"beta\"))\n\
        \x20   print(index_of(words, \"zeta\"))\n\
        \x20   let f = [1.5, 2.5]\n\
        \x20   print(contains(f, 2.5))\n\
        \x20   print(f[1] + 0.5)\n\
        }",
    );
}

#[test]
fn lowers_and_matches_array_reverse() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [1, 2, 3]\n\
        \x20   let r = reverse(a)\n\
        \x20   print(r[0])\n\
        \x20   print(r[2])\n\
        \x20   print(a[0])\n\
        \x20   let words = [\"alpha\", \"beta\"]\n\
        \x20   print(reverse(words)[0])\n\
        \x20   let f = [1.5, 2.5]\n\
        \x20   print(reverse(f)[1])\n\
        \x20   print(len(reverse(a)))\n\
        }",
    );
}

#[test]
fn lowers_and_matches_split_join() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let parts = split(\"a,b,c\", \",\")\n\
        \x20   print(len(parts))\n\
        \x20   print(parts[0])\n\
        \x20   print(parts[2])\n\
        \x20   print(join(parts, \"-\"))\n\
        \x20   print(join([\"\"], \",\"))\n\
        \x20   let words = split(\"one two three\", \" \")\n\
        \x20   print(join(words, \"\"))\n\
        \x20   print(split(\"a,,b\", \",\")[1] == \"\")\n\
        \x20   print(len(split(\"single\", \",\")))\n\
        \x20   let doubled = push(split(\"x\", \",\"), \"y\")\n\
        \x20   print(join(doubled, \"+\"))\n\
        }",
    );
}

#[test]
fn split_empty_separator_matches_error() {    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   let parts = split(\"a,b\", \"\")\n\
        \x20   print(parts)\n\
        }",
    );
    assert_eq!(ast_code, "E0402");
    assert_eq!(ir_code, "E0402");
}

#[test]
fn lowers_and_matches_array_slice() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [1, 2, 3, 4, 5]\n\
        \x20   let mid = slice(a, 1, 3)\n\
        \x20   print(mid[0])\n\
        \x20   print(mid[2])\n\
        \x20   print(len(mid))\n\
        \x20   print(a[0])\n\
        \x20   let f = [1.5, 2.5, 3.5]\n\
        \x20   print(slice(f, 1, 2)[0])\n\
        \x20   let words = [\"alpha\", \"beta\", \"gamma\"]\n\
        \x20   print(slice(words, 1, 2)[1])\n\
        \x20   print(len(slice(a, 0, 0)))\n\
        \x20   print(sum(slice(a, 2, 3)))\n\
        }",
    );
}

#[test]
fn slice_out_of_bounds_matches_error() {
    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   let a: Array<Int> = [1, 2, 3]\n\
        \x20   print(slice(a, 1, 5))\n\
        }",
    );
    assert_eq!(ast_code, "E0232");
    assert_eq!(ir_code, "E0232");
}

#[test]
fn lowers_and_matches_array_sort() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [3, 1, 2]\n\
        \x20   let s = sort(a)\n\
        \x20   print(s[0])\n\
        \x20   print(s[2])\n\
        \x20   print(a[0])\n\
        \x20   let f = [2.5, 1.5, 3.5]\n\
        \x20   print(sort(f)[1])\n\
        \x20   let words = [\"pear\", \"apple\", \"fig\"]\n\
        \x20   print(sort(words)[0])\n\
        \x20   let neg = [-2, 7, -5]\n\
        \x20   print(sort(neg)[0])\n\
        \x20   let dup = [2, 2, 1]\n\
        \x20   print(sort(dup)[1])\n\
        \x20   let sorted = [1, 2, 3]\n\
        \x20   print(len(sort(sorted)))\n\
        \x20   print(sum(sort([5, 1, 3])))\n\
        }",
    );
}

#[test]
fn lowers_and_matches_array_first_last() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [3, 1, 2]\n\
        \x20   print(first(a))\n\
        \x20   print(last(a))\n\
        \x20   let f = [1.5, 2.5]\n\
        \x20   print(first(f) + last(f))\n\
        \x20   let words = [\"x\", \"y\"]\n\
        \x20   print(last(words))\n\
        \x20   let b: Array<Bool> = [true, false]\n\
        \x20   print(first(b))\n\
        \x20   print(last(b))\n\
        \x20   let c: Array<Char> = ['m', 'n']\n\
        \x20   print(first(c))\n\
        \x20   print(first(sort(a)))\n\
        \x20   print(last(reverse(a)))\n\
        \x20   let single = [9]\n\
        \x20   print(first(single) == last(single))\n\
        }",
    );
}

#[test]
fn first_last_empty_matches_error() {
    // Empty array literals cannot infer their element type (E0230), so
    // build one at runtime through slice with count 0... which also can't
    // be written (slice(0,0) is legal but the array must exist). The
    // empty case is therefore exercised by construction only: an out of
    // bounds that mirrors the panic path is the closest reachable error.
    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   let a = [1, 2, 3]\n\
        \x20   let empty = slice(a, 0, 0)\n\
        \x20   print(first(empty))\n\
        }",
    );
    assert_eq!(ast_code, "E0402");
    assert_eq!(ir_code, "E0402");
}

#[test]
fn lowers_and_matches_find_replace() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(find(\"hello\", \"ll\"))\n\
        \x20   print(find(\"hello\", \"z\"))\n\
        \x20   print(find(\"hello\", \"\"))\n\
        \x20   print(find(\"aaa\", \"aa\"))\n\
        \x20   print(replace(\"a,b,c\", \",\", \"-\"))\n\
        \x20   print(replace(\"x x x\", \"x\", \"yy\"))\n\
        \x20   print(replace(\"aaa\", \"aa\", \"b\"))\n\
        \x20   print(replace(\"abc\", \"\", \"z\"))\n\
        \x20   print(replace(\"abc\", \"z\", \"q\"))\n\
        \x20   let fixed = replace(\"x x\", \"x\", \"y\")\n\
        \x20   print(find(fixed, \"y\") + 1)\n\
        }",
    );
}

#[test]
fn lowers_and_matches_substring() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(substring(\"hello\", 1, 3))\n\
        \x20   print(substring(\"kyro\", 0, 2) + \"!\")\n\
        \x20   print(substring(\"abc\", 0, 0))\n\
        \x20   print(len(substring(\"abcdef\", 2, 2)))\n\
        \x20   let at = find(\"abc\", \"b\")\n\
        \x20   print(substring(\"abc\", at, 1))\n\
        \x20   print(substring(\"edge\", 1, 3))\n\
        \x20   print(substring(\"solo\", 0, 4))\n\
        }",
    );
}

#[test]
fn substring_out_of_bounds_matches_error() {
    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   print(substring(\"abc\", 1, 5))\n\
        }",
    );
    assert_eq!(ast_code, "E0232");
    assert_eq!(ir_code, "E0232");
}

#[test]
fn lowers_and_matches_char_at_code_at() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(char_at(\"kyro\", 0))\n\
        \x20   print(char_at(\"kyro\", 3))\n\
        \x20   print(code_at(\"A\", 0))\n\
        \x20   print(code_at(\"z\", 0))\n\
        \x20   print(chr(code_at(\"a\", 0)) == char_at(\"sausage\", 2))\n\
        \x20   print(char_at(\"x\", 0) + char_at(\"y\", 0))\n\
        \x20   print(code_at(\"abc\", 2) - code_at(\"abc\", 0))\n\
        \x20   print(char_at(substring(\"hello\", 1, 3), 1))\n\
        }",
    );
}

#[test]
fn char_at_out_of_bounds_matches_error() {
    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   print(char_at(\"abc\", 3))\n\
        }",
    );
    assert_eq!(ast_code, "E0232");
    assert_eq!(ir_code, "E0232");
}

#[test]
fn lowers_and_matches_to_int_to_float() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(to_int(\"42\"))\n\
        \x20   print(to_int(\"-7\") + 1)\n\
        \x20   print(to_int(\"12abc\"))\n\
        \x20   print(to_int(\"abc\"))\n\
        \x20   print(to_int(\"\"))\n\
        \x20   print(to_float(\"2.5\") * 2.0)\n\
        \x20   print(to_float(\"-3.25\"))\n\
        \x20   print(to_float(\"10\"))\n\
        \x20   print(to_float(\"nope\"))\n\
        \x20   print(to_int(\"  99\"))\n\
        \x20   print(len(\"x\") + to_int(\"2\"))\n\
        }",
    );
}

#[test]
fn lowers_and_matches_repeat_pad() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(repeat(\"ab\", 3))\n\
        \x20   print(repeat(\"x\", 1))\n\
        \x20   print(repeat(\"q\", 0))\n\
        \x20   print(len(repeat(\"abc\", 4)))\n\
        \x20   print(pad_left(\"7\", 3, \"0\"))\n\
        \x20   print(pad_left(\"42\", 2, \"0\"))\n\
        \x20   print(pad_right(\"7\", 3, \".\"))\n\
        \x20   print(pad_right(\"a\", 5, \"-=\"))\n\
        \x20   print(pad_left(\"x\", 4, \"ab\"))\n\
        \x20   print(\"[\" + pad_left(\"5\", 4, \" \") + \"]\")\n\
        }",
    );
}

#[test]
fn repeat_negative_count_matches_error() {
    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   print(repeat(\"a\", 0 - 2))\n\
        }",
    );
    assert_eq!(ast_code, "E0402");
    assert_eq!(ir_code, "E0402");
}

#[test]
fn lowers_and_matches_float_abs_and_trim_variants() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(abs(-2.5))\n\
        \x20   print(abs(3.25))\n\
        \x20   print(abs(-7) + abs(2))\n\
        \x20   print(trim_start(\"  hi \"))\n\
        \x20   print(trim_end(\"  hi \"))\n\
        \x20   print(trim_start(\"\\t\\n x\"))\n\
        \x20   print(trim_end(\"x \\r\\n\"))\n\
        \x20   print(trim_start(\"nospace\"))\n\
        \x20   print(trim_end(\"nospace\"))\n\
        \x20   print(len(trim_start(\"   \")))\n\
        }",
    );
}

#[test]
fn lowers_and_matches_array_insert_remove() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [1, 2, 3]\n\
        \x20   let b = insert(a, 1, 9)\n\
        \x20   print(b[0])\n\
        \x20   print(b[1])\n\
        \x20   print(b[2])\n\
        \x20   print(b[3])\n\
        \x20   print(a[1])\n\
        \x20   let tail = insert(a, 3, 4)\n\
        \x20   print(tail[3])\n\
        \x20   print(len(tail))\n\
        \x20   let head = insert(a, 0, 0)\n\
        \x20   print(head[0])\n\
        \x20   let g = remove(a, 0)\n\
        \x20   print(g[0])\n\
        \x20   print(g[1])\n\
        \x20   print(len(g))\n\
        \x20   let last = remove(a, 2)\n\
        \x20   print(last[0])\n\
        \x20   print(len(last))\n\
        \x20   let f = [1.5, 2.5]\n\
        \x20   print(insert(f, 1, 9.5)[2])\n\
        \x20   let w = [\"x\", \"y\"]\n\
        \x20   print(remove(w, 0)[0])\n\
        \x20   print(len(remove(insert(a, 1, 9), 0)))\n\
        }",
    );
}

#[test]
fn insert_out_of_bounds_matches_error() {
    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   let a = [1, 2]\n\
        \x20   print(insert(a, 3, 9))\n\
        }",
    );
    assert_eq!(ast_code, "E0232");
    assert_eq!(ir_code, "E0232");
}

#[test]
fn remove_out_of_bounds_matches_error() {
    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   let a = [1, 2]\n\
        \x20   print(remove(a, 2))\n\
        }",
    );
    assert_eq!(ast_code, "E0232");
    assert_eq!(ir_code, "E0232");
}

#[test]
fn lowers_and_matches_array_concat() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [1, 2]\n\
        \x20   let b = [3, 4]\n\
        \x20   let c = concat(a, b)\n\
        \x20   print(len(c))\n\
        \x20   print(c[0])\n\
        \x20   print(c[3])\n\
        \x20   print(a[0])\n\
        \x20   let f = concat([1.5], [2.5])\n\
        \x20   print(f[1])\n\
        \x20   let w = concat([\"x\"], [\"y\", \"z\"])\n\
        \x20   print(w[2])\n\
        \x20   print(len(concat(slice(a, 0, 0), slice(b, 0, 0))))\n\
        \x20   print(sum(concat(a, [10])))\n\
        \x20   print(sort(concat(b, [0]))[0])\n\
        }",
    );
}

#[test]
fn lowers_and_matches_array_sum() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [1, 2, 3]\n\
        \x20   print(sum(a))\n\
        \x20   let f = [1.5, 2.5]\n\
        \x20   print(sum(f))\n\
        \x20   let pushed = push([10], 20)\n\
        \x20   print(sum(pushed))\n\
        \x20   let scaled = set([5, 5], 1, 7)\n\
        \x20   print(sum(scaled))\n\
        \x20   let neg = [-1, -2, 3]\n\
        \x20   print(sum(neg))\n\
        }",
    );
}

#[test]
fn lowers_and_matches_array_min_max() {
    assert_same_output(
        "\nfn main() {\n\
        \x20   let a = [3, 1, 2]\n\
        \x20   print(min(a))\n\
        \x20   print(max(a))\n\
        \x20   let f = [1.5, 2.5]\n\
        \x20   print(min(f))\n\
        \x20   print(max(f))\n\
        \x20   print(max(f) - min(f))\n\
        \x20   let singles = set([7], 0, 9)\n\
        \x20   print(min(singles))\n\
        \x20   let neg = [-5, 2]\n\
        \x20   print(max(neg))\n\
        \x20   print(min(max(a), 2))\n\
        \x20   let scaled = push(a, 10)\n\
        \x20   print(max(scaled))\n\
        }",
    );
}

#[test]
fn min_max_scalar_builtin_still_lowers() {
    // The pre-existing scalar min/max (Int, Int) builtins keep working
    // through the static-signature path; arrays take the generic path.
    assert_same_output(
        "\nfn main() {\n\
        \x20   print(min(3, 5))\n\
        \x20   print(max(3, 5))\n\
        \x20   let a = [4, 2]\n\
        \x20   print(min(a) + max(1, 9))\n\
        }",
    );
}

#[test]
fn user_sum_function_still_lowers() {
    // A user `fn sum(p: Point)` takes the normal call path (struct arg
    // expansion), not the array-builtin shortcut.
    assert_same_output(
        "\nstruct Point { x: Int, y: Int }\n\
        fn sum(p: Point) -> Int {\n\
        \x20   return p.x + p.y\n\
        }\n\
        fn main() {\n\
        \x20   let p = Point { x: 3, y: 4 }\n\
        \x20   print(sum(p))\n\
        }",
    );
}

#[test]
fn lowers_and_matches_array_in_function_and_loop() {
    assert_same_output(
        "\nfn sum(items: Array<Int>) -> Int {\n\
        \x20   var total = 0\n\
        \x20   var i = 0\n\
        \x20   while i < 4 {\n\
        \x20       total = total + items[i]\n\
        \x20       i = i + 1\n\
        \x20   }\n\
        \x20   return total\n\
        }\n\
        fn main() {\n\
        \x20   let a: Array<Int> = [5, 10, 15, 20]\n\
        \x20   print(sum(a))\n\
        \x20   let doubled = push(a, sum(a))\n\
        \x20   print(doubled[4])\n\
        }",
    );
}

#[test]
fn array_index_out_of_bounds_matches_error() {
    let (ast_code, ir_code) = assert_same_error(
        "\nfn main() {\n\
        \x20   let a: Array<Int> = [1, 2, 3]\n\
        \x20   print(a[7])\n\
        }",
    );
    assert_eq!(ast_code, "E0232");
    assert_eq!(ir_code, "E0232");
}


#[test]
fn aggregate_string_ownership_stays_faithful() {
    // M35a element-level unique copies: strings entering arrays and struct
    // fields must be owned copies on the native path (a shared buffer would
    // be freed by the binding's scope drop while the aggregate lives on).
    // All three paths must produce identical output.
    assert_same_output("\
fn main() {
    let name = \"ada\"
    let words = [name, \"grace\"]
    print(words[0])
    print(words[1])
    let more = push(words, name)
    print(more[2])
    var updated = [name]
    updated = set(updated, 0, name)
    print(updated[0])
    let box = Label { text: name, size: 3 }
    print(box.text)
    let replaced = Label { text: \"new\", size: 1 }
    print(replaced.text)
    print(len(more))
}

struct Label { text: String, size: Int }
");
}

#[test]
fn string_args_to_user_calls_stay_faithful() {
    // The callee owns and drops its String parameters; the call site hands
    // over unique copies (a shared binding buffer would be freed twice, a
    // literal's static memory freed at all). Inside loops, with literals,
    // and with array-element reads.
    assert_same_output("\
fn main() {
    var i = 0
    var total = 0
    while i < 20 {
        let tag = \"item\"
        total = total + measure(tag)
        i = i + 1
    }
    print(total)
    print(measure(\"literal\"))
    let words = [\"alpha\", \"beta\"]
    print(measure(words[0]))
    let box = Label { text: \"field\", size: 2 }
    print(describe(box))
}

fn measure(word: String) -> Int {
    let n = len(word)
    let marker = word + \"!\"
    return n + len(marker)
}

fn describe(box: Label) -> String {
    let text = box.text + \"?\"
    return text
}

struct Label { text: String, size: Int }
");
}

#[test]
fn struct_field_string_ownership_stays_faithful() {
    // M35b deep ownership: String field slots now drop at scope exit like
    // String bindings. Every path that puts a String into a field must
    // leave the field slot with a uniquely owned buffer, and overwrites
    // must copy-before-drop. All three paths must produce identical output.
    assert_same_output("\
fn main() {
    let name = \"ada\"
    var box = Label { text: name, size: 1 }
    print(box.text)
    box.text = \"grace\"
    print(box.text)
    box.text = box.text
    print(box.text)
    let twin = box
    print(twin.text)
    let rebuilt = Label { text: twin.text + \"!\", size: 2 }
    print(rebuilt.text)
    var i = 0
    var total = 0
    while i < 10 {
        let inner = Label { text: twin.text, size: i }
        total = total + len(inner.text)
        i = i + 1
    }
    print(total)
    print(describe(twin))
}

fn describe(box: Label) -> String {
    return box.text
}

struct Label { text: String, size: Int }
");
}

#[test]
fn struct_return_and_payload_enum_ownership_stay_faithful() {
    // M35b: `return box` moves the Str field buffers out raw (their slots
    // are excluded from the return-path drops), and a payload-enum Str
    // payload slot drops at scope exit. Output parity on both paths.
    assert_same_output("\
fn main() {
    let made = make(\"key\")
    print(made.text)
    let shape = Held(\"dot\")
    let text = shapes_text(shape)
    print(text)
    let sized = Label { text: text, size: 4 }
    print(sized.text)
}

fn make(word: String) -> Label {
    let box = Label { text: word + \"-made\", size: 2 }
    return box
}

fn shapes_text(shape: Shape) -> String {
    return match shape {
        Held(v) => v,
        Empty => \"none\",
    }
}

enum Shape {
    Held(String),
    Empty
}

struct Label { text: String, size: Int }
");
}

#[test]
fn array_table_ownership_stays_faithful() {
    // M35c: array tables drop at scope exit (shared-element model).
    // Pressure loop: rebinding through literals, builtins (push/sort/slice/
    // concat), and shared handles; plus fn returning an array and an
    // Array<Str> param. Output parity on both paths.
    assert_same_output("\
fn main() {
    var words = [\"alpha\", \"beta\", \"gamma\"]
    var i = 0
    var total = 0
    while i < 25 {
        let fresh = [\"x\" + \"y\", words[0]]
        let pushed = push(fresh, words[1])
        let sorted = sort(pushed)
        let sliced = slice(sorted, 1, 3)
        let joined = concat(sliced, words)
        total = total + len(joined[0]) + len(joined[2])
        words = push(words, \"tick\")
        i = i + 1
    }
    print(total)
    let copy = words
    print(copy[0])
    let back = build(words)
    print(back[1])
    let heads = keep_heads(words)
    print(heads[0])
    print(len(words))
}

fn build(items: Array<String>) -> Array<String> {
    return push(items, \"tail\")
}

fn keep_heads(items: Array<String>) -> Array<String> {
    let out = [upper(items[0])]
    return out
}
");
}

#[test]
fn array_table_ownership_error_parity() {
    // M35c: an out-of-bounds read inside drop-pressure still reports the
    // same error code on both paths.
    let (ast, ir) = assert_same_error("\
fn main() {
    let xs = [1, 2, 3]
    let big = push(xs, 4)
    print(big[9])
}
");
    assert_eq!(ast, "E0232");
    assert_eq!(ir, "E0232");
}
#[test]
fn borrowed_params_stay_faithful() {
    // Borrowed String param: no call-site copy, callee never drops —
    // the caller's binding stays live and readable after the call.
    assert_same_output(
        "fn shout(s: &String) -> Int {\n    return len(s) + code_at(s, 0)\n}\nfn main() {\n    var greeting = \"hello\"\n    let a = shout(greeting)\n    let b = shout(greeting)\n    print(a)\n    print(b)\n    print(len(greeting))\n}",
    );
}

#[test]
fn borrowed_array_params_stay_faithful() {
    assert_same_output(
        "fn total(words: &Array<String>) -> Int {\n    var t = 0\n    for i in 0..len(words) {\n        t = t + len(words[i])\n    }\n    return t\n}\nfn main() {\n    let words = [\"alpha\", \"be\", \"gamma\"]\n    print(total(words))\n    print(len(words[0]))\n}",
    );
}

#[test]
fn borrowed_params_flow_through_calls_stay_faithful() {
    assert_same_output(
        "fn inner(s: &String) -> Int { return len(s) }\nfn outer(s: &String) -> Int { return inner(s) + len(s) }\nfn main() {\n    let s = \"chain\"\n    print(outer(s))\n    print(len(s))\n}",
    );
}

#[test]
fn file_io_stays_faithful() {
    // The AST run leaves a file behind; remove it before the IR run so
    // both engines start from the same filesystem state.
    let dir = std::env::temp_dir().join(format!("kyro_faith_io_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("io.txt").to_string_lossy().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    print(file_exists(\"{path}\"))\n    print(write_file(\"{path}\", \"one\"))\n    print(append_file(\"{path}\", \"two\"))\n    print(read_file(\"{path}\"))\n    print(file_exists(\"{path}\"))\n}}"
    );
    let program = source_to_program(&src);

    let ast = ast_interp::run(&program);
    let file = dir.join("io.txt");
    let _ = std::fs::remove_file(&file); // reset for the IR engine
    let module = lower(&program).expect("lowering failed");
    let ir_diagnostics = validate(&module);
    assert!(
        ir_diagnostics.is_empty(),
        "IR validation failed: {ir_diagnostics:?}"
    );
    let ir = ir::run(&module);
    assert!(
        ast.error.is_none() && ir.error.is_none(),
        "unexpected error: {:?} / {:?}",
        ast.error,
        ir.error
    );
    assert_eq!(ast.output, ir.output, "AST and IR outputs diverge");

    assert_same_error(&format!(
        "fn main() {{\n    print(read_file(\"{path}missing\"))\n}}"
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn read_dir_stays_faithful() {
    // Same reset pattern as file_io_stays_faithful: the AST and IR runs
    // share one process (and one filesystem), so the directory contents
    // must be identical for both engines.
    let dir = std::env::temp_dir().join(format!("kyro_faith_dir_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    std::fs::write(dir.join("beta.txt"), "b").unwrap();
    std::fs::write(dir.join("alpha.txt"), "a").unwrap();
    let good = dir.to_string_lossy().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    let names = read_dir(\"{good}\")\n    print(len(names))\n    print(names[0])\n    print(names[1])\n}}"
    );
    let program = source_to_program(&src);

    let ast = ast_interp::run(&program);
    let module = lower(&program).expect("lowering failed");
    let ir_diagnostics = validate(&module);
    assert!(
        ir_diagnostics.is_empty(),
        "IR validation failed: {ir_diagnostics:?}"
    );
    let ir = ir::run(&module);
    assert!(
        ast.error.is_none() && ir.error.is_none(),
        "unexpected error: {:?} / {:?}",
        ast.error,
        ir.error
    );
    assert_eq!(ast.output, ir.output, "AST and IR outputs diverge");
    assert_eq!(ast.output, "2\nalpha.txt\nbeta.txt\n");

    assert_same_error(&format!(
        "fn main() {{\n    print(read_dir(\"{good}missing\"))\n}}"
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn env_and_remove_stay_faithful() {
    // env_get + remove_file parity (M39). Set the variable before both
    // runs so both engines see the same environment.
    std::env::set_var("KYRO_FAITH_VAR", "faithful");
    let dir = std::env::temp_dir().join(format!("kyro_faith_rm_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("rm.txt").to_string_lossy().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    print(env_get(\"KYRO_FAITH_VAR\"))\n    print(remove_file(\"{path}\"))\n    write_file(\"{path}\", \"x\")\n    print(remove_file(\"{path}\"))\n    print(file_exists(\"{path}\"))\n}}"
    );
    let program = source_to_program(&src);

    let ast = ast_interp::run(&program);
    let module = lower(&program).expect("lowering failed");
    let ir_diagnostics = validate(&module);
    assert!(
        ir_diagnostics.is_empty(),
        "IR validation failed: {ir_diagnostics:?}"
    );
    let ir = ir::run(&module);
    assert!(
        ast.error.is_none() && ir.error.is_none(),
        "unexpected error: {:?} / {:?}",
        ast.error,
        ir.error
    );
    assert_eq!(ast.output, ir.output, "AST and IR outputs diverge");
    assert_eq!(ast.output, "faithful\nfalse\ntrue\nfalse\n");
    std::env::remove_var("KYRO_FAITH_VAR");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn time_builtins_stay_faithful() {
    // Time reads differ call-to-call by nature; assert the SHAPE both
    // engines must agree on: guards pass, sleep is silent, elapsed
    // milliseconds are non-negative-ish (b >= a is NOT guaranteed if
    // the clock is coarse, so only assert the printed booleans match).
    let src = "fn main() {\n    let a = now_unix()\n    print(a > 1700000000)\n    sleep_ms(10)\n    let b = now_ms()\n    print(b > 0)\n    print(len(\"t\") + 0)\n}";
    let program = source_to_program(src);

    let ast = ast_interp::run(&program);
    let module = lower(&program).expect("lowering failed");
    let ir_diagnostics = validate(&module);
    assert!(
        ir_diagnostics.is_empty(),
        "IR validation failed: {ir_diagnostics:?}"
    );
    let ir = ir::run(&module);
    assert!(
        ast.error.is_none() && ir.error.is_none(),
        "unexpected error: {:?} / {:?}",
        ast.error,
        ir.error
    );
    assert_eq!(ast.output, ir.output, "AST and IR outputs diverge");
    assert_eq!(ast.output, "true\ntrue\n1\n");
}