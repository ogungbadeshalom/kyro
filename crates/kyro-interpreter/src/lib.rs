//! A deliberately small tree-walking interpreter.
//!
//! Its job is to execute correct programs and to reject invalid ones with
//! diagnostics, so the front end can be validated before native code
//! generation exists. It is not optimized and will be replaced by Kyro IR.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use kyro_ast::{
    BinaryOp, Block, ElseBranch, Expr, ExprKind, FnDecl, Pattern, Program, Stmt, TypeExpr,
    UnaryOp,
};
use kyro_diagnostics::{Diagnostic, Span};

/// Guard against runaway recursion: the interpreter uses the host stack.
/// `shortcut: interpreter-only depth cap; native code generation will use the real stack.`
pub const MAX_CALL_DEPTH: usize = 512;

/// The interpreter recurses on the host stack, so it runs on a thread with a
/// stack large enough for `MAX_CALL_DEPTH` frames regardless of the caller.
const INTERPRETER_STACK_SIZE: usize = 32 * 1024 * 1024;

const BUILTINS: &[&str] = &["print"];

/// Shared builtin arithmetic/string helpers. `Ok(None)` means the callee is
/// not a builtin; `Err` is a runtime diagnostic. The static checker has
/// already validated arity and argument types; the value checks below are
/// defensive post-conditions.
/// Pad `s` to `width` bytes with `fill` on the given side (value
/// semantics: a fresh string). `fill` must be non-empty — the caller
/// (eval_builtin) reports E0402 for empty fill via this helper's contract;
/// width <= len copies s unchanged.
fn pad_str(s: &str, width: i64, fill: &str, right: bool) -> String {
    let len = s.len() as i64;
    if width <= len || fill.is_empty() {
        return s.to_string();
    }
    let total = (width - len) as usize;
    let f = fill.as_bytes();
    let mut pad = Vec::with_capacity(total);
    for i in 0..total {
        pad.push(f[i % f.len()]);
    }
    let pad = String::from_utf8(pad).expect("pad bytes come from a valid UTF-8 fill");
    if right {
        format!("{s}{pad}")
    } else {
        format!("{pad}{s}")
    }
}

pub fn eval_builtin(
    callee: &str,
    values: &[Value],
    span: Span,
) -> Result<Option<Value>, Diagnostic> {
    let value = match (callee, values) {
        ("abs", [Value::Int(v)]) => v.checked_abs().map(Value::Int).ok_or_else(|| {
            Diagnostic::error("E0402", "integer overflow in `abs`", span)
        })?,
        ("abs", [Value::Float(v)]) => Value::Float(v.abs()),
        ("min", [Value::Int(a), Value::Int(b)]) => Value::Int(*a.min(b)),
        ("max", [Value::Int(a), Value::Int(b)]) => Value::Int(*a.max(b)),
        ("sqrt", [Value::Float(v)]) => Value::Float(v.sqrt()),
        ("floor", [Value::Float(v)]) => Value::Float(v.floor()),
        ("ceil", [Value::Float(v)]) => Value::Float(v.ceil()),
        ("pow", [Value::Float(a), Value::Float(b)]) => Value::Float(a.powf(*b)),
        ("round", [Value::Float(v)]) => Value::Float(v.round()),
        ("len", [Value::Str(s)]) => Value::Int(s.chars().count() as i64),
        ("len", [Value::Array(items)]) => Value::Int(items.len() as i64),
        ("contains", [Value::Array(items), value]) => {
            Value::Bool(items.iter().any(|e| *e == *value))
        }
        ("index_of", [Value::Array(items), value]) => Value::Int(
            items
                .iter()
                .position(|e| *e == *value)
                .map(|i| i as i64)
                .unwrap_or(-1),
        ),
        ("reverse", [Value::Array(items)]) => {
            let mut next: Vec<Value> = items.as_ref().clone();
            next.reverse();
            Value::Array(std::rc::Rc::new(next))
        }
        // sum: numeric accumulation; Int saturates via checked_add (E0402
        // on overflow, like `+`), Float sums in f64. Empty array -> 0.
        ("sum", [Value::Array(items)]) => {
            let mut acc_int: Option<i64> = None;
            let mut acc_float: Option<f64> = None;
            for item in items.iter() {
                match item {
                    Value::Int(v) => match acc_int {
                        Some(acc) => {
                            acc_int = Some(acc.checked_add(*v).ok_or_else(|| {
                                Diagnostic::error("E0402", "integer overflow in `sum`", span)
                            })?);
                        }
                        None => acc_int = Some(*v),
                    },
                    Value::Float(v) => *acc_float.insert(*v) = acc_float.unwrap_or(0.0) + v,
                    other => {
                        return Err(Diagnostic::error(
                            "E0404",
                            format!("`sum` expects Int or Float elements, found `{}`", other.type_name()),
                            span,
                        ))
                    }
                }
            }
            if let Some(total) = acc_int {
                Value::Int(total)
            } else if let Some(total) = acc_float {
                Value::Float(total)
            } else {
                Value::Int(0)
            }
        }
        // min/max over numeric elements: fold with PartialOrd on the
        // widened values. Empty array is E0402 (no element to return).
        ("min", [Value::Array(items)]) => min_max_of(items, std::cmp::Ordering::Less, span)?,
        ("max", [Value::Array(items)]) => min_max_of(items, std::cmp::Ordering::Greater, span)?,
        // slice: a NEW array of `length` elements starting at `start`.
        // Out-of-bounds start/length is E0232, like indexing and `set`.
        ("slice", [Value::Array(items), Value::Int(start), Value::Int(length)]) => {
            let begin = *start;
            let count = *length;
            if begin < 0 || count < 0 || begin + count > items.len() as i64 {
                return Err(Diagnostic::error(
                    "E0232",
                    format!(
                        "slice [{begin}, {count}) out of bounds (length {})",
                        items.len()
                    ),
                    span,
                ));
            }
            Value::Array(std::rc::Rc::new(
                items[begin as usize..(begin + count) as usize].to_vec(),
            ))
        }
        // sort: ascending order, a NEW array; the input is untouched.
        // Int/Float/Str elements order naturally; Bool/Char sort through
        // their widening (false<true, code-point order).
        ("sort", [Value::Array(items)]) => {
            if let Some(bad) = items.iter().find(|item| {
                !matches!(
                    item,
                    Value::Int(_) | Value::Float(_) | Value::Str(_) | Value::Bool(_) | Value::Char(_)
                )
            }) {
                return Err(Diagnostic::error(
                    "E0404",
                    format!(
                        "`sort` expects an Array<Int>, Array<Float>, or Array<String>, found an element of type `{}`",
                        bad.type_name()
                    ),
                    span,
                ));
            }
            let mut next: Vec<Value> = items.as_ref().clone();
            next.sort_by(|a, b| match (a, b) {
                (Value::Int(x), Value::Int(y)) => x.cmp(y),
                (Value::Float(x), Value::Float(y)) => {
                    x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal)
                }
                (Value::Str(x), Value::Str(y)) => x.cmp(y),
                _ => std::cmp::Ordering::Equal,
            });
            Value::Array(std::rc::Rc::new(next))
        }
        // first/last: the boundary element; empty arrays are a runtime
        // error (E0402), matching min/max's empty rule.
        ("first", [Value::Array(items)]) => {
            items.first().cloned().ok_or_else(|| {
                Diagnostic::error("E0402", "`first` of an empty array has no result", span)
            })?
        }
        ("last", [Value::Array(items)]) => {
            items.last().cloned().ok_or_else(|| {
                Diagnostic::error("E0402", "`last` of an empty array has no result", span)
            })?
        }
        ("chr", [Value::Int(v)]) => match char::from_u32(*v as u32) {
            Some(c) => Value::Char(c),
            None => {
                return Err(Diagnostic::error(
                    "E0402",
                    format!("`chr` code {v} is not a valid character"),
                    span,
                ))
            }
        },
        ("char_at", [Value::Str(s), Value::Int(index)]) => {
            let bytes = s.as_bytes();
            let i = *index;
            if i < 0 || i as usize >= bytes.len() {
                return Err(Diagnostic::error(
                    "E0232",
                    format!("`char_at` index {i} out of bounds (length {})", bytes.len()),
                    span,
                ));
            }
            Value::Char(bytes[i as usize] as char)
        }
        ("code_at", [Value::Str(s), Value::Int(index)]) => {
            let bytes = s.as_bytes();
            let i = *index;
            if i < 0 || i as usize >= bytes.len() {
                return Err(Diagnostic::error(
                    "E0232",
                    format!("`code_at` index {i} out of bounds (length {})", bytes.len()),
                    span,
                ));
            }
            Value::Int(bytes[i as usize] as i64)
        }
        // Parsing reads the whole string; anything malformed (or with
        // trailing garbage) parses as 0 — no error channel for these.
        ("to_int", [Value::Str(s)]) => Value::Int(s.trim().parse::<i64>().unwrap_or(0)),
        ("to_float", [Value::Str(s)]) => Value::Float(s.trim().parse::<f64>().unwrap_or(0.0)),
        ("upper", [Value::Str(s)]) => Value::Str(s.to_ascii_uppercase()),
        ("lower", [Value::Str(s)]) => Value::Str(s.to_ascii_lowercase()),
        ("trim", [Value::Str(s)]) => Value::Str(s.trim().to_string()),
        ("trim_start", [Value::Str(s)]) => Value::Str(s.trim_start().to_string()),
        ("trim_end", [Value::Str(s)]) => Value::Str(s.trim_end().to_string()),
        ("contains", [Value::Str(s), Value::Str(needle)]) => {
            Value::Bool(s.contains(needle.as_str()))
        }
        ("starts_with", [Value::Str(s), Value::Str(prefix)]) => {
            Value::Bool(s.starts_with(prefix.as_str()))
        }
        ("ends_with", [Value::Str(s), Value::Str(suffix)]) => {
            Value::Bool(s.ends_with(suffix.as_str()))
        }
        // split with an empty separator is an error (E0402): it would
        // produce an infinite list of "" in Rust's split semantics.
        ("split", [Value::Str(s), Value::Str(sep)]) => {
            if sep.is_empty() {
                return Err(Diagnostic::error(
                    "E0402",
                    "`split` separator must not be empty",
                    span,
                ));
            }
            Value::Array(std::rc::Rc::new(
                s.split(sep.as_str()).map(|part| Value::Str(part.to_string())).collect(),
            ))
        }
        ("join", [Value::Array(items), Value::Str(sep)]) => {
            let parts: Vec<String> = items
                .iter()
                .map(|item| match item {
                    Value::Str(s) => s.clone(),
                    other => other.display(),
                })
                .collect();
            Value::Str(parts.join(sep.as_str()))
        }
        // find: first byte offset of `needle` in `s`, -1 when absent. An
        // empty needle matches at 0 (Rust `str::find` semantics).
        ("find", [Value::Str(s), Value::Str(needle)]) => {
            Value::Int(s.find(needle.as_str()).map(|i| i as i64).unwrap_or(-1))
        }
        // replace: every non-overlapping occurrence, scanning left to
        // right. An empty `from` never matches (the input is copied).
        ("replace", [Value::Str(s), Value::Str(from), Value::Str(to)]) => {
            if from.is_empty() {
                Value::Str(s.clone())
            } else {
                Value::Str(s.replace(from.as_str(), to.as_str()))
            }
        }
        // substring: s[start, start+count), bytes (single-byte Char model).
        // Negative start/count or start+count past the end is E0232,
        // matching the array `slice` bounds contract.
        ("substring", [Value::Str(s), Value::Int(start), Value::Int(count)]) => {
            let slen = s.len() as i64;
            if *start < 0 || *count < 0 || *start + *count > slen {
                return Err(Diagnostic::error(
                    "E0232",
                    format!("substring [{start}, {count}) out of bounds (length {slen})"),
                    span,
                ));
            }
            Value::Str(s[*start as usize..(*start + *count) as usize].to_string())
        }
        // repeat/pad: ASCII byte-wise (single-byte Char model). Padding is
        // left- or right-justified to `width` with `fill` (must be
        // non-empty, E0402); width <= len returns a fresh copy.
        ("repeat", [Value::Str(s), Value::Int(n)]) => {
            if *n < 0 {
                return Err(Diagnostic::error(
                    "E0402",
                    format!("`repeat` count must not be negative, found {n}"),
                    span,
                ));
            }
            Value::Str(s.repeat(*n as usize))
        }
        ("pad_left", [Value::Str(s), Value::Int(width), Value::Str(fill)]) => {
            if fill.is_empty() {
                return Err(Diagnostic::error(
                    "E0402",
                    "`pad_left` fill must not be empty",
                    span,
                ));
            }
            Value::Str(pad_str(s, *width, fill, false))
        }
        ("pad_right", [Value::Str(s), Value::Int(width), Value::Str(fill)]) => {
            if fill.is_empty() {
                return Err(Diagnostic::error(
                    "E0402",
                    "`pad_right` fill must not be empty",
                    span,
                ));
            }
            Value::Str(pad_str(s, *width, fill, true))
        }
        ("push", [Value::Array(items), value]) => {
            let mut next: Vec<Value> = items.as_ref().clone();
            next.push(value.clone());
            Value::Array(std::rc::Rc::new(next))
        }
        ("set", [Value::Array(items), Value::Int(index), value]) => {
            let i = *index;
            if i < 0 || i as usize >= items.len() {
                return Err(Diagnostic::error(
                    "E0232",
                    format!("array index {i} out of bounds (length {})", items.len()),
                    span,
                ));
            }
            let mut next: Vec<Value> = items.as_ref().clone();
            next[i as usize] = value.clone();
            Value::Array(std::rc::Rc::new(next))
        }
        // insert: value goes AT `index`, shifting the rest right; index
        // 0..=len is legal (len appends). remove: the element at `index`
        // is dropped, everything after shifts left.
        ("insert", [Value::Array(items), Value::Int(index), value]) => {
            let i = *index;
            if i < 0 || i as usize > items.len() {
                return Err(Diagnostic::error(
                    "E0232",
                    format!("insert index {i} out of bounds (length {})", items.len()),
                    span,
                ));
            }
            let mut next: Vec<Value> = items.as_ref().clone();
            next.insert(i as usize, value.clone());
            Value::Array(std::rc::Rc::new(next))
        }
        ("remove", [Value::Array(items), Value::Int(index)]) => {
            let i = *index;
            if i < 0 || i as usize >= items.len() {
                return Err(Diagnostic::error(
                    "E0232",
                    format!("remove index {i} out of bounds (length {})", items.len()),
                    span,
                ));
            }
            let mut next: Vec<Value> = items.as_ref().clone();
            next.remove(i as usize);
            Value::Array(std::rc::Rc::new(next))
        }
        ("concat", [Value::Array(a), Value::Array(b)]) => {
            let mut next: Vec<Value> = a.as_ref().clone();
            next.extend(b.iter().cloned());
            Value::Array(std::rc::Rc::new(next))
        }
        // File I/O (M37): whole-file operations, E0802 on failure.
        ("read_file", [Value::Str(path)]) => {
            let path = path.clone();
            match std::fs::read_to_string(&path) {
                Ok(contents) => Value::Str(contents),
                Err(err) => {
                    return Err(Diagnostic::error(
                        "E0802",
                        format!("cannot read file `{path}`: {err}"),
                        span,
                    ))
                }
            }
        }
        ("write_file", [Value::Str(path), Value::Str(contents)]) => {
            let path = path.clone();
            let contents = contents.clone();
            Value::Bool(std::fs::write(&path, contents.as_bytes()).is_ok())
        }
        ("append_file", [Value::Str(path), Value::Str(contents)]) => {
            use std::io::Write;
            let path = path.clone();
            let contents = contents.clone();
            let ok = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut file| file.write_all(contents.as_bytes()))
                .is_ok();
            Value::Bool(ok)
        }
        ("file_exists", [Value::Str(path)]) => {
            let path = path.clone();
            Value::Bool(std::fs::exists(&path).unwrap_or(false))
        }
        // Directory listing (M38): `read_dir(path) -> Array<Str>` of entry
        // names (not full paths), sorted for determinism. Directory
        // missing/unreadable is E0802 like read_file.
        ("read_dir", [Value::Str(path)]) => {
            let path = path.clone();
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    let mut names: Vec<String> = entries
                        .filter_map(|entry| entry.ok())
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect();
                    names.sort();
                    Value::Array(std::rc::Rc::new(
                        names.into_iter().map(Value::Str).collect(),
                    ))
                }
                Err(err) => {
                    return Err(Diagnostic::error(
                        "E0802",
                        format!("cannot read directory `{path}`: {err}"),
                        span,
                    ))
                }
            }
        }
        ("env_get", [Value::Str(name)]) => {
            // Unset variables read as "" — programs branch on emptiness
            // instead of handling an error.
            Value::Str(std::env::var(name).unwrap_or_default())
        }
        ("remove_file", [Value::Str(path)]) => {
            let path = path.clone();
            Value::Bool(std::fs::remove_file(&path).is_ok())
        }
        // Time (M40): wall-clock reads and a bounded sleep. Negative or
        // absurd sleeps are clamped to nothing — sleeping is not a
        // failure mode worth an error.
        ("now_unix", []) => Value::Int(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
        ),
        ("now_ms", []) => Value::Int(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
        ),
        ("sleep_ms", [Value::Int(ms)]) => {
            if *ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(*ms as u64));
            }
            Value::Unit
        }
        _ => return Ok(None),
    };
    Ok(Some(value))
}

/// Fold an array to its min (`want == Less`) or max (`want == Greater`).
/// Numeric elements only; empty arrays are E0402 (nothing to return).
fn min_max_of(items: &[Value], want: std::cmp::Ordering, span: Span) -> Result<Value, Diagnostic> {
    let mut best: Option<Value> = None;
    for item in items {
        match item {
            Value::Int(_) | Value::Float(_) => {}
            other => {
                return Err(Diagnostic::error(
                    "E0404",
                    format!(
                        "`min`/`max` expects Int or Float elements, found `{}`",
                        other.type_name()
                    ),
                    span,
                ))
            }
        }
        best = Some(match best {
            None => item.clone(),
            Some(current) => {
                let take = match (&current, item) {
                    (Value::Int(a), Value::Int(b)) => b.cmp(a) == want,
                    (Value::Float(a), Value::Float(b)) => {
                        b.partial_cmp(a) == Some(want)
                    }
                    // Mixed Int/Float cannot occur: arrays are homogeneous.
                    _ => false,
                };
                if take {
                    item.clone()
                } else {
                    current
                }
            }
        });
    }
    match best {
        Some(value) => Ok(value),
        None => Err(Diagnostic::error(
            "E0402",
            "`min`/`max` of an empty array has no result",
            span,
        )),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Unit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Char(char),
    /// A struct value: field name -> value, in declaration order.
    Struct(Vec<(String, Value)>),
    /// An enum value: (type index, variant index, active payload values).
    /// The variant index follows declaration order; payloads hold only the
    /// active variant's values.
    Enum(usize, usize, Vec<Value>),
    /// A dynamic array. Value semantics via copy-on-write: `push`/`set`
    /// build a new Vec, sharing is invisible to Kyro code.
    Array(std::rc::Rc<Vec<Value>>),
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Unit => "Unit",
            Value::Int(_) => "Int",
            Value::Float(_) => "Float",
            Value::Bool(_) => "Bool",
            Value::Str(_) => "String",
            Value::Char(_) => "Char",
            Value::Struct(_) => "struct",
            Value::Enum(..) => "enum",
            Value::Array(_) => "array",
        }
    }

    pub fn display(&self) -> String {
        match self {
            Value::Unit => "()".to_string(),
            Value::Int(v) => v.to_string(),
            Value::Float(v) => format!("{v}"),
            Value::Bool(v) => v.to_string(),
            Value::Str(v) => v.clone(),
            Value::Char(v) => v.to_string(),
            Value::Struct(_) => "()".to_string(),
            Value::Enum(..) => "()".to_string(),
            Value::Array(_) => "()".to_string(),
        }
    }
}

/// The `ValueType::Array` element code of an interpreter array value.
fn array_code_of_items(items: &[Value]) -> usize {
    items
        .first()
        .map(ValueType::of)
        .and_then(|ty| ARRAY_ELEMS.iter().position(|elem| *elem == ty))
        .unwrap_or(0) // empty arrays: code is unobservable
}

pub struct RunOutput {
    pub output: String,
    pub error: Option<Diagnostic>,
}

/// Type of a Kyro value, used by IR lowering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueType {
    Unit,
    Int,
    Float,
    Bool,
    Str,
    Char,
    /// A dynamic array handle (`Array<T>`). The payload is the element
    /// code: 0=Int, 1=Float, 2=Bool, 3=Str, 4=Char (the same order as the
    /// checker's table). The element type drives validator checks and the
    /// interpreter's read type; native code treats arrays as opaque.
    Array(usize),
}

/// IR-side element table for `ValueType::Array(code)`; mirrors the
/// checker's `ARRAY_ELEMS`.
pub const ARRAY_ELEMS: &[ValueType] = &[
    ValueType::Int,
    ValueType::Float,
    ValueType::Bool,
    ValueType::Str,
    ValueType::Char,
];

impl ValueType {
    pub fn of(value: &Value) -> ValueType {
        match value {
            Value::Unit => ValueType::Unit,
            Value::Int(_) => ValueType::Int,
            Value::Float(_) => ValueType::Float,
            Value::Bool(_) => ValueType::Bool,
            Value::Str(_) => ValueType::Str,
            Value::Char(_) => ValueType::Char,
            Value::Struct(_) => ValueType::Unit, // structs are flattened in IR
            Value::Enum(..) => ValueType::Unit, // enums are flattened in IR
            Value::Array(items) => ValueType::Array(array_code_of_items(items)),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ValueType::Unit => "Unit",
            ValueType::Int => "Int",
            ValueType::Float => "Float",
            ValueType::Bool => "Bool",
            ValueType::Str => "String",
            ValueType::Char => "Char",
            ValueType::Array(_) => "Array",
        }
    }

    pub fn from_name(name: &str) -> Option<ValueType> {
        Some(match name {
            "Int" => ValueType::Int,
            "Float" => ValueType::Float,
            "Bool" => ValueType::Bool,
            "String" => ValueType::Str,
            "Char" => ValueType::Char,
            "Unit" => ValueType::Unit,
            // `Array<Int>` — the parser folds the element type into the
            // annotation; `Array` bare (unknown element) never type-checks.
            n if n.starts_with("Array<") => {
                let element = n[6..n.len() - 1].trim();
                let code = match element {
                    "Int" => 0,
                    "Float" => 1,
                    "Bool" => 2,
                    "String" => 3,
                    "Char" => 4,
                    _ => return None,
                };
                ValueType::Array(code)
            }
            _ => return None,
        })
    }
}

/// Execute a program. Program output is captured rather than printed.
pub fn run(program: &Program) -> RunOutput {
    std::thread::scope(|scope| {
        let builder = std::thread::Builder::new()
            .name("kyro-interpreter".to_string())
            .stack_size(INTERPRETER_STACK_SIZE);
        match builder.spawn_scoped(scope, || run_on_current_thread(program)) {
            Ok(handle) => handle.join().unwrap_or_else(|_| RunOutput {
                output: String::new(),
                error: Some(Diagnostic::global(
                    "E0600",
                    "the interpreter stopped unexpectedly",
                )),
            }),
            Err(error) => RunOutput {
                output: String::new(),
                error: Some(Diagnostic::global(
                    "E0600",
                    format!("cannot start interpreter thread: {error}"),
                )),
            },
        }
    })
}

fn run_on_current_thread(program: &Program) -> RunOutput {
    let mut interpreter = Interpreter {
        functions: HashMap::new(),
        scopes: Vec::new(),
        struct_names: std::collections::HashSet::new(),
        struct_shapes: HashMap::new(),
        enums: Vec::new(),
        variant_index: HashMap::new(),
        output: String::new(),
        depth: 0,
    };
    match interpreter.execute(program) {
        Ok(()) => RunOutput {
            output: interpreter.output,
            error: None,
        },
        Err(error) => RunOutput {
            output: interpreter.output,
            error: Some(error),
        },
    }
}

struct Binding {
    value: Value,
    mutable: bool,
}

enum Flow {
    Normal,
    Break,
    Continue,
    Return(Value),
}

struct Interpreter<'a> {
    functions: HashMap<String, &'a FnDecl>,
    scopes: Vec<HashMap<String, Binding>>,
    /// Declared struct names; annotations may reference them.
    struct_names: std::collections::HashSet<String>,
    /// Struct name -> field names in declaration order. Used to resolve a
    /// method call's receiver type (see the shortcut note in `expression`).
    struct_shapes: HashMap<String, Vec<String>>,
    /// Declared enums in source order: name -> (variant name, payload count)
    /// in declaration order. `Value::Enum`'s type index indexes this list.
    enums: Vec<(String, Vec<(String, usize)>)>,
    /// Variant name -> (enum index, variant index), globally unique.
    variant_index: HashMap<String, (usize, usize)>,
    output: String,
    depth: usize,
}

impl<'a> Interpreter<'a> {
    fn execute(&mut self, program: &'a Program) -> Result<(), Diagnostic> {
        for struct_decl in &program.structs {
            self.struct_names.insert(struct_decl.name.clone());
            self.struct_shapes.insert(
                struct_decl.name.clone(),
                struct_decl
                    .fields
                    .iter()
                    .map(|field| field.name.clone())
                    .collect(),
            );
        }
        for enum_decl in &program.enums {
            let mut variants = Vec::new();
            for (variant_index, variant) in enum_decl.variants.iter().enumerate() {
                variants.push((variant.name.clone(), variant.payload_types.len()));
                self.variant_index.insert(
                    variant.name.clone(),
                    (self.enums.len(), variant_index),
                );
            }
            self.enums.push((enum_decl.name.clone(), variants));
        }
        for function in &program.functions {
            if self
                .functions
                .insert(function.name.clone(), function)
                .is_some()
            {
                return Err(Diagnostic::error(
                    "E0302",
                    format!("function `{}` is defined more than once", function.name),
                    function.name_span,
                )
                .with_help("rename one of the definitions"));
            }
        }
        // Methods (M11): `Type.method` runs as the free function `Type__method`
        // whose first parameter is the receiver.
        for impl_block in &program.impls {
            for method in &impl_block.methods {
                let desugared = format!("{}__{}", impl_block.type_name, method.name);
                if self
                    .functions
                    .insert(desugared.clone(), method)
                    .is_some()
                {
                    return Err(Diagnostic::error(
                        "E0244",
                        format!("`{desugared}` is defined more than once"),
                        method.name_span,
                    )
                    .with_help("rename one of the definitions"));
                }
            }
        }

        let main = self.functions.get("main").copied().ok_or_else(|| {
            Diagnostic::global("E0500", "no `main` function")
                .with_help("add `fn main() { ... }` as the program entry point")
        })?;

        if !main.params.is_empty() {
            return Err(Diagnostic::error(
                "E0500",
                format!("`main` must take no parameters, found {}", main.params.len()),
                main.name_span,
            ));
        }
        if let Some(ty) = &main.return_type {
            if ty.name != "Unit" {
                return Err(Diagnostic::error(
                    "E0500",
                    format!("`main` must not return `{}`", ty.name),
                    ty.span,
                )
                .with_help("`main` has no return value"));
            }
        }

        self.call(main, Vec::new())?;
        Ok(())
    }

    fn call(&mut self, function: &'a FnDecl, args: Vec<Value>) -> Result<Value, Diagnostic> {
        if args.len() != function.params.len() {
            return Err(Diagnostic::error(
                "E0300",
                format!(
                    "`{}` expects {} argument(s), found {}",
                    function.name,
                    function.params.len(),
                    args.len()
                ),
                function.name_span,
            ));
        }
        if self.depth >= MAX_CALL_DEPTH {
            return Err(Diagnostic::error(
                "E0600",
                format!(
                    "maximum call depth of {} exceeded while calling `{}`",
                    MAX_CALL_DEPTH, function.name
                ),
                function.name_span,
            )
            .with_help("check for infinite recursion"));
        }

        self.depth += 1;
        self.scopes.push(HashMap::new());

        for (param, arg) in function.params.iter().zip(args) {
            // M36a: a borrowed annotation (`&T`) checks the inner type —
            // the borrow is a passing convention, invisible at runtime.
            let inner = param.ty.name.trim_start_matches('&');
            let annotation = if inner.len() == param.ty.name.len() {
                &param.ty
            } else {
                &TypeExpr { name: inner.to_string(), span: param.ty.span }
            };
            self.check_type(&arg, annotation, param.name_span)?;
            let scope = self.scopes.last_mut().expect("parameter scope");
            if scope
                .insert(
                    param.name.clone(),
                    Binding {
                        value: arg,
                        mutable: false,
                    },
                )
                .is_some()
            {
                return Err(Diagnostic::error(
                    "E0303",
                    format!("parameter `{}` is declared more than once", param.name),
                    param.name_span,
                ));
            }
        }

        let flow = self.block(&function.body)?;

        self.scopes.pop();
        self.depth -= 1;

        let value = match flow {
            Flow::Return(value) => value,
            // `break`/`continue` cannot escape a function: the checker
            // rejects them outside loops, and a loop consumes them.
            Flow::Normal | Flow::Break | Flow::Continue => Value::Unit,
        };

        match &function.return_type {
            None => {
                if !matches!(value, Value::Unit) {
                    return Err(Diagnostic::error(
                        "E0405",
                        format!(
                            "function `{}` returns `{}` but declares no return type",
                            function.name,
                            value.type_name()
                        ),
                        function.name_span,
                    )
                    .with_help("add a return type or drop the `return` value"));
                }
            }
            Some(ty) => {
                self.check_type(&value, ty, function.name_span).map_err(|diag| {
                    Diagnostic::error(
                        "E0405",
                        format!(
                            "function `{}` must return `{}`, found `{}`",
                            function.name,
                            ty.name,
                            value.type_name()
                        ),
                        diag.span.unwrap_or(function.name_span),
                    )
                })?;
            }
        }

        Ok(value)
    }

    fn block(&mut self, block: &Block) -> Result<Flow, Diagnostic> {
        self.scopes.push(HashMap::new());
        let mut flow = Flow::Normal;
        for statement in &block.statements {
            match self.statement(statement)? {
                Flow::Normal => {}
                non_normal => {
                    flow = non_normal;
                    break;
                }
            }
        }
        self.scopes.pop();
        Ok(flow)
    }

    fn statement(&mut self, statement: &Stmt) -> Result<Flow, Diagnostic> {
        match statement {
            Stmt::StructLiteral {
                struct_name: _,
                struct_span: _,
                fields,
                span: _,
            } => {
                // A bare struct literal as a statement: evaluate for effects.
                for (_, _, value) in fields {
                    self.expression(value)?;
                }
                Ok(Flow::Normal)
            }
            Stmt::Let {
                mutable,
                name,
                ty,
                value,
                ..
            } => {
                let value = self.expression(value)?;
                if let Some(ty) = ty {
                    self.check_type(&value, ty, value_span(statement))?;
                }
                self.scopes
                    .last_mut()
                    .expect("declaration scope")
                    .insert(
                        name.clone(),
                        Binding {
                            value,
                            mutable: *mutable,
                        },
                    );
                Ok(Flow::Normal)
            }
            Stmt::Assign {
                name,
                name_span,
                value,
                ..
            } => {
                let new_value = self.expression(value)?;
                let binding = self.lookup_mut(name).ok_or_else(|| {
                    Diagnostic::error("E0001", format!("undefined variable `{name}`"), *name_span)
                        .with_help(format!("declare `{name}` with `let` before assigning to it"))
                })?;
                if !binding.mutable {
                    return Err(Diagnostic::error(
                        "E0403",
                        format!("cannot assign to immutable binding `{name}`"),
                        *name_span,
                    )
                    .with_help(format!("declare it with `var {name}` if it must change")));
                }
                if binding.value.type_name() != new_value.type_name() {
                    return Err(Diagnostic::error(
                        "E0400",
                        format!(
                            "cannot assign `{}` to `{name}`, which holds `{}`",
                            new_value.type_name(),
                            binding.value.type_name()
                        ),
                        *name_span,
                    ));
                }
                binding.value = new_value;
                Ok(Flow::Normal)
            }
            Stmt::Expr(expr) => {
                self.expression(expr)?;
                Ok(Flow::Normal)
            }
            Stmt::Return { value, .. } => {
                let value = match value {
                    Some(expr) => self.expression(expr)?,
                    None => Value::Unit,
                };
                Ok(Flow::Return(value))
            }
            Stmt::If {
                condition,
                then_block,
                else_branch,
                ..
            } => {
                let condition_value = self.expression(condition)?;
                if self.as_bool(&condition_value, condition.span(), "`if`")? {
                    self.block(then_block)
                } else {
                    match else_branch {
                        Some(ElseBranch::Block(block)) => self.block(block),
                        Some(ElseBranch::If(nested)) => self.statement(nested),
                        None => Ok(Flow::Normal),
                    }
                }
            }
            Stmt::Break { .. } => Ok(Flow::Break),
            Stmt::Continue { .. } => Ok(Flow::Continue),
            Stmt::While {
                condition, body, ..
            } => {
                loop {
                    let condition_value = self.expression(condition)?;
                    if !self.as_bool(&condition_value, condition.span(), "`while`")? {
                        break;
                    }
                    match self.block(body)? {
                        Flow::Normal | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                    }
                }
                Ok(Flow::Normal)
            }
            Stmt::Loop { body, .. } => {
                loop {
                    match self.block(body)? {
                        Flow::Normal | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                    }
                }
                Ok(Flow::Normal)
            }
            // Match is an expression (M10); the parser never emits this form.
            Stmt::Match { .. } => Ok(Flow::Normal),
            Stmt::For {
                name,
                start,
                end,
                body,
                ..
            } => {
                let start_value = self.expression(start)?;
                let end_value = self.expression(end)?;
                let (start_int, end_int) = match (start_value, end_value) {
                    (Value::Int(s), Value::Int(e)) => (s, e),
                    _ => {
                        return Err(Diagnostic::error(
                            "E0400",
                            "`for` range bounds must be `Int`",
                            start.span().merge(end.span()),
                        ))
                    }
                };
                // Counter steps by 1 each iteration, including on `continue`,
                // so the loop always terminates.
                let mut i = start_int;
                while i < end_int {
                    self.scopes.push(HashMap::new());
                    if let Some(scope) = self.scopes.last_mut() {
                        scope.insert(
                            name.to_string(),
                            Binding {
                                value: Value::Int(i),
                                mutable: false,
                            },
                        );
                    }
                    let flow = self.block(body)?;
                    self.scopes.pop();
                    match flow {
                        Flow::Normal | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                    }
                    i = match i.checked_add(1) {
                        Some(next) => next,
                        None => break,
                    };
                }
                Ok(Flow::Normal)
            }
        }
    }

    fn expression(&mut self, expr: &Expr) -> Result<Value, Diagnostic> {
        match expr.kind.as_ref() {
            ExprKind::Int { value, .. } => Ok(Value::Int(*value)),
            ExprKind::Float { value, .. } => Ok(Value::Float(*value)),
            ExprKind::Bool { value, .. } => Ok(Value::Bool(*value)),
            ExprKind::Str { value, .. } => Ok(Value::Str(value.clone())),
            ExprKind::Char { value, .. } => Ok(Value::Char(*value)),
            ExprKind::Ident { name, span } => {
                // A bare zero-payload variant constructs an enum value.
                if let Some(&(enum_type, variant_index)) = self.variant_index.get(name) {
                    if self.enums[enum_type].1[variant_index].1 == 0 {
                        return Ok(Value::Enum(enum_type, variant_index, Vec::new()));
                    }
                }
                self.lookup(name)
                    .map(|binding| binding.value.clone())
                    .ok_or_else(|| {
                        Diagnostic::error("E0001", format!("undefined variable `{name}`"), *span)
                            .with_help(format!("declare `{name}` with `let` before using it"))
                    })
            }
            ExprKind::Unary { op, operand, span } => {
                let value = self.expression(operand)?;
                self.unary(*op, value, *span)
            }
            ExprKind::Binary {
                op, lhs, rhs, span, ..
            } => self.binary(*op, lhs, rhs, *span),
            ExprKind::Call {
                callee,
                callee_span,
                args,
                ..
            } => self.call_expr(callee, *callee_span, args),
            ExprKind::MethodCall {
                receiver,
                method,
                method_span,
                args,
                ..
            } => {
                // Methods (M11): `recv.method(args)` runs `Type__method` with
                // the receiver as the first argument (field-wise copy — the
                // receiver keeps its owner).
                let receiver_value = self.expression(receiver)?;
                let type_name = match &receiver_value {
                    // Enums carry their type index; structs are matched by
                    // field-name shape.
                    // shortcut: two structs with identical field-name lists
                    // resolve a method call by shape, not nominally; the
                    // checker is nominal so this only matters when two
                    // same-shape structs define the same method name.
                    Value::Struct(fields) => {
                        let field_names: Vec<String> =
                            fields.iter().map(|(name, _)| name.clone()).collect();
                        self.struct_shapes
                            .iter()
                            .find(|(_, shape)| *shape == &field_names)
                            .map(|(name, _)| name.clone())
                            .ok_or_else(|| {
                                Diagnostic::error(
                                    "E0241",
                                    "struct value has no matching type".to_string(),
                                    *method_span,
                                )
                            })?
                    }
                    Value::Enum(enum_type, ..) => self.enums[*enum_type].0.clone(),
                    other => {
                        return Err(Diagnostic::error(
                            "E0241",
                            format!(
                                "`{}` has no methods; only structs and enums do",
                                other.type_name()
                            ),
                            *method_span,
                        ));
                    }
                };
                // The interpreter carries real compound values, so the
                // receiver passes as one value (the IR flattens it instead).
                let mut values = vec![receiver_value];
                for arg in args {
                    values.push(self.expression(arg)?);
                }
                let desugared = format!("{}__{}", type_name, method);
                self.call_named(&desugared, values, *method_span)
            }
            ExprKind::Field {
                target,
                field,
                field_span,
                ..
            } => {
                let value = self.expression(target)?;
                match value {
                    Value::Struct(fields) => fields
                        .iter()
                        .find(|(name, _)| name == field)
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| {
                            Diagnostic::error(
                                "E0213",
                                format!("no field `{field}` on this struct"),
                                *field_span,
                            )
                        }),
                    other => Err(Diagnostic::error(
                        "E0214",
                        format!(
                            "`{}` has no fields; only struct values do",
                            other.type_name()
                        ),
                        *field_span,
                    )),
                }
            }
            ExprKind::StructLiteral {
                struct_name,
                struct_span,
                fields,
                ..
            } => {
                // The checker validated names and types; evaluate in order.
                let mut values = Vec::new();
                for (field, field_span, value) in fields {
                    let value = self.expression(value).map_err(|_| {
                        Diagnostic::error(
                            "E0213",
                            format!("cannot evaluate field `{field}`"),
                            *field_span,
                        )
                    })?;
                    values.push((field.clone(), value));
                }
                let _ = struct_name;
                let _ = struct_span;
                Ok(Value::Struct(values))
            }
            ExprKind::FieldAssign {
                target_name,
                target_name_span,
                field,
                field_span,
                value,
                ..
            } => {
                let value = self.expression(value)?;
                let binding = self.lookup_mut(target_name).ok_or_else(|| {
                    Diagnostic::error(
                        "E0001",
                        format!("undefined variable `{target_name}`"),
                        *target_name_span,
                    )
                })?;
                if !binding.mutable {
                    return Err(Diagnostic::error(
                        "E0403",
                        format!("cannot assign to field of immutable variable `{target_name}`"),
                        *target_name_span,
                    ));
                }
                match &mut binding.value {
                    Value::Struct(fields) => {
                        match fields.iter_mut().find(|(name, _)| name == field) {
                            Some(slot) => {
                                slot.1 = value;
                                Ok(Value::Unit)
                            }
                            None => Err(Diagnostic::error(
                                "E0213",
                                format!("no field `{field}` on this struct"),
                                *field_span,
                            )),
                        }
                    }
                    _ => Err(Diagnostic::error(
                        "E0214",
                        format!("`{target_name}` has no fields; only struct values do"),
                        *field_span,
                    )),
                }
            }
            ExprKind::Group { inner, .. } => self.expression(inner),
            ExprKind::Array { elements, .. } => {
                let mut values = Vec::with_capacity(elements.len());
                for element in elements {
                    values.push(self.expression(element)?);
                }
                Ok(Value::Array(std::rc::Rc::new(values)))
            }
            ExprKind::Index { target, index, span } => {
                let array = self.expression(target)?;
                let index = self.expression(index)?;
                match (array, index) {
                    (Value::Array(items), Value::Int(i)) => {
                        if i < 0 || i as usize >= items.len() {
                            return Err(Diagnostic::error(
                                "E0232",
                                format!("array index {i} out of bounds (length {})", items.len()),
                                *span,
                            ));
                        }
                        Ok(items[i as usize].clone())
                    }
                    (other, _) => Err(Diagnostic::error(
                        "E0233",
                        format!("`{}` is not indexable; only arrays are", other.type_name()),
                        *span,
                    )),
                }
            }
            ExprKind::Match { target, arms, .. } => {
                let value = self.expression(target)?;
                let (enum_type, variant_index, payloads) = match value {
                    Value::Enum(enum_type, variant_index, payloads) => {
                        (enum_type, variant_index, payloads)
                    }
                    other => {
                        return Err(Diagnostic::error(
                            "E0225",
                            format!(
                                "`match` target must be an enum value, found `{}`",
                                other.type_name()
                            ),
                            target.span(),
                        ))
                    }
                };
                for arm in arms {
                    let matched = match &arm.pattern {
                        Pattern::Wildcard { .. } => true,
                        Pattern::Variant { name, .. } => {
                            self.variant_index
                                .get(name)
                                .map(|(ty, variant)| {
                                    *ty == enum_type && *variant == variant_index
                                })
                                .unwrap_or(false)
                        }
                    };
                    if !matched {
                        continue;
                    }
                    // Bind the active variant's payloads for the arm body
                    // and guard.
                    self.scopes.push(HashMap::new());
                    if let Pattern::Variant { bindings, .. } = &arm.pattern {
                        for ((binding_name, _), payload) in
                            bindings.iter().zip(&payloads)
                        {
                            if binding_name == "_" {
                                continue;
                            }
                            if let Some(scope) = self.scopes.last_mut() {
                                scope.insert(
                                    binding_name.clone(),
                                    Binding {
                                        value: payload.clone(),
                                        mutable: false,
                                    },
                                );
                            }
                        }
                    }
                    // A false guard falls through to the later arms.
                    let guard_holds = match &arm.guard {
                        None => Ok(true),
                        Some(guard) => match self.expression(guard)? {
                            Value::Bool(holds) => Ok(holds),
                            other => Err(Diagnostic::error(
                                "E0400",
                                format!(
                                    "`match` guard must be `Bool`, found `{}`",
                                    other.type_name()
                                ),
                                guard.span(),
                            )),
                        },
                    };
                    match guard_holds {
                        Ok(true) => {
                            let result = self.expression(&arm.body);
                            self.scopes.pop();
                            return result;
                        }
                        Ok(false) => {
                            self.scopes.pop();
                            continue;
                        }
                        Err(diagnostic) => {
                            self.scopes.pop();
                            return Err(diagnostic);
                        }
                    }
                }
                // Exhaustiveness is enforced statically; defensive only.
                Err(Diagnostic::error(
                    "E0224",
                    "match is not exhaustive",
                    target.span(),
                ))
            }
            ExprKind::Constructor {
                enum_name: _,
                variant_name,
                variant_span,
                args,
                ..
            } => self.construct_variant(variant_name, *variant_span, args),
        }
    }

    fn unary(&self, op: UnaryOp, value: Value, span: Span) -> Result<Value, Diagnostic> {
        apply_unary(op, value, span)
    }

    fn binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let left = self.expression(lhs)?;

        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            let left_bool = self.as_bool(&left, lhs.span(), op.symbol())?;
            let short_circuits = match op {
                BinaryOp::And => !left_bool,
                BinaryOp::Or => left_bool,
                _ => unreachable!(),
            };
            if short_circuits {
                return Ok(Value::Bool(left_bool));
            }
            let right = self.expression(rhs)?;
            let right_bool = self.as_bool(&right, rhs.span(), op.symbol())?;
            return Ok(Value::Bool(right_bool));
        }

        let right = self.expression(rhs)?;
        apply_binary(op, left, right, span)
    }

    fn call_expr(
        &mut self,
        callee: &str,
        callee_span: Span,
        args: &[Expr],
    ) -> Result<Value, Diagnostic> {
        // Variant constructors are called like functions: `Circle(2.0)`.
        if let Some(&(enum_type, variant_index)) = self.variant_index.get(callee) {
            let payload_count = self.enums[enum_type].1[variant_index].1;
            if args.len() != payload_count {
                return Err(Diagnostic::error(
                    "E0222",
                    format!(
                        "variant `{callee}` expects {payload_count} payload(s), found {}",
                        args.len()
                    ),
                    callee_span,
                ));
            }
            let values = args
                .iter()
                .map(|arg| self.expression(arg))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Value::Enum(enum_type, variant_index, values));
        }

        let values = args
            .iter()
            .map(|arg| self.expression(arg))
            .collect::<Result<Vec<_>, _>>()?;

        if BUILTINS.contains(&callee) {
            if values.len() != 1 {
                return Err(Diagnostic::error(
                    "E0300",
                    format!("`print` expects 1 argument, found {}", values.len()),
                    callee_span,
                ));
            }
            self.output.push_str(&values[0].display());
            self.output.push('\n');
            return Ok(Value::Unit);
        }

        if let Some(value) = eval_builtin(callee, &values, callee_span)? {
            return Ok(value);
        }

        self.call_named(callee, values, callee_span)
    }

    /// Shared tail of call dispatch: resolve the function and invoke it.
    /// The checker guarantees the callee exists; E0301 here is defensive.
    fn call_named(
        &mut self,
        callee: &str,
        values: Vec<Value>,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if let Some(value) = eval_builtin(callee, &values, span)? {
            return Ok(value);
        }
        let function = self.functions.get(callee).copied().ok_or_else(|| {
            Diagnostic::error("E0301", format!("`{callee}` is not a function"), span)
                .with_help("define it with `fn` before calling it")
        })?;
        self.call(function, values)
    }

    fn as_bool(&self, value: &Value, span: Span, context: &str) -> Result<bool, Diagnostic> {
        match value {
            Value::Bool(value) => Ok(*value),
            other => Err(Diagnostic::error(
                "E0400",
                format!(
                    "{context} requires `Bool`, found `{}`",
                    other.type_name()
                ),
                span,
            )),
        }
    }

    fn check_type(
        &self,
        value: &Value,
        ty: &TypeExpr,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let enum_names: std::collections::HashSet<&String> =
            self.enums.iter().map(|(name, _)| name).collect();
        if !is_known_type(&ty.name)
            && !self.struct_names.contains(&ty.name)
            && !enum_names.contains(&ty.name)
        {
            return Err(Diagnostic::error(
                "E0406",
                format!("unknown type `{}`", ty.name),
                ty.span,
            )
            .with_help("Kyro types are `Int`, `Float`, `Bool`, `String`, `Char`, `Unit`, a declared struct name, or a declared enum name"));
        }
        let type_matches = value.type_name() == ty.name
            || (self.struct_names.contains(&ty.name) && matches!(value, Value::Struct(_)))
            || (enum_names.contains(&ty.name) && matches!(value, Value::Enum(..)))
            // `Array<T>`: the value must be an array whose elements all
            // match the annotated element type.
            || (ty.name.starts_with("Array<")
                && matches!(value, Value::Array(_))
                && {
                    let element_name = &ty.name[6..ty.name.len() - 1];
                    match value {
                        Value::Array(items) => items.iter().all(|item| {
                            item.type_name() == element_name
                        }),
                        _ => true,
                    }
                });
        if !type_matches {
            return Err(Diagnostic::error(
                "E0404",
                format!("expected `{}`, found `{}`", ty.name, value.type_name()),
                span,
            ));
        }
        Ok(())
    }

    fn lookup(&self, name: &str) -> Option<&Binding> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
    }

    fn lookup_mut(&mut self, name: &str) -> Option<&mut Binding> {
        self.scopes
            .iter_mut()
            .rev()
            .find_map(|scope| scope.get_mut(name))
    }

    /// Build an enum value from an explicit Constructor node (M10b form;
    /// the parser does not emit it yet).
    fn construct_variant(
        &mut self,
        variant_name: &str,
        variant_span: Span,
        args: &[Expr],
    ) -> Result<Value, Diagnostic> {
        if let Some(&(enum_type, variant_index)) = self.variant_index.get(variant_name) {
            let values = args
                .iter()
                .map(|arg| self.expression(arg))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Value::Enum(enum_type, variant_index, values));
        }
        Err(Diagnostic::error(
            "E0226",
            format!("unknown variant `{variant_name}`"),
            variant_span,
        ))
    }
}

/// Apply a unary operator to a value. Shared by the AST interpreter and the
/// IR evaluator so both stages compute identically.
pub fn apply_unary(op: UnaryOp, value: Value, span: Span) -> Result<Value, Diagnostic> {
    match (op, value) {
        (UnaryOp::Neg, Value::Int(v)) => v.checked_neg().map(Value::Int).ok_or_else(|| {
            Diagnostic::error("E0402", "integer overflow while negating", span)
        }),
        (UnaryOp::Neg, Value::Float(v)) => Ok(Value::Float(-v)),
        (UnaryOp::Not, Value::Bool(v)) => Ok(Value::Bool(!v)),
        (op, value) => Err(Diagnostic::error(
            "E0400",
            format!("cannot apply `{}` to `{}`", op.symbol(), value.type_name()),
            span,
        )),
    }
}

/// Apply a binary operator to two values. Shared by the AST interpreter and
/// the IR evaluator so both stages compute identically.
pub fn apply_binary(
    op: BinaryOp,
    left: Value,
    right: Value,
    span: Span,
) -> Result<Value, Diagnostic> {
    use BinaryOp::*;

    match (op, &left, &right) {
        (Add, Value::Int(a), Value::Int(b)) => a
            .checked_add(*b)
            .map(Value::Int)
            .ok_or_else(|| overflow(op, span)),
        (Sub, Value::Int(a), Value::Int(b)) => a
            .checked_sub(*b)
            .map(Value::Int)
            .ok_or_else(|| overflow(op, span)),
        (Mul, Value::Int(a), Value::Int(b)) => a
            .checked_mul(*b)
            .map(Value::Int)
            .ok_or_else(|| overflow(op, span)),
        (Div, Value::Int(a), Value::Int(b)) => {
            if *b == 0 {
                return Err(division_by_zero(span));
            }
            a.checked_div(*b)
                .map(Value::Int)
                .ok_or_else(|| overflow(op, span))
        }
        (Rem, Value::Int(a), Value::Int(b)) => {
            if *b == 0 {
                return Err(division_by_zero(span));
            }
            a.checked_rem(*b)
                .map(Value::Int)
                .ok_or_else(|| overflow(op, span))
        }
        (Add, Value::Float(a), Value::Float(b)) => Ok(Value::Float(a + b)),
        (Sub, Value::Float(a), Value::Float(b)) => Ok(Value::Float(a - b)),
        (Mul, Value::Float(a), Value::Float(b)) => Ok(Value::Float(a * b)),
        (Div, Value::Float(a), Value::Float(b)) => Ok(Value::Float(a / b)),
        (Rem, Value::Float(a), Value::Float(b)) => Ok(Value::Float(a % b)),
        (Add, Value::Str(a), Value::Str(b)) => Ok(Value::Str(format!("{a}{b}"))),
        (Add, Value::Str(a), Value::Char(b)) => Ok(Value::Str(format!("{a}{b}"))),
        (Add, Value::Char(a), Value::Str(b)) => Ok(Value::Str(format!("{a}{b}"))),
        (Add, Value::Char(a), Value::Char(b)) => Ok(Value::Str(format!("{a}{b}"))),
        (And, Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(*a && *b)),
        (Or, Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(*a || *b)),

        (Eq, a, b) if a.type_name() == b.type_name() => Ok(Value::Bool(a == b)),
        (Ne, a, b) if a.type_name() == b.type_name() => Ok(Value::Bool(a != b)),

        (Lt, Value::Int(a), Value::Int(b)) => Ok(Value::Bool(a < b)),
        (Le, Value::Int(a), Value::Int(b)) => Ok(Value::Bool(a <= b)),
        (Gt, Value::Int(a), Value::Int(b)) => Ok(Value::Bool(a > b)),
        (Ge, Value::Int(a), Value::Int(b)) => Ok(Value::Bool(a >= b)),

        (Lt, Value::Float(a), Value::Float(b)) => Ok(Value::Bool(a < b)),
        (Le, Value::Float(a), Value::Float(b)) => Ok(Value::Bool(a <= b)),
        (Gt, Value::Float(a), Value::Float(b)) => Ok(Value::Bool(a > b)),
        (Ge, Value::Float(a), Value::Float(b)) => Ok(Value::Bool(a >= b)),

        (Lt, Value::Str(a), Value::Str(b)) => Ok(Value::Bool(a < b)),
        (Le, Value::Str(a), Value::Str(b)) => Ok(Value::Bool(a <= b)),
        (Gt, Value::Str(a), Value::Str(b)) => Ok(Value::Bool(a > b)),
        (Ge, Value::Str(a), Value::Str(b)) => Ok(Value::Bool(a >= b)),

        (Lt, Value::Char(a), Value::Char(b)) => Ok(Value::Bool(a < b)),
        (Le, Value::Char(a), Value::Char(b)) => Ok(Value::Bool(a <= b)),
        (Gt, Value::Char(a), Value::Char(b)) => Ok(Value::Bool(a > b)),
        (Ge, Value::Char(a), Value::Char(b)) => Ok(Value::Bool(a >= b)),

        _ => Err(Diagnostic::error(
            "E0400",
            format!(
                "cannot apply `{}` to `{}` and `{}`",
                op.symbol(),
                left.type_name(),
                right.type_name()
            ),
            span,
        )
        .with_help(if is_numeric(&left) && is_numeric(&right) {
            "Kyro does not convert numbers implicitly; write `1.0` or `2` explicitly"
        } else {
            "both operands must have the same type"
        })),
    }
}

fn is_numeric(value: &Value) -> bool {
    matches!(value, Value::Int(_) | Value::Float(_))
}

fn overflow(op: BinaryOp, span: Span) -> Diagnostic {
    Diagnostic::error(
        "E0402",
        format!("integer overflow in `{}`", op.symbol()),
        span,
    )
    .with_help("`Int` is a 64-bit signed integer and panics instead of wrapping")
}

fn division_by_zero(span: Span) -> Diagnostic {
    Diagnostic::error("E0401", "division by zero", span)
        .with_help("check the divisor before dividing")
}

fn is_known_type(name: &str) -> bool {
    matches!(name, "Int" | "Float" | "Bool" | "String" | "Char" | "Unit")
        // `Array<T>`: known when the element type is (the runtime check
        // verifies the value against the element type below).
        || name.strip_prefix("Array<")
            .and_then(|rest| rest.strip_suffix('>'))
            .map(is_known_type)
            .unwrap_or(false)
}

fn value_span(statement: &Stmt) -> Span {
    match statement {
        Stmt::Let { value, .. } => value.span(),
        other => other.span(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_src(src: &str) -> RunOutput {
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
        run(&parsed.program)
    }

    fn output(src: &str) -> String {
        let out = run_src(src);
        assert!(out.error.is_none(), "unexpected error: {:?}", out.error);
        out.output
    }

    fn error_code(src: &str) -> &'static str {
        match run_src(src).error {
            Some(diag) => diag.code,
            None => panic!("expected an error, but the program ran"),
        }
    }

    #[test]
    fn hello_world() {
        assert_eq!(
            output("fn main() {\nprint(\"Hello from Kyro!\")\n}"),
            "Hello from Kyro!\n"
        );
    }

    #[test]
    fn structs_store_and_read_fields() {
        assert_eq!(
            output("struct Point { x: Int, y: Int }\n\nfn main() {\n    let p = Point { x: 3, y: 4 }\n    print(p.x + p.y)\n}"),
            "7\n"
        );
    }

    #[test]
    fn struct_field_assignment_mutates() {
        assert_eq!(
            output("struct Point { x: Int, y: Int }\n\nfn main() {\n    var p = Point { x: 1, y: 2 }\n    p.x = 10\n    print(p.x + p.y)\n}"),
            "12\n"
        );
    }

    #[test]
    fn structs_pass_to_functions() {
        assert_eq!(
            output("struct Point { x: Int, y: Int }\n\nfn sum(p: Point) -> Int {\n    return p.x + p.y\n}\n\nfn main() {\n    let p = Point { x: 20, y: 22 }\n    print(sum(p))\n}"),
            "42\n"
        );
    }

    #[test]
    fn immutable_field_assignment_is_rejected() {
        assert_eq!(
            error_code("struct Point { x: Int }\n\nfn main() {\n    let p = Point { x: 1 }\n    p.x = 2\n}"),
            "E0403"
        );
    }

    #[test]
    fn unknown_field_read_is_rejected() {
        assert_eq!(
            error_code("struct Point { x: Int }\n\nfn main() {\n    let p = Point { x: 1 }\n    print(p.z)\n}"),
            "E0213"
        );
    }

    #[test]
    fn arithmetic_respects_precedence() {
        assert_eq!(
            output("fn main() {\nprint(1 + 2 * 3)\nprint(10 - 3 - 2)\nprint(7 / 2)\nprint(7 % 2)\n}"),
            "7\n5\n3\n1\n"
        );
    }

    #[test]
    fn variables_and_annotations() {
        assert_eq!(
            output("fn main() {\nlet name = \"Kyro\"\nlet age: Int = 25\nvar score: Float = 98.5\nprint(name)\nprint(age)\nprint(score)\n}"),
            "Kyro\n25\n98.5\n"
        );
    }

    #[test]
    fn var_can_be_reassigned() {
        assert_eq!(
            output("fn main() {\nvar n = 1\nn = n + 41\nprint(n)\n}"),
            "42\n"
        );
    }

    #[test]
    fn let_cannot_be_reassigned() {
        assert_eq!(error_code("fn main() {\nlet n = 1\nn = 2\n}"), "E0403");
    }

    #[test]
    fn assigning_a_different_type_is_rejected() {
        assert_eq!(error_code("fn main() {\nvar n = 1\nn = \"two\"\n}"), "E0400");
    }

    #[test]
    fn undefined_variable() {
        assert_eq!(error_code("fn main() {\nprint(username)\n}"), "E0001");
    }

    #[test]
    fn annotation_mismatch() {
        assert_eq!(error_code("fn main() {\nlet n: Int = \"one\"\n}"), "E0404");
    }

    #[test]
    fn unknown_type_name() {
        assert_eq!(error_code("fn main() {\nlet n: Number = 1\n}"), "E0406");
    }

    #[test]
    fn functions_and_recursion() {
        let src = "\
fn add(a: Int, b: Int) -> Int {
    return a + b
}

fn factorial(n: Int) -> Int {
    if n <= 1 {
        return 1
    }
    return n * factorial(n - 1)
}

fn main() {
    print(add(10, 20))
    print(factorial(10))
}
";
        assert_eq!(output(src), "30\n3628800\n");
    }

    #[test]
    fn wrong_argument_count() {
        assert_eq!(
            error_code("fn add(a: Int, b: Int) -> Int {\nreturn a + b\n}\nfn main() {\nprint(add(1))\n}"),
            "E0300"
        );
    }

    #[test]
    fn calling_something_that_is_not_a_function() {
        assert_eq!(error_code("fn main() {\nnope(1)\n}"), "E0301");
    }

    #[test]
    fn print_takes_exactly_one_argument() {
        assert_eq!(error_code("fn main() {\nprint(1, 2)\n}"), "E0300");
    }

    #[test]
    fn mixed_numeric_types_are_rejected() {
        assert_eq!(error_code("fn main() {\nprint(1 + 2.0)\n}"), "E0400");
    }

    #[test]
    fn division_by_zero() {
        assert_eq!(error_code("fn main() {\nprint(1 / 0)\n}"), "E0401");
    }

    #[test]
    fn integer_overflow() {
        assert_eq!(
            error_code("fn main() {\nprint(9223372036854775807 + 1)\n}"),
            "E0402"
        );
    }

    #[test]
    fn return_type_mismatch() {
        assert_eq!(
            error_code("fn f() -> Int {\nreturn \"no\"\n}\nfn main() {\nprint(f())\n}"),
            "E0405"
        );
    }

    #[test]
    fn missing_return_value() {
        assert_eq!(
            error_code("fn f() -> Int {\nreturn\n}\nfn main() {\nprint(f())\n}"),
            "E0405"
        );
    }

    #[test]
    fn missing_main() {
        assert_eq!(error_code("fn helper() {\nprint(1)\n}"), "E0500");
    }

    #[test]
    fn main_must_take_no_parameters() {
        assert_eq!(error_code("fn main(x: Int) {\nprint(x)\n}"), "E0500");
    }

    #[test]
    fn duplicate_function() {
        assert_eq!(
            error_code("fn f() {\n}\nfn f() {\n}\nfn main() {\n}"),
            "E0302"
        );
    }

    #[test]
    fn duplicate_parameter() {
        assert_eq!(
            error_code("fn f(a: Int, a: Int) {\n}\nfn main() {\nf(1, 2)\n}"),
            "E0303"
        );
    }

    #[test]
    fn string_concatenation() {
        assert_eq!(
            output("fn main() {\nprint(\"Hello, \" + \"Kyro\")\n}"),
            "Hello, Kyro\n"
        );
    }

    #[test]
    fn if_else_chooses_one_branch() {
        let src = "\
fn classify(age: Int) -> String {
    if age >= 18 {
        return \"Adult\"
    } else {
        return \"Minor\"
    }
}

fn main() {
    print(classify(20))
    print(classify(12))
}
";
        assert_eq!(output(src), "Adult\nMinor\n");
    }

    #[test]
    fn while_loop_accumulates() {
        let src = "\
fn main() {
    var i = 1
    var total = 0
    while i <= 10 {
        total = total + i
        i = i + 1
    }
    print(total)
}
";
        assert_eq!(output(src), "55\n");
    }

    #[test]
    fn break_and_continue_control_loops() {
        let src = "\
fn main() {
    var i = 0
    var evens = 0
    while true {
        i = i + 1
        if i % 2 == 0 {
            continue
        }
        if i > 9 {
            break
        }
        evens = evens + i
    }
    print(i)
    print(evens)
}
";
        // i runs 1..10; break fires at i == 10 (even, so `continue` fires
        // first at 10? No: 10 % 2 == 0 continues, then i = 11 breaks).
        assert_eq!(output(src), "11\n25\n");
    }

    #[test]
    fn loop_blocks_run_until_break() {
        let src = "\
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
";
        assert_eq!(output(src), "1\n3\n5\n");
    }

    #[test]
    fn builtins_compute_expected_values() {
        let src = "\
fn main() {
    print(abs(-5))
    print(abs(7))
    print(min(3, -2))
    print(max(3, -2))
    print(sqrt(4.0))
    print(floor(2.7))
    print(ceil(2.1))
    print(len(\"Kyro\"))
}
";
        assert_eq!(
            output(src),
            "5\n7\n-2\n3\n2\n2\n3\n4\n"
        );
    }

    #[test]
    fn builtins_work_in_expressions_and_calls() {
        let src = "\
fn double(n: Int) -> Int {
    return n * 2
}

fn main() {
    print(double(abs(-4)) + min(10, 20))
    print(sqrt(floor(10.9)))
    print(len(\"hi\" + \"!\"))
}
";
        assert_eq!(output(src), "18\n3.1622776601683795\n3\n");
    }

    #[test]
    fn len_of_empty_string_is_zero() {
        assert_eq!(output("fn main() {\nprint(len(\"\"))\n}"), "0\n");
    }

    #[test]
    fn continue_skips_the_rest_of_the_body() {
        let src = "\
fn main() {
    var i = 0
    var seen = 0
    while i < 5 {
        i = i + 1
        if i == 3 {
            continue
        }
        seen = seen + i
    }
    print(seen)
}
";
        assert_eq!(output(src), "12\n");
    }

    #[test]
    fn for_loop_iterates_an_exclusive_range() {
        let src = "\
fn main() {
    var total = 0
    for i in 0..5 {
        total = total + i
    }
    print(total)
}
";
        assert_eq!(output(src), "10\n");
    }

    #[test]
    fn for_loop_supports_break_and_continue() {
        let src = "\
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
";
        assert_eq!(output(src), "1\n3\n5\n");
    }

    #[test]
    fn for_loop_variable_is_immutable_at_runtime() {
        let src = "\
fn main() {
    for i in 0..2 {
        i = 5
    }
}
";
        assert_eq!(error_code(src), "E0403");
    }

    #[test]
    fn for_loop_with_equal_bounds_runs_zero_times() {
        let src = "\
fn main() {
    for i in 3..3 {
        print(i)
    }
    print(\"done\")
}
";
        assert_eq!(output(src), "done\n");
    }

    #[test]
    fn blocks_shadow_outer_bindings() {
        let src = "\
fn main() {
    let x = 1
    var y = 0
    while y < 1 {
        let x = 2
        print(x)
        y = y + 1
    }
    print(x)
}
";
        assert_eq!(output(src), "2\n1\n");
    }

    #[test]
    fn logic_short_circuits() {
        let src = "fn main() {\nprint(false && (1 / 0 == 0))\nprint(true || (1 / 0 == 0))\n}";
        assert_eq!(output(src), "false\ntrue\n");
    }

    #[test]
    fn conditions_must_be_bool() {
        assert_eq!(error_code("fn main() {\nif 1 {\nprint(1)\n}\n}"), "E0400");
    }

    #[test]
    fn chars_and_comparisons() {
        assert_eq!(
            output("fn main() {\nlet c = 'k'\nprint(c == 'k')\nprint(\"a\" < \"b\")\n}"),
            "true\ntrue\n"
        );
    }

    #[test]
    fn runaway_recursion_is_stopped() {
        let src = "fn f() -> Int {\nreturn f()\n}\nfn main() {\nprint(f())\n}";
        assert_eq!(error_code(src), "E0600");
    }

    #[test]
    fn print_result_cannot_be_used_as_a_value_in_arithmetic() {
        assert_eq!(error_code("fn main() {\nprint(print(1) + 1)\n}"), "E0400");
    }

    // ---- File I/O builtins (M37) ----

    fn temp_dir() -> std::path::PathBuf {
        // Tests run in parallel within one process: the test name keeps
        // their directories apart.
        let name = std::thread::current()
            .name()
            .unwrap_or("anon")
            .replace("::", "_");
        let dir = std::env::temp_dir().join(format!("kyro_io_test_{}_{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn write_then_read_round_trips() {
        let dir = temp_dir();
        let path = dir.join("roundtrip.txt");
        let good = path.to_string_lossy().replace('\\', "/");
        let src = format!(
            "fn main() {{\nlet ok = write_file(\"{good}\", \"line one\\nline two\")\nprint(ok)\nprint(read_file(\"{good}\"))\n}}"
        );
        assert_eq!(
            output(&src),
            "true\nline one\nline two\n",
            "roundtrip via {good}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_extends_an_existing_file() {
        let dir = temp_dir();
        let path = dir.join("append.txt");
        let good = path.to_string_lossy().replace('\\', "/");
        let src = format!(
            "fn main() {{\nwrite_file(\"{good}\", \"a\")\nappend_file(\"{good}\", \"b\")\nprint(read_file(\"{good}\"))\n}}"
        );
        assert_eq!(output(&src), "ab\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_exists_tracks_creation() {
        let dir = temp_dir();
        let path = dir.join("exists.txt");
        let good = path.to_string_lossy().replace('\\', "/");
        let src = format!(
            "fn main() {{\nprint(file_exists(\"{good}\"))\nwrite_file(\"{good}\", \"x\")\nprint(file_exists(\"{good}\"))\n}}"
        );
        assert_eq!(output(&src), "false\ntrue\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reading_a_missing_file_is_e0802() {
        assert_eq!(
            error_code("fn main() {\nprint(read_file(\"kyro_definitely_missing_file.txt\"))\n}"),
            "E0802"
        );
    }

    #[test]
    fn read_dir_lists_sorted_names_without_dots() {
        let dir = temp_dir();
        let good = dir.to_string_lossy().replace('\\', "/");
        std::fs::write(dir.join("zsub.txt"), "z").unwrap();
        std::fs::write(dir.join("alpha.txt"), "a").unwrap();
        std::fs::create_dir(dir.join("mid")).unwrap();
        let src = format!(
            "fn main() {{\nlet names = read_dir(\"{good}\")\nprint(len(names))\nprint(names[0])\nprint(names[1])\nprint(names[2])\n}}"
        );
        assert_eq!(output(&src), "3\nalpha.txt\nmid\nzsub.txt\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reading_a_missing_directory_is_e0802() {
        assert_eq!(
            error_code(
                "fn main() {\nprint(read_dir(\"kyro_definitely_missing_dir\"))\n}"
            ),
            "E0802"
        );
    }

    #[test]
    fn env_get_reads_set_and_empty_for_unset() {
        std::env::set_var("KYRO_TEST_VAR", "hello-env");
        assert_eq!(
            output("fn main() {\nprint(env_get(\"KYRO_TEST_VAR\"))\nprint(env_get(\"KYRO_DEFINITELY_UNSET_VAR\"))\n}"),
            "hello-env\n\n"
        );
        std::env::remove_var("KYRO_TEST_VAR");
    }

    #[test]
    fn remove_file_removes_an_existing_file() {
        let dir = temp_dir();
        let path = dir.join("doomed.txt");
        let good = path.to_string_lossy().replace('\\', "/");
        let src = format!(
            "fn main() {{\nwrite_file(\"{good}\", \"x\")\nprint(remove_file(\"{good}\"))\nprint(file_exists(\"{good}\"))\nprint(remove_file(\"{good}\"))\n}}"
        );
        assert_eq!(output(&src), "true\nfalse\nfalse\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn time_builtins_read_wall_clock() {
        // Sanity, not exactness: the epoch seconds must be this decade,
        // and the millisecond clock must run.
        let src = "fn main() {\nlet a = now_unix()\nsleep_ms(30)\nlet b = now_ms()\nprint(a > 1700000000)\nprint(b > 0)\n}";
        assert_eq!(output(src), "true\ntrue\n");
    }
}
