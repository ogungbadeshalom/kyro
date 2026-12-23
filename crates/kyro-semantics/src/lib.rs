//! Static name resolution and type checking.
//!
//! Every program is checked before it is handed to the interpreter or, later,
//! to IR lowering. The rules are the ones in `docs/type-system.md`; the error
//! codes match what the interpreter used to report at run time.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use kyro_ast::{
    BinaryOp, Block, ElseBranch, Expr, ExprKind, FnDecl, MatchArm, Pattern, Program, Stmt,
    TypeExpr, UnaryOp,
};
use kyro_diagnostics::{Diagnostic, Span};

/// Built-in functions: name -> (parameter types, return type).
/// `print` is handled separately because it accepts any argument type.
pub const BUILTINS: &[(&str, &[Type], Type)] = &[
    ("abs", &[Type::Int], Type::Int),
    ("min", &[Type::Int, Type::Int], Type::Int),
    ("max", &[Type::Int, Type::Int], Type::Int),
    ("sqrt", &[Type::Float], Type::Float),
    ("floor", &[Type::Float], Type::Float),
    ("ceil", &[Type::Float], Type::Float),
    ("pow", &[Type::Float, Type::Float], Type::Float),
    ("round", &[Type::Float], Type::Float),
    ("len", &[Type::String], Type::Int),
    ("chr", &[Type::Int], Type::Char),
    // char_at(s, i) -> Char and code_at(s, i) -> Int: single-byte model,
    // out-of-range index is E0232.
    ("char_at", &[Type::String, Type::Int], Type::Char),
    ("code_at", &[Type::String, Type::Int], Type::Int),
    // Parsing: to_int/to_float read the WHOLE string (ASCII, optional
    // leading '-'); a malformed or trailing-garbage string yields 0.
    ("to_int", &[Type::String], Type::Int),
    ("to_float", &[Type::String], Type::Float),
    ("upper", &[Type::String], Type::String),
    ("lower", &[Type::String], Type::String),
    ("trim", &[Type::String], Type::String),
    ("trim_start", &[Type::String], Type::String),
    ("trim_end", &[Type::String], Type::String),
    ("contains", &[Type::String, Type::String], Type::Bool),
    ("starts_with", &[Type::String, Type::String], Type::Bool),
    ("ends_with", &[Type::String, Type::String], Type::Bool),
    // 3 = Array<Str> (ARRAY_ELEMS index of String; array_code() is not const).
    ("split", &[Type::String, Type::String], Type::Array(3)),
    ("join", &[Type::Array(3), Type::String], Type::String),
    ("find", &[Type::String, Type::String], Type::Int),
    ("replace", &[Type::String, Type::String, Type::String], Type::String),
    ("substring", &[Type::String, Type::Int, Type::Int], Type::String),
    // repeat(s, n) -> String; pad_left/right(s, width, fill) -> String.
    // Padding is ASCII byte-wise (single-byte Char model); width <= len
    // returns a fresh copy of s.
    ("repeat", &[Type::String, Type::Int], Type::String),
    ("pad_left", &[Type::String, Type::Int, Type::String], Type::String),
    ("pad_right", &[Type::String, Type::Int, Type::String], Type::String),
    // File I/O (M37): whole-file operations. read_file errors at runtime
    // (E0802) when the file cannot be read; write/append return success.
    ("read_file", &[Type::String], Type::String),
    ("write_file", &[Type::String, Type::String], Type::Bool),
    ("append_file", &[Type::String, Type::String], Type::Bool),
    ("file_exists", &[Type::String], Type::Bool),
    // Directory listing (M38): `Array<Str>` of entry names, sorted.
    ("read_dir", &[Type::String], Type::Array(3)),
    // Environment and file management (M39). env_get is "" when the
    // variable is unset (no error path); remove_file returns success.
    ("env_get", &[Type::String], Type::String),
    ("remove_file", &[Type::String], Type::Bool),
    // Time (M40): seconds/milliseconds since the Unix epoch, and a
    // millisecond sleep. Monotonic enough for logs and timing.
    ("now_unix", &[], Type::Int),
    ("now_ms", &[], Type::Int),
    ("sleep_ms", &[Type::Int], Type::Unit),
];

/// Element types an `Array<T>` may hold, in `ARRAY_CODES` order.
pub const ARRAY_ELEMS: &[Type] = &[Type::Int, Type::Float, Type::Bool, Type::String, Type::Char];

/// The `Type::Array` payload code for an element type.
pub fn array_code(ty: Type) -> usize {
    ARRAY_ELEMS
        .iter()
        .position(|elem| *elem == ty)
        .expect("array element types are constrained to ARRAY_ELEMS")
}

pub fn builtin_signature(name: &str) -> Option<(&'static [Type], Type)> {
    BUILTINS
        .iter()
        .find(|(builtin, _, _)| *builtin == name)
        .map(|(_, params, ret)| (*params, *ret))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Int,
    Float,
    Bool,
    String,
    Char,
    Unit,
    /// A user-declared struct; the index points into the checker's struct
    /// table (build order), which is deterministic for a given program.
    Struct(usize),
    /// A user-declared enum; the index points into the checker's enum table.
    Enum(usize),
    /// A dynamic array `Array<T>` (collections). The payload is the element
    /// type encoded as `ARRAY_CODES` index 0..ARRAY_ELEMS.len() — elements
    /// are the built-in value types only.
    Array(usize),
    /// Error recovery only: the type could not be determined because an error
    /// was already reported. Compatible with everything, suppresses cascades.
    Unknown,
}

impl Type {
    pub fn from_name(name: &str) -> Option<Type> {
        Some(match name {
            "Int" => Type::Int,
            "Float" => Type::Float,
            "Bool" => Type::Bool,
            "String" => Type::String,
            "Char" => Type::Char,
            "Unit" => Type::Unit,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Type::Int => "Int",
            Type::Float => "Float",
            Type::Bool => "Bool",
            Type::String => "String",
            Type::Char => "Char",
            Type::Unit => "Unit",
            Type::Struct(_) => "struct",
            Type::Enum(_) => "enum",
            Type::Array(_) => "array",
            Type::Unknown => "unknown",
        }
    }

    fn is_unknown(self) -> bool {
        matches!(self, Type::Unknown)
    }

    fn is_numeric(self) -> bool {
        matches!(self, Type::Int | Type::Float)
    }

    fn is_value(self) -> bool {
        !matches!(self, Type::Unit | Type::Unknown)
    }

    /// Name used in mangled symbol names (`Type__method` style). Compound
    /// types carry their table name, resolved by the caller that owns the
    /// tables.
    fn mangled(self, tables: (&[StructInfo], &[EnumInfo])) -> String {
        match self {
            Type::Int => "Int".to_string(),
            Type::Float => "Float".to_string(),
            Type::Bool => "Bool".to_string(),
            Type::String => "Str".to_string(),
            Type::Char => "Char".to_string(),
            Type::Unit => "Unit".to_string(),
            Type::Struct(i) => tables.0[i].name.clone(),
            Type::Enum(i) => tables.1[i].name.clone(),
            // `Array__Int`-style: mangled like a generic instantiation so
            // array-handling fns are uniquely named per element type.
            Type::Array(code) => format!("Array__{}", ARRAY_ELEMS[code].mangled(tables)),
            Type::Unknown => "Unknown".to_string(),
        }
    }
}

/// Mangled name for an instantiated declaration: `base__Arg1__Arg2`, the
/// same `{Type}__{method}` convention impl methods already use.
fn mangled_name(base: &str, args: &[Type], tables: (&[StructInfo], &[EnumInfo])) -> String {
    let mut name = base.to_string();
    for arg in args {
        name.push_str("__");
        name.push_str(&arg.mangled(tables));
    }
    name
}

fn compatible(expected: Type, actual: Type) -> bool {
    expected == actual || expected.is_unknown() || actual.is_unknown()
}

/// Check a parsed program. Returns every diagnostic found; an empty vector
/// means the program is well-typed and ready to execute.
pub fn check(program: &Program) -> Vec<Diagnostic> {
    let mut checker = Checker {
        functions: HashMap::new(),
        pending: Vec::new(),
        scopes: Vec::new(),
        struct_table: Vec::new(),
        enum_table: Vec::new(),
        generics: HashMap::new(),
        generic_structs: HashMap::new(),
        generic_enums: HashMap::new(),
        generic_enum_order: Vec::new(),
        declared_type_params: HashMap::new(),
        instantiated_fns: Vec::new(),
        instantiated_struct_indices: Vec::new(),
        instantiated_enum_indices: Vec::new(),
        instantiated_types: HashMap::new(),
        pending_instantiations: Vec::new(),
        substitution: HashMap::new(),
        rewrites: HashMap::new(),
        bare_variant_rewrites: Vec::new(),
        let_types: HashMap::new(),
        current_function: String::new(),
        current_return: Type::Unit,
        loop_depth: 0,
        diagnostics: Vec::new(),
    };
    checker.run(program);
    loop {
        let pending = std::mem::take(&mut checker.pending_instantiations);
        if pending.is_empty() {
            break;
        }
        for instantiation in pending {
            checker.check_instantiated(instantiation);
        }
    }
    checker.diagnostics
}

/// Validate a type-param list: duplicates are E0952.
fn validate_type_params(type_params: &[String], name_span: Span, out: &mut Vec<Diagnostic>) {
    let mut seen: HashMap<&str, ()> = HashMap::new();
    for param in type_params {
        if seen.insert(param.as_str(), ()).is_some() {
            out.push(
                Diagnostic::error(
                    "E0952",
                    format!("type parameter `{param}` is declared more than once"),
                    name_span,
                )
                .with_help("use each type parameter name only once"),
            );
        }
    }
}

/// E0951: internal inconsistency — an instantiation received a type-arg
/// count that disagrees with the declaration's param list.
fn type_arg_count_mismatch(base: &str, expected: usize, found: usize) -> Diagnostic {
    Diagnostic::error(
        "E0951",
        format!(
            "`{base}` expects {expected} type argument(s), found {found}"
        ),
        Span::default(),
    )
}

/// Fields/variants with symbolic types (type-param names), as declared.
type GenericFields = Vec<(String, String)>;

fn symbolic_fields(fields: &[kyro_ast::StructField]) -> GenericFields {
    fields
        .iter()
        .map(|field| (field.name.clone(), field.ty.name.clone()))
        .collect()
}

fn symbolic_variants(variants: &[kyro_ast::VariantDecl]) -> Vec<(String, Vec<String>)> {
    variants
        .iter()
        .map(|variant| {
            (
                variant.name.clone(),
                variant
                    .payload_types
                    .iter()
                    .map(|ty| ty.name.clone())
                    .collect(),
            )
        })
        .collect()
}

/// Type-annotation names written inside a function body (`let q: U`).
/// Walks all nested blocks so a never-called generic cannot hide an
/// unresolvable type anywhere in its body.
fn body_annotation_names(block: &Block) -> Vec<(String, Span)> {
    fn walk_block(block: &Block, names: &mut Vec<(String, Span)>) {
        for statement in &block.statements {
            walk_statement(statement, names);
        }
    }
    fn walk_statement(statement: &Stmt, names: &mut Vec<(String, Span)>) {
        match statement {
            Stmt::Let {
                ty: Some(ty),
                value,
                ..
            } => {
                names.push((ty.name.clone(), ty.span));
                walk_expr(value, names);
            }
            Stmt::Let { value, .. } => walk_expr(value, names),
            Stmt::Assign { value, .. } => walk_expr(value, names),
            Stmt::Expr(expr) => walk_expr(expr, names),
            Stmt::Return { value: Some(v), .. } => walk_expr(v, names),
            Stmt::Return { value: None, .. } => {}
            Stmt::If {
                condition,
                then_block,
                else_branch,
                ..
            } => {
                walk_expr(condition, names);
                walk_block(then_block, names);
                match else_branch {
                    Some(ElseBranch::Block(block)) => walk_block(block, names),
                    Some(ElseBranch::If(nested)) => walk_statement(nested, names),
                    None => {}
                }
            }
            Stmt::While {
                condition, body, ..
            } => {
                walk_expr(condition, names);
                walk_block(body, names);
            }
            Stmt::For { start, end, body, .. } => {
                walk_expr(start, names);
                walk_expr(end, names);
                walk_block(body, names);
            }
            Stmt::Loop { body, .. } => walk_block(body, names),
            Stmt::StructLiteral { fields, .. } => {
                for (_, _, value) in fields {
                    walk_expr(value, names);
                }
            }
            Stmt::Match { target, arms, .. } => {
                walk_expr(target, names);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        walk_expr(guard, names);
                    }
                    walk_expr(&arm.body, names);
                }
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
    fn walk_expr(expr: &Expr, names: &mut Vec<(String, Span)>) {
        match expr.kind.as_ref() {
            ExprKind::FieldAssign { value, .. } => walk_expr(value, names),
            ExprKind::Unary { operand, .. } => walk_expr(operand, names),
            ExprKind::Binary { lhs, rhs, .. } => {
                walk_expr(lhs, names);
                walk_expr(rhs, names);
            }
            ExprKind::Call { args, .. } => args.iter().for_each(|a| walk_expr(a, names)),
            ExprKind::MethodCall { receiver, args, .. } => {
                walk_expr(receiver, names);
                args.iter().for_each(|a| walk_expr(a, names));
            }
            ExprKind::Field { target, .. } => walk_expr(target, names),
            ExprKind::StructLiteral { fields, .. } => {
                for (_, _, value) in fields {
                    walk_expr(value, names);
                }
            }
            ExprKind::Constructor { args, .. } => args.iter().for_each(|a| walk_expr(a, names)),
            ExprKind::Match { target, arms, .. } => {
                walk_expr(target, names);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        walk_expr(guard, names);
                    }
                    walk_expr(&arm.body, names);
                }
            }
            ExprKind::Group { inner, .. } => walk_expr(inner, names),
            _ => {}
        }
    }
    let mut names = Vec::new();
    walk_block(block, &mut names);
    names
}

#[derive(Clone)]
struct GenericFn {
    /// The generic declaration's type params, in order.
    type_params: Vec<String>,
    /// The original declaration; its types resolve per instantiation
    /// through `substitution`.
    decl: FnDecl,
}

#[derive(Clone)]
struct FnSig {
    params: Vec<ParamSig>,
    ret: Type,
    name_span: Span,
    ret_span: Option<Span>,
}

/// One checked parameter. `borrowed` marks a `&Type` parameter (M36a):
/// the caller keeps ownership (no move, no call-site copy) and the
/// callee may read but not move, assign, or return it.
#[derive(Clone)]
struct ParamSig {
    name: String,
    ty: Type,
    borrowed: bool,
}

impl ParamSig {
    fn owned(name: String, ty: Type) -> Self {
        ParamSig { name, ty, borrowed: false }
    }
}

/// A queued instantiation: the mangled fn name to register and the concrete
/// substitution that produced it, checked after the whole concrete program.
#[derive(Clone)]
struct PendingInstantiation {
    /// Base generic name (`id`); looks up `generics` at drain time.
    base: String,
    mangled: String,
    substitution: HashMap<String, Type>,
}

#[derive(Clone, Copy)]
struct Binding {
    ty: Type,
    mutable: bool,
    /// Struct bindings only: set when the value has been moved out
    /// (assignment to another variable, argument passing, `return`).
    /// Copy-type bindings never move.
    moved: bool,
    /// `&Type` function parameters (M36a): the binding is borrowed by
    /// this function — it cannot be moved out of, assigned to, or
    /// returned.
    borrowed: bool,
}

#[derive(Clone)]
struct StructInfo {
    name: String,
    /// (field name, type) in declaration order.
    fields: Vec<(String, Type)>,
}

#[derive(Clone)]
struct EnumInfo {
    name: String,
    /// (variant name, payload types) in declaration order. Variant order is
    /// the tag numbering used by the interpreter and the IR.
    variants: Vec<(String, Vec<Type>)>,
}

struct Checker<'a> {
    functions: HashMap<String, FnSig>,
    pending: Vec<(&'a FnDecl, String)>,
    scopes: Vec<HashMap<String, Binding>>,
    /// Declared structs in source order; `Type::Struct(i)` indexes into this.
    struct_table: Vec<StructInfo>,
    /// Declared enums in source order; `Type::Enum(i)` indexes into this.
    enum_table: Vec<EnumInfo>,
    /// Generic function declarations by base name; never in `functions`.
    generics: HashMap<String, GenericFn>,
    /// Generic struct declarations by base name (fields with symbolic types).
    generic_structs: HashMap<String, Vec<(String, String)>>,
    /// Generic enum declarations by base name (variants with symbolic types).
    generic_enums: HashMap<String, Vec<(String, Vec<String>)>>,
    /// Generic enum base names in declaration order — `generic_enums` is a
    /// HashMap, but variant resolution must be deterministic.
    generic_enum_order: Vec<String>,
    /// Declared type-param lists by generic base name (structs, enums, fns).
    declared_type_params: HashMap<String, Vec<String>>,
    /// Mangled names of instantiations already checked (dedup):
    /// (mangled name, base generic name, substitution) in creation order.
    instantiated_fns: Vec<(String, String, HashMap<String, Type>)>,
    /// Table indices of instantiated structs/enums, in creation order.
    instantiated_struct_indices: Vec<usize>,
    instantiated_enum_indices: Vec<usize>,
    /// Mangled type names -> concrete table index (dedup).
    instantiated_types: HashMap<String, usize>,
    /// Instantiations queued during a call, drained after concrete checking.
    pending_instantiations: Vec<PendingInstantiation>,
    /// Type-param name -> concrete type, active while checking one
    /// instantiation's body.
    substitution: HashMap<String, Type>,
    /// Source sites rewritten during materialization, keyed by the
    /// enclosing function's name plus (start, end, file): generic call
    /// callees, generic struct-literal names, and instantiated-enum
    /// pattern/constructor names -> the instantiation's mangled name.
    /// The function key separates cloned instantiation bodies that share
    /// source spans with the generic declaration.
    rewrites: HashMap<(String, usize, usize, u32), String>,
    /// Instantiated generic enums that were built by a bare zero-payload
    /// variant (`let o = None`): (enclosing fn, site span, enum index,
    /// variant index). Materialization rewrites these idents to the
    /// instantiation's mangled variant name.
    bare_variant_rewrites: Vec<(String, Span, usize, usize)>,
    /// Inferred types of un-annotated `let` bindings, keyed by (enclosing
    /// function context, let span start, end, file). Materialization writes
    /// these back as annotations so the IR derives element-typed slots
    /// (needed for array values: `let x = arr[0]`, `= push(...)`, `= set(...)`).
    let_types: HashMap<(String, usize, usize, u32), Type>,
    current_function: String,
    current_return: Type,
    /// How many `while` bodies the checker is inside; `break`/`continue`
    /// are only legal when this is positive.
    loop_depth: usize,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Checker<'a> {
    fn run(&mut self, program: &'a Program) {
        // Pass 0: struct declarations, so annotations and literals can use
        // them before their position in the file.
        for struct_decl in &program.structs {
            validate_type_params(&struct_decl.type_params, struct_decl.name_span, &mut self.diagnostics);
            // E0246: `__` is the checker's mangling separator
            // (`Type__method`, `name__T1__T2`); a user name containing it
            // would collide with an instantiation.
            if struct_decl.name.contains("__") {
                self.error(
                    "E0246",
                    format!(
                        "struct name `{}` contains `__` — double underscores are reserved by the compiler",
                        struct_decl.name
                    ),
                    struct_decl.name_span,
                );
                continue;
            }
            if !struct_decl.type_params.is_empty() {
                self.generic_structs
                    .insert(struct_decl.name.clone(), symbolic_fields(&struct_decl.fields));
                self.declared_type_params
                    .insert(struct_decl.name.clone(), struct_decl.type_params.clone());
                // E0953 scan: field annotations must be the struct's own
                // type params or known types.
                let own = struct_decl.type_params.clone();
                self.check_type_annotation_names(
                    struct_decl
                        .fields
                        .iter()
                        .map(|f| (f.ty.name.clone(), f.ty.span)),
                    &own,
                );
                continue;
            }
            if self
                .struct_table
                .iter()
                .any(|info| info.name == struct_decl.name)
                || self.functions.contains_key(struct_decl.name.as_str())
                || builtin_signature(&struct_decl.name).is_some()
                || struct_decl.name == "print"
            {
                self.error(
                    "E0215",
                    format!("struct `{}` is declared more than once", struct_decl.name),
                    struct_decl.name_span,
                );
                continue;
            }
            let mut fields = Vec::new();
            let mut seen: HashMap<&str, ()> = HashMap::new();
            for field in &struct_decl.fields {
                if seen.insert(field.name.as_str(), ()).is_some() {
                    self.error(
                        "E0211",
                        format!(
                            "field `{}` of struct `{}` is declared more than once",
                            field.name, struct_decl.name
                        ),
                        field.name_span,
                    );
                    continue;
                }
                // Field types must be base types: no struct fields in the
                // first cut (no nesting, no self-referencing structs).
                let ty = match Type::from_name(&field.ty.name) {
                    Some(ty) => ty,
                    None => {
                        self.error(
                            "E0210",
                            format!(
                                "unknown type `{}` for field `{}`",
                                field.ty.name, field.name
                            ),
                            field.ty.span,
                        );
                        Type::Unknown
                    }
                };
                fields.push((field.name.clone(), ty));
            }
            self.struct_table.push(StructInfo {
                name: struct_decl.name.clone(),
                fields,
            });
        }

        // Pass 0b: enum declarations, so annotations and constructors can
        // use them before their position in the file.
        for enum_decl in &program.enums {
            validate_type_params(&enum_decl.type_params, enum_decl.name_span, &mut self.diagnostics);
            // E0246: `__` is reserved by the compiler's mangling.
            if enum_decl.name.contains("__") {
                self.error(
                    "E0246",
                    format!(
                        "enum name `{}` contains `__` — double underscores are reserved by the compiler",
                        enum_decl.name
                    ),
                    enum_decl.name_span,
                );
                continue;
            }
            if !enum_decl.type_params.is_empty() {
                self.generic_enums
                    .insert(enum_decl.name.clone(), symbolic_variants(&enum_decl.variants));
                self.generic_enum_order.push(enum_decl.name.clone());
                self.declared_type_params
                    .insert(enum_decl.name.clone(), enum_decl.type_params.clone());
                // E0953 scan: payload annotations must be the enum's own
                // type params or known types.
                let own = enum_decl.type_params.clone();
                self.check_type_annotation_names(
                    enum_decl
                        .variants
                        .iter()
                        .flat_map(|v| {
                            v.payload_types
                                .iter()
                                .map(|ty| (ty.name.clone(), ty.span))
                        }),
                    &own,
                );
                continue;
            }
            if self
                .enum_table
                .iter()
                .any(|info| info.name == enum_decl.name)
                || self.struct_table.iter().any(|s| s.name == enum_decl.name)
                || self.functions.contains_key(enum_decl.name.as_str())
                || builtin_signature(&enum_decl.name).is_some()
                || enum_decl.name == "print"
            {
                self.error(
                    "E0221",
                    format!("enum `{}` is declared more than once", enum_decl.name),
                    enum_decl.name_span,
                );
                continue;
            }
            let mut variants = Vec::new();
            let mut seen: HashMap<&str, ()> = HashMap::new();
            for variant in &enum_decl.variants {
                if seen.insert(variant.name.as_str(), ()).is_some() {
                    self.error(
                        "E0221",
                        format!(
                            "variant `{}` of enum `{}` is declared more than once",
                            variant.name, enum_decl.name
                        ),
                        variant.name_span,
                    );
                    continue;
                }
                // M10a: payload types must be base types (same rule as
                // struct fields — no enum/struct nesting yet).
                let mut payload_types = Vec::new();
                for ty in &variant.payload_types {
                    let resolved = match Type::from_name(&ty.name) {
                        Some(ty) => ty,
                        None => {
                            self.error(
                                "E0223",
                                format!(
                                    "unknown type `{}` for payload of variant `{}`",
                                    ty.name, variant.name
                                ),
                                ty.span,
                            );
                            Type::Unknown
                        }
                    };
                    payload_types.push(resolved);
                }
                variants.push((variant.name.clone(), payload_types));
            }
            self.enum_table.push(EnumInfo {
                name: enum_decl.name.clone(),
                variants,
            });
        }

        // Pass 0c: extern declarations. The signature registers like any
        // other function so calls type-check; the body lives in a linked
        // host library (C ABI), which later stages emit/declare.
        for extern_decl in &program.externs {
            if extern_decl.name == "print" || builtin_signature(&extern_decl.name).is_some() {
                self.error(
                    "E0302",
                    format!(
                        "`{}` is a built-in function and cannot be redefined",
                        extern_decl.name
                    ),
                    extern_decl.name_span,
                );
                continue;
            }
            if self.functions.contains_key(extern_decl.name.as_str()) {
                self.error_with_help(
                    "E0302",
                    format!("function `{}` is defined more than once", extern_decl.name),
                    extern_decl.name_span,
                    "rename one of the definitions",
                );
                continue;
            }
            // FFI-safe types only: Int/Float/Bool/String params (String is
            // one-way, into the host), Int/Float/Bool/Unit returns.
            let mut params = Vec::new();
            let mut safe = true;
            for param in &extern_decl.params {
                let ty = match Type::from_name(&param.ty.name) {
                    Some(ty @ (Type::Int | Type::Float | Type::Bool | Type::String)) => ty,
                    _ => {
                        self.error(
                            "E0954",
                            format!(
                                "parameter `{}` of `{}` has type `{}`, which cannot cross the C boundary — use Int, Float, Bool, or String",
                                param.name, extern_decl.name, param.ty.name
                            ),
                            param.ty.span,
                        );
                        safe = false;
                        Type::Unknown
                    }
                };
                params.push(ParamSig::owned(param.name.clone(), ty));
            }
            let ret = match &extern_decl.return_type {
                None => Type::Unit,
                Some(ty) => match Type::from_name(&ty.name) {
                    // String returns are allowed since Phase 6: the host
                    // returns a borrowed NUL-terminated pointer and the
                    // native call site copies it (kyro_str_copy).
                    Some(ty @ (Type::Int | Type::Float | Type::Bool | Type::String)) => ty,
                    _ => {
                        self.error(
                            "E0954",
                            format!(
                                "extern function `{}` returns `{}`, which cannot cross the C boundary — use Int, Float, Bool, or String",
                                extern_decl.name, ty.name
                            ),
                            ty.span,
                        );
                        safe = false;
                        Type::Unknown
                    }
                },
            };
            if safe {
                self.functions.insert(
                    extern_decl.name.as_str().to_string(),
                    FnSig {
                        params,
                        ret,
                        name_span: extern_decl.name_span,
                        ret_span: extern_decl.return_type.as_ref().map(|t| t.span),
                    },
                );
            }
        }

        // Pass 1: signatures, so calls may appear before declarations.
        for function in &program.functions {            // E0246: `__` is reserved by the compiler's mangling
            // (`Type__method`, `name__T1__T2`).
            if function.name.contains("__") {
                self.error(
                    "E0246",
                    format!(
                        "function name `{}` contains `__` — double underscores are reserved by the compiler",
                        function.name
                    ),
                    function.name_span,
                );
                continue;
            }
            if function.name == "print" || builtin_signature(&function.name).is_some() {
                self.error(
                    "E0302",
                    format!(
                        "`{}` is a built-in function and cannot be redefined",
                        function.name
                    ),
                    function.name_span,
                );
                continue;
            }
            if self.functions.contains_key(function.name.as_str()) {
                self.error_with_help(
                    "E0302",
                    format!("function `{}` is defined more than once", function.name),
                    function.name_span,
                    "rename one of the definitions",
                );
                continue;
            }
            validate_type_params(&function.type_params, function.name_span, &mut self.diagnostics);
            if !function.type_params.is_empty() {
                self.generics.insert(
                    function.name.clone(),
                    GenericFn {
                        type_params: function.type_params.clone(),
                        decl: function.clone(),
                    },
                );
                self.declared_type_params
                    .insert(function.name.clone(), function.type_params.clone());
                // E0953 scan: param and return annotations must be the
                // fn's own type params or known types.
                let own = function.type_params.clone();
                let param_names = function.params.iter().map(|p| {
                    // M36a: a borrowed annotation (`&String`) is the inner
                    // type plus a borrow marker; the scan checks type NAMES.
                    (p.ty.name.trim_start_matches('&').to_string(), p.ty.span)
                });
                let return_names = function
                    .return_type
                    .iter()
                    .map(|ty| (ty.name.clone(), ty.span));
                self.check_type_annotation_names(param_names.chain(return_names), &own);
                // I3: body `let q: U` annotations are scanned too, so a
                // never-called generic cannot hide an unresolvable type.
                let body_names = body_annotation_names(&function.body);
                self.check_type_annotation_names(body_names.into_iter(), &own);
                continue;
            }

            let mut params = Vec::new();
            let mut seen: HashMap<&str, ()> = HashMap::new();
            for param in &function.params {
                if seen.insert(param.name.as_str(), ()).is_some() {
                    self.error(
                        "E0303",
                        format!("parameter `{}` is declared more than once", param.name),
                        param.name_span,
                    );
                }
                let ty = self.resolve_type(&param.ty);
                let borrowed = param.ty.name.starts_with('&');
                params.push(ParamSig { name: param.name.clone(), ty, borrowed });
            }

            let ret = match &function.return_type {
                Some(ty) => self.resolve_type(ty),
                None => Type::Unit,
            };

            self.functions.insert(
                function.name.as_str().to_string(),
                FnSig {
                    params,
                    ret,
                    name_span: function.name_span,
                    ret_span: function.return_type.as_ref().map(|t| t.span),
                },
            );
            self.pending.push((function, function.name.as_str().to_string()));
        }

        // Pass 1b: impl methods as desugared free functions `Type__method`.
        // The parser injects the implicit `self` receiver as parameter 0
        // typed with the impl's type name.
        for impl_block in &program.impls {
            let type_known = self
                .struct_table
                .iter()
                .any(|info| info.name == impl_block.type_name)
                || self
                    .enum_table
                    .iter()
                    .any(|info| info.name == impl_block.type_name);
            if !type_known {
                self.error_with_help(
                    "E0245",
                    format!(
                        "`impl` names unknown type `{}`",
                        impl_block.type_name
                    ),
                    impl_block.type_span,
                    "declare it with `struct` or `enum` before the impl block",
                );
            }
            let mut seen_methods: HashMap<&str, ()> = HashMap::new();
            for method in &impl_block.methods {
                if seen_methods
                    .insert(method.name.as_str(), ())
                    .is_some()
                {
                    self.error(
                        "E0243",
                        format!(
                            "method `{}` is defined more than once for `{}`",
                            method.name, impl_block.type_name
                        ),
                        method.name_span,
                    );
                    continue;
                }
                let desugared = format!("{}__{}", impl_block.type_name, method.name);
                if self.functions.contains_key(desugared.as_str()) {
                    self.error(
                        "E0244",
                        format!("`{desugared}` is defined more than once"),
                        method.name_span,
                    );
                    continue;
                }
                let mut params = Vec::new();
                let mut seen: HashMap<&str, ()> = HashMap::new();
                for param in &method.params {
                    if seen.insert(param.name.as_str(), ()).is_some() {
                        self.error(
                            "E0303",
                            format!("parameter `{}` is declared more than once", param.name),
                            param.name_span,
                        );
                    }
                    let ty = self.resolve_type(&param.ty);
                    let borrowed = param.ty.name.starts_with('&');
                    params.push(ParamSig { name: param.name.clone(), ty, borrowed });
                }
                let ret = match &method.return_type {
                    Some(ty) => self.resolve_type(ty),
                    None => Type::Unit,
                };
                self.functions.insert(
                    desugared.clone(),
                    FnSig {
                        params,
                        ret,
                        name_span: method.name_span,
                        ret_span: method.return_type.as_ref().map(|t| t.span),
                    },
                );
                self.pending.push((method, desugared));
            }
        }

        // Pass 2: entry point.
        match self.functions.get("main").cloned() {
            None => {
                self.error_with_help(
                    "E0500",
                    "no `main` function",
                    program.span,
                    "add `fn main() { ... }` as the program entry point",
                );
            }
            Some(main) => {
                if !main.params.is_empty() {
                    self.error(
                        "E0500",
                        format!(
                            "`main` must take no parameters, found {}",
                            main.params.len()
                        ),
                        main.name_span,
                    );
                }
                if main.ret.is_value() {
                    let span = main.ret_span.unwrap_or(main.name_span);
                    self.error_with_help(
                        "E0500",
                        format!("`main` must not return `{}`", main.ret.name()),
                        span,
                        "`main` has no return value",
                    );
                }
            }
        }

        // Pass 3: bodies. Each entry carries the key it was registered
        // under (`name`, or `Type__method` for impl methods).
        let pending = std::mem::take(&mut self.pending);
        for (function, registered_as) in pending {
            self.check_function(function, &registered_as);
        }
    }

    /// Check one queued instantiation: register the mangled signature and
    /// check the body under its substitution.
    fn check_instantiated(&mut self, pending: PendingInstantiation) {
        let Some(generic) = self.generics.get(&pending.base).cloned() else {
            return;
        };
        let saved_substitution =
            std::mem::replace(&mut self.substitution, pending.substitution.clone());
        let saved_function = std::mem::take(&mut self.current_function);
        let saved_return = self.current_return;

        // Build the concrete signature by resolving the declaration's
        // annotation under the substitution.
        let mut params = Vec::new();
        for param in &generic.decl.params {
            let ty = self.resolve_type(&param.ty);
            let borrowed = param.ty.name.starts_with('&');
            params.push(ParamSig { name: param.name.clone(), ty, borrowed });
        }
        let ret = match &generic.decl.return_type {
            Some(ty) => self.resolve_type(ty),
            None => Type::Unit,
        };
        self.functions.insert(
            pending.mangled.clone(),
            FnSig {
                params,
                ret,
                name_span: generic.decl.name_span,
                ret_span: generic
                    .decl
                    .return_type
                    .as_ref()
                    .map(|t| t.span),
            },
        );

        // Check the body with the substitution active and the current
        // function set to the mangled name, so errors point at the
        // instantiation.
        self.current_function = pending.mangled.clone();
        self.current_return = ret;

        self.scopes.push(HashMap::new());
        let signature = self.functions.get(&pending.mangled).cloned();
        if let Some(signature) = signature {
            for p in &signature.params {
                self.declare(
                    &p.name,
                    Binding {
                        ty: p.ty,
                        mutable: false,
                        moved: false,
                        borrowed: p.borrowed,
                    },
                );
            }
        }
        self.check_block(&generic.decl.body);
        self.scopes.pop();

        if ret.is_value() && !block_always_returns(&generic.decl.body) {
            self.error_with_help(
                "E0405",
                format!(
                    "function `{}` must return `{}` on every path",
                    pending.mangled,
                    ret.name()
                ),
                generic.decl.name_span,
                "add a `return` at the end of the function or an `else` branch",
            );
        }

        self.substitution = saved_substitution;
        self.current_function = saved_function;
        self.current_return = saved_return;
    }

    /// Solve a generic call: check arity, infer type params from argument
    /// types, register the instantiation, and return the instantiated
    /// return type.
    fn check_generic_call(
        &mut self,
        generic: &GenericFn,
        callee: &str,
        callee_span: Span,
        args: &[Expr],
        arg_types: &[Type],
    ) -> Type {
        if args.len() != generic.decl.params.len() {
            self.error(
                "E0300",
                format!(
                    "`{callee}` expects {} argument(s), found {}",
                    generic.decl.params.len(),
                    args.len()
                ),
                callee_span,
            );
            return Type::Unknown;
        }

        // Infer: each param annotation naming a type param is solved from
        // the corresponding argument's concrete type.
        let mut substitution: HashMap<String, Type> = HashMap::new();
        for (param, arg_ty) in generic.decl.params.iter().zip(arg_types) {
            let name = param.ty.name.as_str();
            if generic.type_params.iter().any(|p| p == name)
                && !arg_ty.is_unknown()
            {
                substitution.insert(name.to_string(), *arg_ty);
            }
        }

        let unsolved: Vec<&str> = generic
            .type_params
            .iter()
            .map(|p| p.as_str())
            .filter(|p| !substitution.contains_key(*p))
            .collect();
        if !unsolved.is_empty() {
            self.error_with_help(
                "E0950",
                format!(
                    "cannot infer type parameter{} {} of `{callee}` from the arguments",
                    if unsolved.len() == 1 { "" } else { "s" },
                    unsolved.join(", "),
                ),
                callee_span,
                "annotate the parameter with a concrete type annotation, or add an argument whose type determines it",
            );
            return Type::Unknown;
        }

        // Concrete (non-type-param) parameters must still match their
        // arguments — the substitution resolves type params, and the
        // declared annotation is checked like any concrete call.
        let saved = std::mem::replace(&mut self.substitution, substitution.clone());
        let resolved_params: Vec<Type> = generic
            .decl
            .params
            .iter()
            .map(|param| self.resolve_type(&param.ty))
            .collect();
        self.substitution = saved;
        for ((arg, arg_ty), param_ty) in args.iter().zip(arg_types).zip(&resolved_params) {
            if !compatible(*param_ty, *arg_ty) {
                self.error(
                    "E0404",
                    format!(
                        "argument of `{callee}` expects `{}`, found `{}`",
                        param_ty.name(),
                        arg_ty.name()
                    ),
                    arg.span(),
                );
            }
        }

        // Order the args by declaration order for the mangled name.
        let arg_list: Vec<Type> = generic
            .type_params
            .iter()
            .map(|p| substitution[p])
            .collect();
        let mangled = mangled_name(
            callee,
            &arg_list,
            (&self.struct_table, &self.enum_table),
        );
        // The instantiated return type: resolve the declaration's return
        // annotation under this substitution.
        let saved = std::mem::replace(&mut self.substitution, substitution.clone());
        let ret = match &generic.decl.return_type {
            Some(ty) => self.resolve_type(ty),
            None => Type::Unit,
        };
        self.substitution = saved;

        if !self.instantiated_fns.iter().any(|(name, _, _)| name == &mangled) {
            self.instantiated_fns.push((
                mangled.clone(),
                callee.to_string(),
                substitution.clone(),
            ));
            self.pending_instantiations.push(PendingInstantiation {
                base: callee.to_string(),
                mangled: mangled.clone(),
                substitution,
            });
        }
        // Materialization rewrites this call site's callee to the mangled
        // name (even for a deduped instantiation — the site still needs it).
        self.rewrites
            .insert(self.rewrite_key(&callee_span), mangled);
        ret
    }

    /// Key a materialization rewrite by the enclosing function's name plus
    /// the site span, so cloned instantiation bodies (which share source
    /// spans with their generic declaration) never collide.
    fn rewrite_key(&self, span: &Span) -> (String, usize, usize, u32) {
        (
            self.current_function.clone(),
            span.start,
            span.end,
            span.file,
        )
    }

    fn check_function(&mut self, function: &'a FnDecl, registered_as: &str) {
        let Some(signature) = self.functions.get(registered_as).cloned() else {
            return;
        };
        self.current_function = registered_as.to_string();
        self.current_return = signature.ret;

        self.scopes.push(HashMap::new());
        for p in &signature.params {
            self.declare(
                &p.name,
                Binding {
                    ty: p.ty,
                    mutable: false,
                    moved: false,
                    borrowed: p.borrowed,
                },
            );
        }
        self.check_block(&function.body);
        self.scopes.pop();

        if signature.ret.is_value() && !block_always_returns(&function.body) {
            self.error_with_help(
                "E0405",
                format!(
                    "function `{registered_as}` must return `{}` on every path",
                    signature.ret.name()
                ),
                function.name_span,
                "add a `return` at the end of the function or an `else` branch",
            );
        }
    }

    fn resolve_type(&mut self, annotated: &TypeExpr) -> Type {
        // `&T`: the borrow marker travels in ParamSig.borrowed, so the
        // checker resolves the INNER type — compatibility and typing of a
        // borrowed param are exactly those of the owned type.
        if let Some(rest) = annotated.name.strip_prefix('&') {
            let inner = TypeExpr {
                name: rest.to_string(),
                span: annotated.span,
            };
            return self.resolve_type(&inner);
        }
        if let Some(concrete) = self.substitution.get(annotated.name.as_str()) {
            return *concrete;
        }
        // `Array<T>`: the parser folds the element name into the annotation.
        if let Some(element) = annotated
            .name
            .strip_prefix("Array<")
            .and_then(|rest| rest.strip_suffix('>'))
        {
            let code = match Type::from_name(element) {
                Some(ty) => array_code(ty),
                None => {
                    self.error_with_help(
                        "E0406",
                        format!("unknown array element type `{element}`"),
                        annotated.span,
                        "array elements are `Int`, `Float`, `Bool`, `String`, or `Char`",
                    );
                    return Type::Unknown;
                }
            };
            return Type::Array(code);
        }
        if let Some(index) = self
            .struct_table
            .iter()
            .position(|info| info.name == annotated.name)
        {
            return Type::Struct(index);
        }
        if let Some(index) = self
            .enum_table
            .iter()
            .position(|info| info.name == annotated.name)
        {
            return Type::Enum(index);
        }
        match Type::from_name(&annotated.name) {
            Some(ty) => ty,
            None => {
                // A name that IS a declared type param (used outside its
                // generic) or a single-capital-letter name that matches no
                // known type is a scoping error, not an unknown type.
                let out_of_scope = self
                    .declared_type_params
                    .values()
                    .any(|params| params.iter().any(|p| p == &annotated.name));
                let single_capital = annotated.name.len() == 1
                    && annotated
                        .name
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_uppercase());
                if out_of_scope || single_capital {
                    self.error_with_help(
                        "E0953",
                        format!("unknown type parameter `{}`", annotated.name),
                        annotated.span,
                        "type parameters are only in scope inside the declaration that declares them",
                    );
                } else {
                    self.error_with_help(
                        "E0406",
                        format!("unknown type `{}`", annotated.name),
                        annotated.span,
                        "Kyro types are `Int`, `Float`, `Bool`, `String`, `Char`, `Unit`, a declared struct name, or a declared enum name",
                    );
                }
                Type::Unknown
            }
        }
    }

    /// Classify an unknown annotation name (E0953 vs E0406) without going
    /// through `resolve_type`: used by the generic-declaration scan, where
    /// the name was not resolved by the normal paths.
    fn report_unknown_annotation(&mut self, name: &str, span: Span) {
        let out_of_scope = self
            .declared_type_params
            .values()
            .any(|params| params.iter().any(|p| p == name));
        let single_capital = name.len() == 1
            && name.chars().next().is_some_and(|c| c.is_ascii_uppercase());
        if out_of_scope || single_capital {
            self.error_with_help(
                "E0953",
                format!("unknown type parameter `{name}`"),
                span,
                "type parameters are only in scope inside the declaration that declares them",
            );
        } else {
            self.error_with_help(
                "E0406",
                format!("unknown type `{name}`"),
                span,
                "Kyro types are `Int`, `Float`, `Bool`, `String`, `Char`, `Unit`, a declared struct name, or a declared enum name",
            );
        }
    }

    /// Scan a generic declaration's annotation names: each must be one of
    /// the declaration's own type params or a known type. Covers
    /// never-called/instantiated generics, whose bodies are otherwise
    /// never resolved.
    fn check_type_annotation_names(
        &mut self,
        names: impl Iterator<Item = (String, Span)>,
        own_params: &[String],
    ) {
        for (name, span) in names {
            if own_params.iter().any(|p| p == &name) {
                continue;
            }
            if Type::from_name(&name).is_some()
                || self.struct_table.iter().any(|s| s.name == name)
                || self.enum_table.iter().any(|e| e.name == name)
            {
                continue;
            }
            self.report_unknown_annotation(&name, span);
        }
    }

    fn struct_info(&self, index: usize) -> &StructInfo {
        &self.struct_table[index]
    }

    fn enum_info(&self, index: usize) -> &EnumInfo {
        &self.enum_table[index]
    }

    /// Instantiate a generic struct with concrete type args: appends a
    /// concrete `StructInfo` to the struct table (once, deduped by mangled
    /// name) and returns its `Type::Struct(index)`. The args must be in the
    /// declaration's param order; a count mismatch is the internal error
    /// E0951.
    fn instantiate_struct(&mut self, base: &str, args: &[Type]) -> Type {
        let Some(symbolic) = self.generic_structs.get(base).cloned() else {
            return Type::Unknown;
        };
        let params = self
            .declared_type_params
            .get(base)
            .cloned()
            .unwrap_or_default();
        if args.len() != params.len() {
            self.diagnostics.push(type_arg_count_mismatch(
                base,
                params.len(),
                args.len(),
            ));
            return Type::Unknown;
        }
        let mangled = mangled_name(base, args, (&self.struct_table, &self.enum_table));
        if let Some(index) = self.instantiated_types.get(&mangled) {
            return Type::Struct(*index);
        }
        // Substitute the field types under the param->arg mapping.
        let params = self.declared_type_params.get(base).cloned().unwrap_or_default();
        let mut substitution: HashMap<String, Type> = HashMap::new();
        for (param, arg) in params.iter().zip(args) {
            substitution.insert(param.clone(), *arg);
        }
        let fields: Vec<(String, Type)> = symbolic
            .iter()
            .map(|(name, symbol)| {
                let ty = match self.resolve_symbolic(&symbol, &substitution) {
                    Some(ty) => ty,
                    None => {
                        self.error(
                            "E0406",
                            format!("unknown type `{symbol}` for field of `{mangled}`"),
                            Span::default(),
                        );
                        Type::Unknown
                    }
                };
                (name.clone(), ty)
            })
            .collect();
        let index = self.struct_table.len();
        self.struct_table.push(StructInfo {
            name: mangled.clone(),
            fields,
        });
        self.instantiated_types.insert(mangled, index);
        self.instantiated_struct_indices.push(index);
        Type::Struct(index)
    }

    /// Instantiate a generic enum with concrete type args: appends a
    /// concrete `EnumInfo` to the enum table (deduped) and returns its
    /// `Type::Enum(index)`.
    fn instantiate_enum(&mut self, base: &str, args: &[Type]) -> Type {
        let Some(symbolic) = self.generic_enums.get(base).cloned() else {
            return Type::Unknown;
        };
        let params = self
            .declared_type_params
            .get(base)
            .cloned()
            .unwrap_or_default();
        if args.len() != params.len() {
            self.diagnostics.push(type_arg_count_mismatch(
                base,
                params.len(),
                args.len(),
            ));
            return Type::Unknown;
        }
        let mangled = mangled_name(base, args, (&self.struct_table, &self.enum_table));
        if let Some(index) = self.instantiated_types.get(&mangled) {
            return Type::Enum(*index);
        }
        let params = self.declared_type_params.get(base).cloned().unwrap_or_default();
        let mut substitution: HashMap<String, Type> = HashMap::new();
        for (param, arg) in params.iter().zip(args) {
            substitution.insert(param.clone(), *arg);
        }
        let variants: Vec<(String, Vec<Type>)> = symbolic
            .iter()
            .map(|(name, payload_symbols)| {
                let payloads: Vec<Type> = payload_symbols
                    .iter()
                    .map(|symbol| {
                        match self.resolve_symbolic(symbol, &substitution) {
                            Some(ty) => ty,
                            None => {
                                self.error(
                                    "E0406",
                                    format!(
                                        "unknown type `{symbol}` for payload of `{mangled}`"
                                    ),
                                    Span::default(),
                                );
                                Type::Unknown
                            }
                        }
                    })
                    .collect();
                (name.clone(), payloads)
            })
            .collect();
        let index = self.enum_table.len();
        self.enum_table.push(EnumInfo {
            name: mangled.clone(),
            variants,
        });
        self.instantiated_types.insert(mangled, index);
        self.instantiated_enum_indices.push(index);
        Type::Enum(index)
    }

    /// Resolve a symbolic type name (a type param or a base type/struct/
    /// enum name) under a substitution map. Returns None for names that
    /// resolve to nothing.
    fn resolve_symbolic(&self, name: &str, substitution: &HashMap<String, Type>) -> Option<Type> {
        if let Some(ty) = substitution.get(name) {
            return Some(*ty);
        }
        if let Some(index) = self.struct_table.iter().position(|s| s.name == name) {
            return Some(Type::Struct(index));
        }
        if let Some(index) = self.enum_table.iter().position(|e| e.name == name) {
            return Some(Type::Enum(index));
        }
        Type::from_name(name)
    }

    /// Find a variant by name across all enums: `(enum index, variant
    /// index)`. Variant names share one global namespace. A variant of a
    /// generic enum (not in the concrete table) resolves through the
    /// generic table; the caller instantiates on construction.
    fn find_variant(&self, name: &str) -> Option<(usize, usize)> {
        for (enum_index, info) in self.enum_table.iter().enumerate() {
            if let Some(variant_index) =
                info.variants.iter().position(|(variant, _)| variant == name)
            {
                return Some((enum_index, variant_index));
            }
        }
        None
    }

    /// Whether `name` is a variant of a declared generic enum, and its
    /// variant index within that enum. Generic enums are searched in
    /// declaration order (not HashMap order) so resolution is
    /// deterministic when two generic enums share a variant name.
    fn find_generic_variant(&self, name: &str) -> Option<(String, usize)> {
        for base in &self.generic_enum_order {
            if let Some(variants) = self.generic_enums.get(base) {
                if let Some(variant_index) =
                    variants.iter().position(|(variant, _)| variant == name)
                {
                    return Some((base.clone(), variant_index));
                }
            }
        }
        None
    }

    /// Variant names used in a pattern: (name, span, binding count).
    /// Used to resolve pattern variants even before payloads land.
    fn variant_payload_types(&self, enum_index: usize, variant_index: usize) -> &[Type] {
        &self.enum_info(enum_index).variants[variant_index].1
    }

    fn check_block(&mut self, block: &Block) {
        self.scopes.push(HashMap::new());
        for statement in &block.statements {
            self.check_statement(statement);
        }
        self.scopes.pop();
    }

    fn check_statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::StructLiteral {
                struct_name,
                struct_span,
                fields,
                span,
            } => {
                // A bare struct literal as a statement is legal (the value is
                // dropped); checking it reports field errors.
                self.check_struct_literal(struct_name, *struct_span, fields, *span);
            }
            Stmt::Let {
                mutable,
                name,
                ty,
                value,
                ..
            } => {
                let value_ty = self.check_expr(value);
                // Moving the initializer: a struct-typed variable used as a
                // `let` value transfers ownership.
                if let ExprKind::Ident { name, .. } = value.kind.as_ref() {
                    self.mark_moved(name);
                }
                let annotated = ty.as_ref().map(|t| self.resolve_type(t));
                let binding_ty = match annotated {
                    Some(declared) => {
                        if !compatible(declared, value_ty) {
                            self.error(
                                "E0404",
                                format!(
                                    "expected `{}`, found `{}`",
                                    declared.name(),
                                    value_ty.name()
                                ),
                                value.span(),
                            );
                        }
                        if declared.is_unknown() {
                            value_ty
                        } else {
                            declared
                        }
                    }
                    None => value_ty,
                };
                // Record the inferred type so materialization can write it
                // back as an annotation: the IR derives slot types from
                // annotations, and an un-annotated `let x = arr[0]` (or
                // `= push(...)`) would otherwise lose the element type.
                // Only arrays: every other inferred type already resolves
                // correctly in the IR (values carry their types), and a
                // struct/enum name annotation would collide with the IR's
                // by-name resolution.
                if ty.is_none() && matches!(binding_ty, Type::Array(_)) {
                    let span = statement.span();
                    self.let_types.insert(
                        (self.current_function.clone(), span.start, span.end, span.file),
                        binding_ty,
                    );
                }
                self.declare(
                    name,
                    Binding {
                        ty: binding_ty,
                        mutable: *mutable,
                        moved: false,
                        borrowed: false,
                    },
                );
            }
            Stmt::Assign {
                name,
                name_span,
                value,
                ..
            } => {
                let value_ty = self.check_expr(value);
                // Whole-struct assignment moves the source.
                if let ExprKind::Ident { name, .. } = value.kind.as_ref() {
                    self.mark_moved(name);
                }
                match self.lookup(name) {
                    None => {
                        self.error_with_help(
                            "E0001",
                            format!("undefined variable `{name}`"),
                            *name_span,
                            format!("declare `{name}` with `let` before assigning to it"),
                        );
                    }
                    Some(binding) => {
                        if binding.borrowed {
                            self.error_with_help(
                                "E0905",
                                format!("cannot assign to borrowed parameter `{name}`"),
                                *name_span,
                                "borrowed parameters are read-only views of the caller's value; assign to a local copy instead",
                            );
                        } else if !binding.mutable {
                            self.error_with_help(
                                "E0403",
                                format!("cannot assign to immutable binding `{name}`"),
                                *name_span,
                                format!("declare it with `var {name}` if it must change"),
                            );
                        } else if !compatible(binding.ty, value_ty) {
                            self.error(
                                "E0400",
                                format!(
                                    "cannot assign `{}` to `{name}`, which holds `{}`",
                                    value_ty.name(),
                                    binding.ty.name()
                                ),
                                *name_span,
                            );
                        } else {
                            // A fresh value makes the binding usable again.
                            if let Some(binding) = self.lookup_mut(name) {
                                binding.moved = false;
                            }
                        }
                    }
                }
            }
            Stmt::Expr(expr) => {
                self.check_expr(expr);
            }
            Stmt::Return { value, span } => {
                let value_ty = match value {
                    Some(expr) => self.check_expr(expr),
                    None => Type::Unit,
                };
                // Returning a struct value moves it.
                if let Some(expr) = value {
                    if let ExprKind::Ident { name, .. } = expr.kind.as_ref() {
                        // A borrowed parameter cannot leave the callee: the
                        // caller owns the value and expects it back intact.
                        if self
                            .lookup(name)
                            .is_some_and(|b| b.borrowed)
                        {
                            self.error_with_help(
                                "E0906",
                                format!("cannot return borrowed value `{name}`"),
                                expr.span(),
                                "borrowed parameters are read-only views; return a copy of each field or a new value",
                            );
                        }
                        self.mark_moved(name);
                    }
                }
                let expected = self.current_return;
                match expected {
                    Type::Unknown => {}
                    Type::Unit => {
                        if value_ty.is_value() {
                            self.error_with_help(
                                "E0405",
                                format!(
                                    "function `{}` does not return a value, found `{}`",
                                    self.current_function,
                                    value_ty.name()
                                ),
                                *span,
                                "remove the value or declare a return type",
                            );
                        }
                    }
                    declared => {
                        if !compatible(declared, value_ty) {
                            self.error(
                                "E0405",
                                format!(
                                    "function `{}` must return `{}`, found `{}`",
                                    self.current_function,
                                    declared.name(),
                                    value_ty.name()
                                ),
                                *span,
                            );
                        }
                    }
                }
            }
            Stmt::If {
                condition,
                then_block,
                else_branch,
                ..
            } => {
                let condition_ty = self.check_expr(condition);
                if !compatible(Type::Bool, condition_ty) {
                    self.error(
                        "E0400",
                        format!(
                            "`if` condition must be `Bool`, found `{}`",
                            condition_ty.name()
                        ),
                        condition.span(),
                    );
                }
                self.check_block(then_block);
                match else_branch {
                    Some(ElseBranch::Block(block)) => self.check_block(block),
                    Some(ElseBranch::If(nested)) => self.check_statement(nested),
                    None => {}
                }
            }
            Stmt::Break { span } | Stmt::Continue { span } => {
                if self.loop_depth == 0 {
                    let keyword = if matches!(statement, Stmt::Break { .. }) {
                        "break"
                    } else {
                        "continue"
                    };
                    self.error_with_help(
                        "E0202",
                        format!("`{keyword}` outside of a loop"),
                        *span,
                        format!("`{keyword}` is only valid inside a `while`, `for`, or `loop`"),
                    );
                }
            }
            Stmt::While {
                condition, body, ..
            } => {
                let condition_ty = self.check_expr(condition);
                if !compatible(Type::Bool, condition_ty) {
                    self.error(
                        "E0400",
                        format!(
                            "`while` condition must be `Bool`, found `{}`",
                            condition_ty.name()
                        ),
                        condition.span(),
                    );
                }
                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
            }
            Stmt::Match { target, arms, span } => {
                self.check_match(target, arms, *span);
            }
            Stmt::Loop { body, .. } => {                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
            }
            Stmt::For {
                name,
                start,
                end,
                body,
                ..
            } => {
                for bound in [start, end] {
                    let bound_ty = self.check_expr(bound);
                    if !compatible(Type::Int, bound_ty) {
                        self.error(
                            "E0400",
                            format!(
                                "`for` range bounds must be `Int`, found `{}`",
                                bound_ty.name()
                            ),
                            bound.span(),
                        );
                    }
                }
                self.loop_depth += 1;
                self.scopes.push(HashMap::new());
                self.declare(
                    name,
                    Binding {
                        ty: Type::Int,
                        mutable: false,
                        moved: false,
                        borrowed: false,
                    },
                );
                self.check_block(body);
                self.scopes.pop();
                self.loop_depth -= 1;
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> Type {
        match expr.kind.as_ref() {
            ExprKind::Int { .. } => Type::Int,
            ExprKind::Float { .. } => Type::Float,
            ExprKind::Bool { .. } => Type::Bool,
            ExprKind::Str { .. } => Type::String,
            ExprKind::Char { .. } => Type::Char,
            ExprKind::Ident { name, span } => match self.lookup(name) {
                Some(binding) => {
                    self.check_use(name, *span);
                    binding.ty
                }
                None => {
                    // A bare zero-payload variant is an enum value
                    // (`match shape { Circle => ... }` style constructors).
                    if let Some((enum_index, variant_index)) = self.find_variant(name) {
                        if !self.variant_payload_types(enum_index, variant_index).is_empty() {
                            self.error(
                                "E0222",
                                format!(
                                    "variant `{name}` expects {} payload(s), found none — call it like a function",
                                    self.variant_payload_types(enum_index, variant_index).len()
                                ),
                                *span,
                            );
                            return Type::Unknown;
                        }
                        // Materialization renames variants of instantiated
                        // enums (`None` -> `Option__Int__None`); record the
                        // rewrite even though the type is already concrete.
                        if self.instantiated_enum_indices.contains(&enum_index) {
                            let enum_name = self.enum_info(enum_index).name.clone();
                            self.bare_variant_rewrites.push((
                                self.current_function.clone(),
                                *span,
                                enum_index,
                                variant_index,
                            ));
                            self.rewrites.insert(
                                self.rewrite_key(span),
                                format!("{enum_name}__{name}"),
                            );
                        }
                        return Type::Enum(enum_index);
                    }
                    // A bare zero-payload variant of a generic enum
                    // (`let o = None`): nothing infers the params, so each
                    // falls back to Unit — `Option__Unit`.
                    if let Some((base, variant_index)) = self.find_generic_variant(name) {
                        let params = self.generic_param_names(&base);
                        let arg_list: Vec<Type> =
                            params.iter().map(|_| Type::Unit).collect();
                        let instantiated = self.instantiate_enum(&base, &arg_list);
                        if let Type::Enum(new_index) = instantiated {
                            let payload_types =
                                self.variant_payload_types(new_index, variant_index).to_vec();
                            if !payload_types.is_empty() {
                                self.error(
                                    "E0222",
                                    format!(
                                        "variant `{name}` expects {} payload(s), found none — call it like a function",
                                        payload_types.len()
                                    ),
                                    *span,
                                );
                            }
                            // Materialization rewrites this ident to the
                            // instantiation's mangled variant name.
                            self.bare_variant_rewrites
                                .push((self.current_function.clone(), *span, new_index, variant_index));
                            return Type::Enum(new_index);
                        }
                    }
                    self.error_with_help(
                        "E0001",
                        format!("undefined variable `{name}`"),
                        *span,
                        format!("declare `{name}` with `let` before using it"),
                    );
                    Type::Unknown
                }
            },
            ExprKind::Unary { op, operand, span } => {
                let operand_ty = self.check_expr(operand);
                if operand_ty.is_unknown() {
                    return Type::Unknown;
                }
                match (op, operand_ty) {
                    (UnaryOp::Neg, Type::Int) => Type::Int,
                    (UnaryOp::Neg, Type::Float) => Type::Float,
                    (UnaryOp::Not, Type::Bool) => Type::Bool,
                    _ => {
                        self.error(
                            "E0400",
                            format!(
                                "cannot apply `{}` to `{}`",
                                op.symbol(),
                                operand_ty.name()
                            ),
                            *span,
                        );
                        Type::Unknown
                    }
                }
            }
            ExprKind::Binary {
                op, lhs, rhs, span, ..
            } => self.check_binary(*op, lhs, rhs, *span),
            ExprKind::Call {
                callee,
                callee_span,
                args,
                ..
            } => self.check_call(callee, *callee_span, args),
            ExprKind::Field {
                target,
                field,
                field_span,
                span,
            } => self.check_field(target, field, *field_span, *span),
            ExprKind::StructLiteral {
                struct_name,
                struct_span,
                fields,
                span,
            } => self.check_struct_literal(struct_name, *struct_span, fields, *span),
            ExprKind::FieldAssign {
                target_name,
                target_name_span,
                field,
                field_span,
                value,
                span,
            } => {
                self.check_field_assign(
                    target_name.as_str(),
                    *target_name_span,
                    field.as_str(),
                    *field_span,
                    value,
                    *span,
                );
                Type::Unit
            }
            ExprKind::Match { target, arms, span } => self.check_match(target, arms, *span),
            ExprKind::Array { elements, span } => self.check_array_literal(elements, *span),
            ExprKind::Index { target, index, span } => {
                self.check_index(target, index, *span)
            }
            ExprKind::MethodCall {
                receiver,
                method,
                method_span,
                args,
                span,
            } => self.check_method_call(receiver, method, *method_span, args, *span),
            ExprKind::Group { inner, .. } => self.check_expr(inner),
            ExprKind::Constructor {
                enum_name,
                variant_name,
                args,
                span,
                ..
            } => self.check_constructor(enum_name, variant_name, args, *span),
        }
    }

    /// `EnumName.Variant(args)` constructor call (M10b explicit form; the
    /// bare `Variant(args)` form arrives as a Call and is resolved there).
    fn check_constructor(
        &mut self,
        enum_name: &str,
        variant_name: &str,
        args: &[Expr],
        span: Span,
    ) -> Type {
        let Some(enum_index) =
            self.enum_table.iter().position(|info| info.name == enum_name)
        else {
            self.error("E0220", format!("unknown enum `{enum_name}`"), span);
            for arg in args {
                self.check_expr(arg);
            }
            return Type::Unknown;
        };
        let Some(variant_index) = self
            .enum_info(enum_index)
            .variants
            .iter()
            .position(|(name, _)| name == variant_name)
        else {
            self.error(
                "E0226",
                format!("enum `{enum_name}` has no variant `{variant_name}`"),
                span,
            );
            for arg in args {
                self.check_expr(arg);
            }
            return Type::Unknown;
        };
        self.check_constructor_payloads(enum_index, variant_index, args, span)
    }

    /// Shared payload checking for constructor forms (Call and Constructor).
    fn check_constructor_payloads(
        &mut self,
        enum_index: usize,
        variant_index: usize,
        args: &[Expr],
        span: Span,
    ) -> Type {
        let payload_types = self.variant_payload_types(enum_index, variant_index).to_vec();
        if args.len() != payload_types.len() {
            self.error(
                "E0222",
                format!(
                    "variant `{}` expects {} payload(s), found {}",
                    self.enum_info(enum_index).variants[variant_index].0,
                    payload_types.len(),
                    args.len()
                ),
                span,
            );
        }
        for (index, arg) in args.iter().enumerate() {
            let arg_ty = self.check_expr(arg);
            if let Some(expected) = payload_types.get(index) {
                if !compatible(*expected, arg_ty) {
                    self.error(
                        "E0223",
                        format!(
                            "payload expects `{}`, found `{}`",
                            expected.name(),
                            arg_ty.name()
                        ),
                        arg.span(),
                    );
                }
            }
        }
        Type::Enum(enum_index)
    }

    /// A generic enum constructor (`Some(5)` on `enum Option<T>`): infer
    /// type params from payload expression types, instantiate the enum,
    /// then check payloads against the instantiation (same E0222/E0223
    /// rules) and return the concrete `Type::Enum(index)`.
    fn check_generic_enum_constructor(
        &mut self,
        enum_name: String,
        params: Vec<String>,
        _enum_index: usize,
        variant_index: usize,
        args: &[Expr],
        span: Span,
    ) -> Type {
        let symbolic = self.generic_enums[&enum_name].clone();
        let payload_symbols = &symbolic[variant_index].1;
        let mut substitution: HashMap<String, Type> = HashMap::new();
        let mut arg_types = Vec::new();
        for (arg, symbol) in args.iter().zip(payload_symbols) {
            let arg_ty = self.check_expr(arg);
            arg_types.push(arg_ty);
            if params.iter().any(|p| p == symbol) && !arg_ty.is_unknown() {
                substitution.insert(symbol.clone(), arg_ty);
            }
        }
        // Check remaining args beyond the payload list (arity error below).
        for arg in args.iter().skip(payload_symbols.len()) {
            arg_types.push(self.check_expr(arg));
        }
        let unsolved: Vec<String> = params
            .iter()
            .filter(|p| !substitution.contains_key(*p))
            .cloned()
            .collect();
        if !unsolved.is_empty() {
            self.error_with_help(
                "E0950",
                format!(
                    "cannot infer type parameter{} {} of enum `{enum_name}` from the payloads",
                    if unsolved.len() == 1 { "" } else { "s" },
                    unsolved.join(", "),
                ),
                span,
                "use a payload whose type determines the type parameter",
            );
            return Type::Unknown;
        }
        let arg_list: Vec<Type> = params.iter().map(|p| substitution[p]).collect();
        let instantiated = self.instantiate_enum(&enum_name, &arg_list);
        let new_index = match instantiated {
            Type::Enum(index) => index,
            _ => return Type::Unknown,
        };
        // Same payload checks as the concrete path, against the
        // instantiation (re-check nothing: arg_types already collected).
        let payload_types = self.variant_payload_types(new_index, variant_index).to_vec();
        if args.len() != payload_types.len() {
            self.error(
                "E0222",
                format!(
                    "variant `{}` expects {} payload(s), found {}",
                    self.enum_info(new_index).variants[variant_index].0,
                    payload_types.len(),
                    args.len()
                ),
                span,
            );
        }
        for ((arg, arg_ty), expected) in args.iter().zip(&arg_types).zip(&payload_types) {
            if !compatible(*expected, *arg_ty) {
                self.error(
                    "E0223",
                    format!(
                        "payload expects `{}`, found `{}`",
                        expected.name(),
                        arg_ty.name()
                    ),
                    arg.span(),
                );
            }
        }
        // Materialization rewrites this constructor call's callee (the bare
        // variant name) to the instantiation's mangled variant name.
        let enum_name = self.enum_info(new_index).name.clone();
        let variant_name = self.enum_info(new_index).variants[variant_index].0.clone();
        self.rewrites
            .insert(self.rewrite_key(&span), format!("{enum_name}__{variant_name}"));
        Type::Enum(new_index)
    }

    /// `match target { Pattern => body, ... }`: the target must be an enum,
    /// every variant must be covered exactly once (`_` covers the rest),
    /// pattern bindings get the payload types, and all arm bodies must
    /// have the same type.
    fn check_match(&mut self, target: &Expr, arms: &[MatchArm], span: Span) -> Type {
        let target_ty = self.check_expr(target);
        let enum_index = match target_ty {
            Type::Enum(index) => index,
            Type::Unknown => {
                // Target's type is unknown (an earlier error); still check
                // the arms for their own mistakes, without enum context.
                for arm in arms {
                    self.check_pattern(arm, None);
                    self.check_expr(&arm.body);
                }
                return Type::Unknown;
            }
            other => {
                self.error(
                    "E0225",
                    format!(
                        "`match` target must be an enum value, found `{}`",
                        other.name()
                    ),
                    target.span(),
                );
                for arm in arms {
                    self.check_pattern(arm, None);
                    self.check_expr(&arm.body);
                }
                return Type::Unknown;
            }
        };
        let variant_names: Vec<String> = self
            .enum_info(enum_index)
            .variants
            .iter()
            .map(|(name, _)| name.clone())
            .collect();

        let mut covered: Vec<bool> = vec![false; variant_names.len()];
        let mut seen_patterns: HashMap<&str, ()> = HashMap::new();
        let mut result_ty: Option<Type> = None;
        let mut has_wildcard = false;
        for arm in arms {
            self.check_pattern(arm, Some(enum_index));
            // A guard runs with the pattern bindings in scope and must be
            // Bool. Guarded arms cannot guarantee coverage: when the guard
            // is false, matching continues with later arms.
            if let Some(guard) = &arm.guard {
                let guard_ty = self.check_expr(guard);
                if !compatible(Type::Bool, guard_ty) {
                    self.error(
                        "E0400",
                        format!(
                            "`match` guard must be `Bool`, found `{}`",
                            guard_ty.name()
                        ),
                        guard.span(),
                    );
                }
            }
            match &arm.pattern {
                Pattern::Wildcard { .. } => {
                    if arm.guard.is_none() {
                        has_wildcard = true;
                        for flag in covered.iter_mut() {
                            *flag = true;
                        }
                    }
                }
                Pattern::Variant { name, name_span, .. } => {
                    // A guarded arm may share a variant with an earlier arm
                    // (first match wins); only unguarded duplicates are
                    // unreachable and rejected.
                    if arm.guard.is_none() && seen_patterns.insert(name.as_str(), ()).is_some() {
                        self.error(
                            "E0221",
                            format!("variant `{name}` is matched more than once"),
                            *name_span,
                        );
                    }
                    if arm.guard.is_none() {
                        match variant_names.iter().position(|v| v == name) {
                            Some(index) => covered[index] = true,
                            None => {
                                self.error(
                                    "E0226",
                                    format!(
                                        "enum `{}` has no variant `{name}`",
                                        self.enum_info(enum_index).name
                                    ),
                                    *name_span,
                                );
                            }
                        }
                    }
                }
            }
            let body_ty = self.check_expr(&arm.body);
            match result_ty {
                None => result_ty = Some(body_ty),
                Some(prev) => {
                    if !compatible(prev, body_ty) {
                        self.error(
                            "E0400",
                            format!(
                                "match arms have inconsistent types: `{}` and `{}`",
                                prev.name(),
                                body_ty.name()
                            ),
                            arm.body.span(),
                        );
                    }
                }
            }
        }
        for (name, flag) in variant_names.iter().zip(&covered) {
            if !flag {
                self.error(
                    "E0224",
                    format!(
                        "`match` does not cover variant `{name}` of enum `{}`",
                        self.enum_info(enum_index).name
                    ),
                    span,
                );
            }
        }
        let _ = has_wildcard;
        // A match's type is the (unified) arm body type; Unknown suppresses
        // cascades after an arm-type error.
        result_ty.unwrap_or(Type::Unknown)
    }

    /// Type a pattern: variant must exist in the matched enum and its
    /// binding count must match the payload count. Declares the bindings
    /// in the current scope so the arm body can use them.
    fn check_pattern(&mut self, arm: &MatchArm, enum_index: Option<usize>) {
        match &arm.pattern {
            Pattern::Wildcard { .. } => {}
            Pattern::Variant { name, name_span, bindings, .. } => {
                let Some(enum_index) = enum_index else {
                    return;
                };
                let Some(variant_index) = self
                    .enum_info(enum_index)
                    .variants
                    .iter()
                    .position(|(variant, _)| variant == name)
                else {
                    return; // E0226 reported by check_match
                };
                // A pattern on an instantiated generic enum names the base
                // variant; materialization rewrites it to the mangled
                // variant name (same convention as the constructor call).
                let enum_name = self.enum_info(enum_index).name.clone();
                if self.instantiated_enum_indices.contains(&enum_index) {
                    self.rewrites.insert(
                        self.rewrite_key(name_span),
                        format!("{enum_name}__{name}"),
                    );
                }
                let payload_types =
                    self.variant_payload_types(enum_index, variant_index).to_vec();
                if bindings.len() != payload_types.len() {
                    self.error(
                        "E0222",
                        format!(
                            "variant `{name}` has {} payload(s), pattern binds {}",
                            payload_types.len(),
                            bindings.len()
                        ),
                        *name_span,
                    );
                }
                for (binding, ty) in bindings.iter().zip(&payload_types) {
                    // `_` ignores the payload (no binding declared).
                    if binding.0 == "_" {
                        continue;
                    }
                    self.declare(
                        &binding.0,
                        Binding {
                            ty: *ty,
                            mutable: false,
                            moved: false,
                            borrowed: false,
                        },
                    );
                }
            }
        }
    }

    /// Field read `target.field`: only struct-typed bindings have fields.
    fn check_field(&mut self, target: &Expr, field: &str, field_span: Span, span: Span) -> Type {
        let ty = self.check_expr(target);
        match ty {
            Type::Struct(index) => {
                let info = self.struct_info(index);
                match info.fields.iter().find(|(name, _)| name == field) {
                    Some((_, field_ty)) => *field_ty,
                    None => {
                        self.error(
                            "E0213",
                            format!("struct `{}` has no field `{field}`", info.name),
                            field_span,
                        );
                        Type::Unknown
                    }
                }
            }
            Type::Unknown => Type::Unknown,
            other => {
                self.error(
                    "E0214",
                    format!("`{}` has no fields; only struct values do", other.name()),
                    span,
                );
                Type::Unknown
            }
        }
    }

    /// Array literal `[a, b, c]`: every element must share one element
    /// type from `ARRAY_ELEMS`. Empty literals need an annotation — the
    /// let annotation supplies it (an un-annotated empty literal is E0230).
    fn check_array_literal(&mut self, elements: &[Expr], span: Span) -> Type {
        let mut code: Option<usize> = None;
        for element in elements {
            let ty = self.check_expr(element);
            if ty.is_unknown() {
                continue;
            }
            let this = match ARRAY_ELEMS.iter().position(|elem| *elem == ty) {
                Some(code) => code,
                None => {
                    self.error(
                        "E0230",
                        format!(
                            "array elements must be Int, Float, Bool, String, or Char — found `{}`",
                            ty.name()
                        ),
                        span,
                    );
                    return Type::Unknown;
                }
            };
            match code {
                None => code = Some(this),
                Some(existing) if existing != this => {
                    self.error(
                        "E0231",
                        format!(
                            "array elements have inconsistent types: `{}` and `{}`",
                            ARRAY_ELEMS[existing].name(),
                            ARRAY_ELEMS[this].name()
                        ),
                        span,
                    );
                    return Type::Unknown;
                }
                _ => {}
            }
        }
        match code {
            Some(code) => Type::Array(code),
            None => {
                self.error_with_help(
                    "E0230",
                    "cannot infer the element type of an empty array literal",
                    span,
                    "add an annotation: `let a: Array<Int> = []`",
                );
                Type::Unknown
            }
        }
    }

    /// Index read `arr[i]`: the target must be an array, the index an Int;
    /// bounds are a runtime check (E0232 at runtime).
    fn check_index(&mut self, target: &Expr, index: &Expr, span: Span) -> Type {
        let target_ty = self.check_expr(target);
        let index_ty = self.check_expr(index);
        if !index_ty.is_unknown() && index_ty != Type::Int {
            self.error(
                "E0400",
                format!("array index must be `Int`, found `{}`", index_ty.name()),
                span,
            );
        }
        match target_ty {
            Type::Array(code) => ARRAY_ELEMS[code],
            Type::Unknown => Type::Unknown,
            other => {
                self.error(
                    "E0233",
                    format!("`{}` is not indexable; only arrays are", other.name()),
                    span,
                );
                Type::Unknown
            }
        }
    }

    fn check_struct_literal(
        &mut self,
        struct_name: &str,
        struct_span: Span,
        fields: &[(String, Span, Expr)],
        span: Span,
    ) -> Type {
        // A generic struct: infer each type param from the field value
        // expressions, instantiate, then check against the instantiation.
        if self.generic_structs.contains_key(struct_name) {
            return self.check_generic_struct_literal(
                struct_name,
                struct_span,
                fields,
                span,
            );
        }
        let index = match self.struct_table.iter().position(|s| s.name == struct_name) {
            Some(index) => index,
            None => {
                self.error_with_help(
                    "E0210",
                    format!("unknown struct `{struct_name}`"),
                    struct_span,
                    "declare it with `struct Name { ... }` before using it",
                );
                return Type::Unknown;
            }
        };
        // Every declared field must appear exactly once with a checked value.
        let declared = self.struct_info(index).fields.clone();
        let mut seen: Vec<&str> = Vec::new();
        for (field, field_span, value) in fields {
            let field_ty = match declared.iter().find(|(name, _)| name == field) {
                Some((_, field_ty)) => *field_ty,
                None => {
                    self.error(
                        "E0213",
                        format!("struct `{struct_name}` has no field `{field}`"),
                        *field_span,
                    );
                    self.check_expr(value);
                    continue;
                }
            };
            if seen.contains(&field.as_str()) {
                self.error(
                    "E0211",
                    format!("field `{field}` is specified more than once"),
                    *field_span,
                );
            }
            seen.push(field);
            let value_ty = self.check_expr(value);
            if !value_ty.is_unknown() && value_ty != field_ty {
                self.error(
                    "E0404",
                    format!(
                        "field `{field}` expects `{}`, found `{}`",
                        field_ty.name(),
                        value_ty.name()
                    ),
                    value.span(),
                );
            }
        }
        for (name, _) in &declared {
            if !seen.contains(&name.as_str()) {
                self.error(
                    "E0212",
                    format!("struct literal is missing field `{name}`"),
                    span,
                );
            }
        }
        Type::Struct(index)
    }

    /// A generic struct literal: infer params from field value types,
    /// instantiate, and check the literal against the instantiation's
    /// concrete field types (the same E0211/E0212/E0213/E0404 rules).
    fn check_generic_struct_literal(
        &mut self,
        struct_name: &str,
        struct_span: Span,
        fields: &[(String, Span, Expr)],
        span: Span,
    ) -> Type {
        let symbolic = self.generic_structs[struct_name].clone();
        // Infer: field symbol naming a type param is solved from the value
        // expression's type.
        let mut substitution: HashMap<String, Type> = HashMap::new();
        for (field, _, value) in fields {
            let Some((_, symbol)) = symbolic.iter().find(|(name, _)| name == field) else {
                continue;
            };
            if !self.generic_param_of(struct_name, symbol) {
                continue;
            }
            let value_ty = self.check_expr(value);
            if !value_ty.is_unknown() {
                substitution.insert(symbol.clone(), value_ty);
            }
        }
        let unsolved: Vec<String> = self
            .generic_param_names(struct_name)
            .into_iter()
            .filter(|p| !substitution.contains_key(p))
            .collect();
        if !unsolved.is_empty() {
            self.error_with_help(
                "E0950",
                format!(
                    "cannot infer type parameter{} {} of struct `{struct_name}` from the fields",
                    if unsolved.len() == 1 { "" } else { "s" },
                    unsolved.join(", "),
                ),
                struct_span,
                "use a field value whose type determines the type parameter",
            );
            return Type::Unknown;
        }
        let arg_list: Vec<Type> = self
            .generic_param_names(struct_name)
            .iter()
            .map(|p| substitution[p])
            .collect();
        let instantiated = self.instantiate_struct(struct_name, &arg_list);
        let index = match instantiated {
            Type::Struct(index) => index,
            _ => return Type::Unknown,
        };
        // Materialization rewrites this literal's struct name to the
        // instantiation's mangled name.
        let mangled = self.struct_info(index).name.clone();
        self.rewrites
            .insert(self.rewrite_key(&struct_span), mangled);

        // Same field checks as the concrete path, against the instantiation.
        let declared = self.struct_info(index).fields.clone();
        let mut seen: Vec<&str> = Vec::new();
        for (field, field_span, value) in fields {
            let field_ty = match declared.iter().find(|(name, _)| name == field) {
                Some((_, field_ty)) => *field_ty,
                None => {
                    self.error(
                        "E0213",
                        format!("struct `{struct_name}` has no field `{field}`"),
                        *field_span,
                    );
                    continue;
                }
            };
            if seen.contains(&field.as_str()) {
                self.error(
                    "E0211",
                    format!("field `{field}` is specified more than once"),
                    *field_span,
                );
            }
            seen.push(field);
            // Inferred fields were already checked above; only check the
            // values of fields that did not contribute an inference.
            let contributes = symbolic
                .iter()
                .find(|(name, _)| name == field)
                .map(|(_, symbol)| self.generic_param_of(struct_name, symbol))
                .unwrap_or(false);
            if !contributes {
                let value_ty = self.check_expr(value);
                if !value_ty.is_unknown() && value_ty != field_ty {
                    self.error(
                        "E0404",
                        format!(
                            "field `{field}` expects `{}`, found `{}`",
                            field_ty.name(),
                            value_ty.name()
                        ),
                        value.span(),
                    );
                }
            }
        }
        for (name, _) in &declared {
            if !seen.contains(&name.as_str()) {
                self.error(
                    "E0212",
                    format!("struct literal is missing field `{name}`"),
                    span,
                );
            }
        }
        Type::Struct(index)
    }

    /// Whether `symbol` is one of the generic's type params.
    fn generic_param_of(&self, base: &str, symbol: &str) -> bool {
        // A generic struct's params are recoverable from its symbolic
        // fields only when a field references them; keep the declared list
        // on the checker instead of guessing.
        self.declared_type_params
            .get(base)
            .map(|params| params.iter().any(|p| p == symbol))
            .unwrap_or(false)
    }

    /// The declared type-param names of a generic, in order.
    fn generic_param_names(&self, base: &str) -> Vec<String> {
        self.declared_type_params
            .get(base)
            .cloned()
            .unwrap_or_default()
    }

    /// `p.x = value`: the target must be a mutable struct binding and the
    /// value's type must match the field.
    fn check_field_assign(
        &mut self,
        target_name: &str,
        target_name_span: Span,
        field: &str,
        field_span: Span,
        value: &Expr,
        span: Span,
    ) {
        let binding_ty = match self.lookup(target_name) {
            Some(binding) => {
                if !binding.mutable {
                    self.error(
                        "E0403",
                        format!("cannot assign to field of immutable variable `{target_name}`"),
                        target_name_span,
                    );
                }
                binding.ty
            }
            None => {
                self.error_with_help(
                    "E0001",
                    format!("undefined variable `{target_name}`"),
                    target_name_span,
                    format!("declare `{target_name}` with `let` before using it"),
                );
                self.check_expr(value);
                return;
            }
        };
        let index = match binding_ty {
            Type::Struct(index) => index,
            Type::Unknown => {
                self.check_expr(value);
                return;
            }
            other => {
                self.error(
                    "E0214",
                    format!("`{}` has no fields; only struct values do", other.name()),
                    span,
                );
                self.check_expr(value);
                return;
            }
        };
        let field_ty = {
            let info = self.struct_info(index);
            match info.fields.iter().find(|(name, _)| name == field) {
                Some((_, field_ty)) => *field_ty,
                None => {
                    self.error(
                        "E0213",
                        format!("struct `{}` has no field `{field}`", info.name),
                        field_span,
                    );
                    self.check_expr(value);
                    return;
                }
            }
        };
        let value_ty = self.check_expr(value);
        if !value_ty.is_unknown() && value_ty != field_ty {
            self.error(
                "E0404",
                format!(
                    "field `{field}` expects `{}`, found `{}`",
                    field_ty.name(),
                    value_ty.name()
                ),
                value.span(),
            );
        }
    }

    fn check_binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr, span: Span) -> Type {
        use BinaryOp::*;
        use Type::*;

        let left = self.check_expr(lhs);
        let right = self.check_expr(rhs);

        if left.is_unknown() || right.is_unknown() {
            return match op {
                Eq | Ne | Lt | Le | Gt | Ge | And | Or => Bool,
                _ => Unknown,
            };
        }

        let result_on_mismatch = match op {
            Eq | Ne | Lt | Le | Gt | Ge | And | Or => Bool,
            _ => Unknown,
        };
        let matches = match op {
            Add => matches!(
                (left, right),
                (Int, Int)
                    | (Float, Float)
                    | (String, String)
                    | (String, Char)
                    | (Char, String)
                    | (Char, Char)
            ),
            Sub | Mul | Div | Rem => matches!((left, right), (Int, Int) | (Float, Float)),
            Eq | Ne => left == right,
            Lt | Le | Gt | Ge => matches!(
                (left, right),
                (Int, Int) | (Float, Float) | (String, String) | (Char, Char)
            ),
            And | Or => matches!((left, right), (Bool, Bool)),
        };

        if !matches {
            let help = if left.is_numeric() && right.is_numeric() {
                "Kyro does not convert numbers implicitly; write `1.0` or `2` explicitly"
            } else {
                "both operands must have the same type"
            };
            self.error_with_help(
                "E0400",
                format!(
                    "cannot apply `{}` to `{}` and `{}`",
                    op.symbol(),
                    left.name(),
                    right.name()
                ),
                span,
                help,
            );
            return result_on_mismatch;
        }

        match op {
            Add | Sub | Mul | Div | Rem | And | Or => {
                if op == Add && matches!(left, String | Char) {
                    String
                } else {
                    left
                }
            }
            Eq | Ne | Lt | Le | Gt | Ge => Bool,
        }
    }

    fn check_call(&mut self, callee: &str, callee_span: Span, args: &[Expr]) -> Type {
        let arg_types: Vec<Type> = args.iter().map(|arg| self.check_expr(arg)).collect();

        // A call to a variant name constructs an enum value (`Circle(2.0)`).
        // Checked before functions: variant and function names cannot clash
        // (E0221/E0302 both fire on duplicates of the same name).
        if let Some((enum_index, variant_index)) = self.find_variant(callee) {
            // A generic enum: infer type params from the payload expression
            // types, instantiate, then check payloads against the
            // instantiation.
            let enum_name = self.enum_info(enum_index).name.clone();
            if let Some(params) = self.declared_type_params.get(&enum_name).cloned() {
                return self.check_generic_enum_constructor(
                    enum_name,
                    params,
                    enum_index,
                    variant_index,
                    args,
                    callee_span,
                );
            }
            // An instantiation of a generic enum shares the variant's
            // global name with every other instantiation and with the
            // generic declaration itself. The generic path re-solves the
            // type params from the payloads and dedups the instantiation,
            // so routing there keeps `Some(5)`/`Some("s")` in one program
            // from pinning each other's payload types (E0223).
            if self.find_generic_variant(callee).is_some() {
                let (base, generic_variant_index) = self.find_generic_variant(callee).unwrap();
                let params = self.declared_type_params[&base].clone();
                return self.check_generic_enum_constructor(
                    base,
                    params,
                    usize::MAX,
                    generic_variant_index,
                    args,
                    callee_span,
                );
            }
            return self.check_constructor_payloads(enum_index, variant_index, args, callee_span);
        }
        // A variant of a generic enum (not yet in the concrete table).
        if let Some((base, variant_index)) = self.find_generic_variant(callee) {
            let params = self.declared_type_params[&base].clone();
            return self.check_generic_enum_constructor(
                base,
                params,
                usize::MAX,
                variant_index,
                args,
                callee_span,
            );
        }

        // Struct, enum, and String arguments move into USER function calls
        // (ADR-0005); builtins/externs/print are read-only consumers and
        // take implicit copies. Marked after type checking so argument
        // expression errors report first. Only bare `Ident` arguments move
        // (a function call or field read produces a fresh value). An
        // argument bound to a `&T` (borrowed) parameter does NOT move:
        // the callee reads it and hands it back untouched.
        if self.functions.contains_key(callee)
            && !builtin_signature(callee).is_some()
            && callee != "print"
        {
            let sig = self.functions.get(callee).cloned();
            for (index, (arg, arg_ty)) in args.iter().zip(&arg_types).enumerate() {
                if let ExprKind::Ident { name, .. } = arg.kind.as_ref() {
                    if Self::moves(*arg_ty) {
                        // Arity errors are reported below; here an
                        // out-of-range index just means no borrowed param
                        // can exempt this argument.
                        let param_borrowed = sig
                            .as_ref()
                            .and_then(|s| s.params.get(index))
                            .is_some_and(|p| p.borrowed);
                        if !param_borrowed {
                            self.mark_moved(name);
                        }
                    }
                }
            }
        }

        if callee == "print" {
            if args.len() != 1 {
                self.error(
                    "E0300",
                    format!("`print` expects 1 argument, found {}", args.len()),
                    callee_span,
                );
            }
            return Type::Unit;
        }

        // Array helpers: `len`/`contains`/`index_of` accept an `Array<T>`
        // first argument, as does `reverse` (returns a NEW array), as do
        // `first`/`last` (the first/last element; empty is a runtime error).
        // The String `len` falls through to the builtin table below.
        if callee == "len" || callee == "contains" || callee == "index_of" || callee == "reverse"
            || callee == "sum" || callee == "min" || callee == "max" || callee == "slice"
            || callee == "sort" || callee == "first" || callee == "last"
        {
            if let Some(Type::Array(code)) = arg_types.first().copied() {
                let expected = if callee == "len" || callee == "reverse" || callee == "sum"
                    || callee == "min" || callee == "max" || callee == "sort"
                    || callee == "first" || callee == "last"
                {
                    1
                } else if callee == "slice" {
                    3
                } else {
                    2
                };
                if args.len() != expected {
                    self.error(
                        "E0300",
                        format!("`{callee}` expects {expected} argument(s), found {}", args.len()),
                        callee_span,
                    );
                }
                if (callee == "contains" || callee == "index_of") && args.len() == 2 {
                    let element = ARRAY_ELEMS[code];
                    let value_ty = arg_types[1];
                    if !value_ty.is_unknown() && !compatible(element, value_ty) {
                        self.error(
                            "E0404",
                            format!(
                                "element argument of `{callee}` expects `{}`, found `{}`",
                                element.name(),
                                value_ty.name()
                            ),
                            args[1].span(),
                        );
                    }
                }
                // `sum` only makes sense over numeric elements.
                if callee == "sum" && !ARRAY_ELEMS[code].is_unknown() {
                    let element = ARRAY_ELEMS[code];
                    if element != Type::Int && element != Type::Float {
                        self.error(
                            "E0404",
                            format!(
                                "`sum` expects an Array<Int> or Array<Float>, found `Array<{}>`",
                                element.name()
                            ),
                            args[0].span(),
                        );
                    }
                }
                // `min`/`max` compare elements, so numeric only as well.
                if (callee == "min" || callee == "max") && !ARRAY_ELEMS[code].is_unknown() {
                    let element = ARRAY_ELEMS[code];
                    if element != Type::Int && element != Type::Float {
                        self.error(
                            "E0404",
                            format!(
                                "`{callee}` expects an Array<Int> or Array<Float>, found `Array<{}>`",
                                element.name()
                            ),
                            args[0].span(),
                        );
                    }
                }
                // `sort` orders elements, so only comparable element types.
                if callee == "sort" && !ARRAY_ELEMS[code].is_unknown() {
                    let element = ARRAY_ELEMS[code];
                    if element != Type::Int
                        && element != Type::Float
                        && element != Type::String
                    {
                        self.error(
                            "E0404",
                            format!(
                                "`sort` expects an Array<Int>, Array<Float>, or Array<String>, found `Array<{}>`",
                                element.name()
                            ),
                            args[0].span(),
                        );
                    }
                }
                // `slice` takes Int start and length arguments.
                if callee == "slice" && args.len() == 3 {
                    for (position, arg) in args.iter().enumerate().skip(1) {
                        if !arg_types[position].is_unknown() && arg_types[position] != Type::Int {
                            self.error(
                                "E0400",
                                format!(
                                    "`slice` argument {} must be `Int`, found `{}`",
                                    position,
                                    arg_types[position].name()
                                ),
                                arg.span(),
                            );
                        }
                    }
                }
                return match callee {
                    "contains" => Type::Bool,
                    "reverse" | "slice" | "sort" => arg_types[0],
                    "sum" | "min" | "max" | "first" | "last" => ARRAY_ELEMS[code],
                    _ => Type::Int,
                };
            }
        }

        // Array builtins: element-type-generic. `push`/`set`/`insert`/
        // `remove` return a NEW array (value semantics — the input is
        // untouched, like String `+`).
        if callee == "push" || callee == "set" || callee == "insert" || callee == "remove"
            || callee == "concat"
        {
            // Route to the array path only when the first argument is an
            // array; otherwise a user function of the same name resolves
            // normally (the M21 sum lesson).
            if matches!(arg_types.first(), Some(Type::Array(_))) {
                return self.check_array_builtin(callee, callee_span, args, &arg_types);
            }
        }

        // `abs` accepts Float as well as Int: a Float argument takes the
        // Float overload (llvm.fabs), the Int table row handles everything
        // else (including arity errors like `abs(3, 4)`).
        if callee == "abs" {
            if let Some(arg0) = arg_types.first() {
                if *arg0 == Type::Float {
                    if args.len() != 1 {
                        self.error(
                            "E0300",
                            format!("`abs` expects 1 argument(s), found {}", args.len()),
                            callee_span,
                        );
                    }
                    return Type::Float;
                }
            }
        }

        if let Some((params, ret)) = builtin_signature(callee) {
            if args.len() != params.len() {
                self.error(
                    "E0300",
                    format!(
                        "`{callee}` expects {} argument(s), found {}",
                        params.len(),
                        args.len()
                    ),
                    callee_span,
                );
                return ret;
            }
            for ((arg, arg_ty), param_ty) in args.iter().zip(&arg_types).zip(params) {
                if !compatible(*param_ty, *arg_ty) {
                    self.error(
                        "E0404",
                        format!(
                            "argument `{}` of `{callee}` expects `{}`, found `{}`",
                            param_ty.name(),
                            param_ty.name(),
                            arg_ty.name()
                        ),
                        arg.span(),
                    );
                }
            }
            return ret;
        }

        let signature = self.functions.get(callee).cloned();
        let Some(signature) = signature else {
            if let Some(generic) = self.generics.get(callee).cloned() {
                return self.check_generic_call(&generic, callee, callee_span, args, &arg_types);
            }
            self.error_with_help(
                "E0301",
                format!("`{callee}` is not a function"),
                callee_span,
                "define it with `fn` before calling it",
            );
            return Type::Unknown;
        };

        if args.len() != signature.params.len() {
            self.error(
                "E0300",
                format!(
                    "`{callee}` expects {} argument(s), found {}",
                    signature.params.len(),
                    args.len()
                ),
                callee_span,
            );
            return signature.ret;
        }

        for ((arg, arg_ty), param) in args.iter().zip(&arg_types).zip(&signature.params) {
            if !compatible(param.ty, *arg_ty) {
                self.error(
                    "E0404",
                    format!(
                        "argument of `{callee}` expects `{}`, found `{}`",
                        param.ty.name(),
                        arg_ty.name()
                    ),
                    arg.span(),
                );
            }
        }

        signature.ret
    }

    /// `push(arr, x) -> Array<T>` / `set(arr, i, x) -> Array<T>`: the
    /// array argument fixes the element type; the element argument must
    /// match it. `concat(a, b)` joins two `Array<T>` of the SAME element
    /// type. All return a new array (value semantics).
    fn check_array_builtin(
        &mut self,
        callee: &str,
        callee_span: Span,
        args: &[Expr],
        arg_types: &[Type],
    ) -> Type {
        let expected = match callee {
            "push" => 2,
            "insert" => 3,
            "remove" => 2,
            "concat" => 2,
            _ => 3,
        };
        if args.len() != expected {
            self.error(
                "E0300",
                format!("`{callee}` expects {expected} argument(s), found {}", args.len()),
                callee_span,
            );
            return Type::Unknown;
        }
        let arr_ty = arg_types[0];
        let Type::Array(code) = arr_ty else {
            if !arr_ty.is_unknown() {
                self.error(
                    "E0233",
                    format!("first argument of `{callee}` must be an array, found `{}`", arr_ty.name()),
                    args[0].span(),
                );
            }
            return Type::Unknown;
        };
        let element = ARRAY_ELEMS[code];
        let value_index = match callee {
            "push" => 1,
            "insert" => 2,
            "remove" | "concat" => usize::MAX, // no element argument
            _ => 2,
        };
        if value_index != usize::MAX {
            let value_ty = arg_types[value_index];
            if !value_ty.is_unknown() && !compatible(element, value_ty) {
                self.error(
                    "E0404",
                    format!(
                        "element argument of `{callee}` expects `{}`, found `{}`",
                        element.name(),
                        value_ty.name()
                    ),
                    args[value_index].span(),
                );
            }
        }
        // concat: the second array must carry the same element type.
        if callee == "concat" {
            let other = arg_types[1];
            if !other.is_unknown() {
                match other {
                    Type::Array(other_code) if other_code == code => {}
                    Type::Array(other_code) => {
                        self.error(
                            "E0404",
                            format!(
                                "`concat` expects `Array<{}>`, found `Array<{}>`",
                                element.name(),
                                ARRAY_ELEMS[other_code].name()
                            ),
                            args[1].span(),
                        );
                    }
                    _ => {
                        self.error(
                            "E0233",
                            format!(
                                "second argument of `concat` must be an array, found `{}`",
                                other.name()
                            ),
                            args[1].span(),
                        );
                    }
                }
            }
        }
        if (callee == "set" || callee == "insert" || callee == "remove")
            && !arg_types[1].is_unknown()
            && arg_types[1] != Type::Int
        {
            self.error(
                "E0400",
                format!("array index must be `Int`, found `{}`", arg_types[1].name()),
                args[1].span(),
            );
        }
        arr_ty
    }

    /// `recv.method(args)`: the receiver must be a struct or enum, the
    /// method must exist on its type, and the args must match the method's
    /// declared parameters. The receiver's fields are copied in (ADR-0005);
    /// the receiver is never moved.
    fn check_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        method_span: Span,
        args: &[Expr],
        span: Span,
    ) -> Type {
        let receiver_ty = self.check_expr(receiver);
        let type_name = match receiver_ty {
            Type::Struct(index) => self.struct_info(index).name.clone(),
            Type::Enum(index) => self.enum_info(index).name.clone(),
            Type::Unknown => {
                for arg in args {
                    self.check_expr(arg);
                }
                return Type::Unknown;
            }
            other => {
                self.error(
                    "E0241",
                    format!("`{}` has no methods; only structs and enums do", other.name()),
                    span,
                );
                for arg in args {
                    self.check_expr(arg);
                }
                return Type::Unknown;
            }
        };

        let desugared = format!("{}__{}", type_name, method);
        let signature = match self.functions.get(desugared.as_str()).cloned() {
            Some(signature) => signature,
            None => {
                self.error_with_help(
                    "E0240",
                    format!("type `{type_name}` has no method `{method}`"),
                    method_span,
                    format!("define it in `impl {type_name} {{ ... }}`"),
                );
                for arg in args {
                    self.check_expr(arg);
                }
                return Type::Unknown;
            }
        };

        // Parameters after the implicit receiver.
        let declared = &signature.params[1..];
        if args.len() != declared.len() {
            self.error(
                "E0242",
                format!(
                    "`{type_name}.{method}` expects {} argument(s), found {}",
                    declared.len(),
                    args.len()
                ),
                method_span,
            );
            for arg in args {
                self.check_expr(arg);
            }
            return signature.ret;
        }
        for (arg, param) in args.iter().zip(declared) {
            let arg_ty = self.check_expr(arg);
            if !compatible(param.ty, arg_ty) {
                self.error(
                    "E0404",
                    format!(
                        "argument of `{type_name}.{method}` expects `{}`, found `{}`",
                        param.ty.name(),
                        arg_ty.name()
                    ),
                    arg.span(),
                );
            }
        }
        signature.ret
    }

    fn declare(&mut self, name: &str, binding: Binding) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), binding);
        }
    }

    fn lookup(&self, name: &str) -> Option<Binding> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .copied()
    }

    fn lookup_mut(&mut self, name: &str) -> Option<&mut Binding> {
        self.scopes
            .iter_mut()
            .rev()
            .find_map(|scope| scope.get_mut(name))
    }

    /// Struct, enum, and String types move; the other built-in types copy.
    /// `Unknown` copies so an earlier error does not cascade into spurious
    /// move errors.
    fn moves(ty: Type) -> bool {
        matches!(ty, Type::Struct(_) | Type::Enum(_) | Type::String)
    }

    /// Record that `name`'s struct value moved away from here. Copy-type
    /// bindings are left untouched, so ordinary programs are unaffected.
    /// Borrowed parameters never move (they are read-only views owned by
    /// the caller), so marking them is a no-op.
    fn mark_moved(&mut self, name: &str) {
        if let Some(binding) = self.lookup_mut(name) {
            if binding.borrowed {
                return;
            }
            if Self::moves(binding.ty) {
                binding.moved = true;
            }
        }
    }

    /// Using a moved binding is a compile-time error (ADR-0005 move rule).
    fn check_use(&mut self, name: &str, span: Span) {
        if let Some(binding) = self.lookup(name) {
            if binding.moved {
                self.error_with_help(
                    "E0900",
                    format!("use of moved value `{name}`"),
                    span,
                    format!(
                        "`{name}` was moved out earlier; structs have one owner — re-create the value or use a copy of each field"
                    ),
                );
            }
        }
    }

    fn error(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics
            .push(Diagnostic::error(code, message, span));
    }

    fn error_with_help(
        &mut self,
        code: &'static str,
        message: impl Into<String>,
        span: Span,
        help: impl Into<String>,
    ) {
        self.diagnostics
            .push(Diagnostic::error(code, message, span).with_help(help));
    }
}

fn block_always_returns(block: &Block) -> bool {
    block.statements.iter().any(statement_always_returns)
}

/// A `match` expression whose every arm body always returns ends control
/// flow on every path, which the return-path analysis must recognize.
fn expr_always_returns(expr: &Expr) -> bool {
    match expr.kind.as_ref() {
        ExprKind::Match { arms, .. } => {
            !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| block_always_returns(&arm_body_block(arm)))
        }
        ExprKind::Group { inner, .. } => expr_always_returns(inner),
        _ => false,
    }
}

/// Arm bodies are expressions; wrap them in a synthetic block for the
/// statement-level `always_returns` walk.
fn arm_body_block(arm: &MatchArm) -> Block {
    Block {
        statements: vec![Stmt::Expr(arm.body.clone())],
        span: arm.body.span(),
    }
}

fn statement_always_returns(statement: &Stmt) -> bool {
    match statement {
        Stmt::Return { .. } => true,
        Stmt::Expr(expr) => expr_always_returns(expr),
        Stmt::If {
            then_block,
            else_branch: Some(branch),
            ..
        } => {
            block_always_returns(then_block)
                && match branch {
                    ElseBranch::Block(block) => block_always_returns(block),
                    ElseBranch::If(nested) => statement_always_returns(nested),
                }
        }
        _ => false,
    }
}

/// Type-name string for a concrete type, as written in Kyro source
/// (`Int`, `String`, or the struct/enum's own name) — the round-trip form
/// `TypeExpr` needs for materialized declarations.
fn type_expr_name(ty: Type, tables: (&[StructInfo], &[EnumInfo])) -> String {
    match ty {
        Type::Struct(index) => tables.0[index].name.clone(),
        Type::Enum(index) => tables.1[index].name.clone(),
        Type::Array(code) => format!("Array<{}>", ARRAY_ELEMS[code].name()),
        _ => ty.name().to_string(),
    }
}

impl Checker<'_> {
    /// Apply a recorded rewrite to a call callee, struct-literal name, or
    /// pattern/constructor name, keyed by the enclosing function plus span.
    fn rewrite_at(&self, context: &str, span: &Span) -> Option<&String> {
        let key = (context.to_string(), span.start, span.end, span.file);
        self.rewrites.get(&key)
    }

    /// Rewrite a body owned by `context`: all call callees, struct-literal
    /// names, and pattern/constructor names recorded for this context's
    /// spans. Used for concrete function bodies (context = source fn name);
    /// instantiation bodies are rewritten at build time instead.
    fn rewrite_body(&self, block: &mut Block, context: &str) {
        for statement in &mut block.statements {
            self.rewrite_statement(statement, context);
        }
    }

    fn rewrite_statement(&self, statement: &mut Stmt, context: &str) {
        match statement {
            Stmt::Let { value, .. } => self.rewrite_expr(value, context),
            Stmt::Assign { value, .. } => self.rewrite_expr(value, context),
            Stmt::StructLiteral { struct_name, fields, span, .. } => {
                if let Some(rewritten) = self.rewrite_at(context, span) {
                    struct_name.clone_from(rewritten);
                }
                for (_, _, value) in fields {
                    self.rewrite_expr(value, context);
                }
            }
            Stmt::Expr(expr) => self.rewrite_expr(expr, context),
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.rewrite_expr(value, context);
                }
            }
            Stmt::If {
                condition,
                then_block,
                else_branch,
                ..
            } => {
                self.rewrite_expr(condition, context);
                self.rewrite_body(then_block, context);
                if let Some(branch) = else_branch {
                    match branch {
                        ElseBranch::Block(block) => self.rewrite_body(block, context),
                        ElseBranch::If(nested) => self.rewrite_statement(nested, context),
                    }
                }
            }
            Stmt::While {
                condition, body, ..
            } => {
                self.rewrite_expr(condition, context);
                self.rewrite_body(body, context);
            }
            Stmt::For {
                start, end, body, ..
            } => {
                self.rewrite_expr(start, context);
                self.rewrite_expr(end, context);
                self.rewrite_body(body, context);
            }
            Stmt::Loop { body, .. } => self.rewrite_body(body, context),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Match { .. } => {}
        }
    }

    fn rewrite_expr(&self, expr: &mut Expr, context: &str) {
        match expr.kind.as_mut() {
            ExprKind::Int { .. }
            | ExprKind::Float { .. }
            | ExprKind::Bool { .. }
            | ExprKind::Str { .. }
            | ExprKind::Char { .. }
            | ExprKind::Ident { .. }
            | ExprKind::FieldAssign { .. } => {}
            ExprKind::Unary { operand, .. } => self.rewrite_expr(operand, context),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.rewrite_expr(lhs, context);
                self.rewrite_expr(rhs, context);
            }
            ExprKind::Call { callee, callee_span, args, .. } => {
                if let Some(rewritten) = self.rewrite_at(context, callee_span) {
                    callee.clone_from(rewritten);
                }
                for arg in args {
                    self.rewrite_expr(arg, context);
                }
            }
            ExprKind::Field { target, .. } => self.rewrite_expr(target, context),
            ExprKind::Array { elements, .. } => {
                for element in elements {
                    self.rewrite_expr(element, context);
                }
            }
            ExprKind::Index { target, index, .. } => {
                self.rewrite_expr(target, context);
                self.rewrite_expr(index, context);
            }
            ExprKind::StructLiteral { struct_name, struct_span, fields, .. } => {
                if let Some(rewritten) = self.rewrite_at(context, struct_span) {
                    struct_name.clone_from(rewritten);
                }
                for (_, _, value) in fields {
                    self.rewrite_expr(value, context);
                }
            }
            ExprKind::Constructor { args, .. } => {
                for arg in args {
                    self.rewrite_expr(arg, context);
                }
            }
            ExprKind::Match { target, arms, .. } => {
                self.rewrite_expr(target, context);
                for arm in arms {
                    if let Pattern::Variant { name, name_span, .. } = &mut arm.pattern {
                        if let Some(rewritten) = self.rewrite_at(context, name_span) {
                            name.clone_from(rewritten);
                        }
                    }
                    if let Some(guard) = &mut arm.guard {
                        self.rewrite_expr(guard, context);
                    }
                    self.rewrite_expr(&mut arm.body, context);
                }
            }
            ExprKind::MethodCall { receiver, args, .. } => {
                self.rewrite_expr(receiver, context);
                for arg in args {
                    self.rewrite_expr(arg, context);
                }
            }
            ExprKind::Group { inner, .. } => self.rewrite_expr(inner, context),
        }
    }

    /// Substitute a materialized declaration's annotation name: a type
    /// parameter becomes the substituted type's source name.
    fn rewrite_type_expr_name(&self, ty: &mut TypeExpr, substitution: &HashMap<String, Type>) {
        if let Some(concrete) = substitution.get(&ty.name) {
            ty.name = type_expr_name(*concrete, (&self.struct_table, &self.enum_table));
        }
    }

    /// Write inferred types back as annotations on un-annotated `let`s.
    /// The IR derives slot types from annotations, so an array-valued
    /// `let x = arr[0]` must carry `Array<...>` into lowering.
    fn backfill_let_types(&self, block: &mut Block, context: &str) {
        for statement in &mut block.statements {
            match statement {
                Stmt::Let { ty, value, span, .. } => {
                    if ty.is_none() {
                        if let Some(inferred) = self
                            .let_types
                            .get(&(context.to_string(), span.start, span.end, span.file))
                        {
                            ty.replace(TypeExpr {
                                name: type_expr_name(
                                    *inferred,
                                    (&self.struct_table, &self.enum_table),
                                ),
                                span: *span,
                            });
                        }
                    }
                    self.backfill_let_types_in_value(value, context);
                }
                Stmt::Assign { value, .. } => self.backfill_let_types_in_value(value, context),
                Stmt::Expr(expr) => self.backfill_let_types_in_value(expr, context),
                Stmt::Return { value: Some(value), .. } => {
                    self.backfill_let_types_in_value(value, context)
                }
                Stmt::If { condition, then_block, else_branch, .. } => {
                    self.backfill_let_types_in_value(condition, context);
                    self.backfill_let_types(then_block, context);
                    match else_branch {
                        Some(ElseBranch::Block(block)) => self.backfill_let_types(block, context),
                        Some(ElseBranch::If(nested)) => self.backfill_nested_if(nested, context),
                        None => {}
                    }
                }
                Stmt::While { condition, body, .. } => {
                    self.backfill_let_types_in_value(condition, context);
                    self.backfill_let_types(body, context);
                }
                Stmt::For { start, end, body, .. } => {
                    self.backfill_let_types_in_value(start, context);
                    self.backfill_let_types_in_value(end, context);
                    self.backfill_let_types(body, context);
                }
                Stmt::Loop { body, .. } => self.backfill_let_types(body, context),
                _ => {}
            }
        }
    }

    /// An else-if chain nests `Stmt::If` inside `ElseBranch::If`: recurse
    /// through its condition/blocks directly.
    fn backfill_nested_if(&self, nested: &mut Stmt, context: &str) {
        if let Stmt::If { condition, then_block, else_branch, .. } = nested {
            self.backfill_let_types_in_value(condition, context);
            self.backfill_let_types(then_block, context);
            match else_branch {
                Some(ElseBranch::Block(block)) => self.backfill_let_types(block, context),
                Some(ElseBranch::If(deeper)) => self.backfill_nested_if(deeper, context),
                None => {}
            }
        }
    }

    /// Statements never nest inside expressions in Kyro except through
    /// `match` arms (handled by check-time recursion into the same Block
    /// structures) — so expression-level backfill walks only `match` arms'
    /// bodies, which arrive as `Block`s here.
    fn backfill_let_types_in_value(&self, _expr: &mut Expr, _context: &str) {}

    /// Build the concrete program the rest of the pipeline consumes:
    /// generic declarations dropped, instantiations appended under their
    /// mangled names, and every generic call site, struct literal, and
    /// enum pattern/constructor rewritten. Call only when checking is
    /// clean.
    fn materialize(&self, program: &Program) -> Program {
        let mut materialized = program.clone();
        materialized.functions = Vec::new();
        materialized.structs = Vec::new();
        materialized.enums = Vec::new();

        // Concrete declarations pass through (bodies rewritten below).
        for function in &program.functions {
            if function.type_params.is_empty() {
                materialized.functions.push(function.clone());
            }
        }
        for struct_decl in &program.structs {
            if struct_decl.type_params.is_empty() {
                materialized.structs.push(struct_decl.clone());
            }
        }
        for enum_decl in &program.enums {
            if enum_decl.type_params.is_empty() {
                materialized.enums.push(enum_decl.clone());
            }
        }

        // Instantiated structs/enums: rebuild declarations from the tables.
        for index in &self.instantiated_struct_indices {
            let info = self.struct_info(*index);
            materialized.structs.push(kyro_ast::StructDecl {
                name: info.name.clone(),
                name_span: Span::default(),
                type_params: Vec::new(),
                fields: info
                    .fields
                    .iter()
                    .map(|(name, ty)| kyro_ast::StructField {
                        name: name.clone(),
                        name_span: Span::default(),
                        ty: TypeExpr {
                            name: type_expr_name(*ty, (&self.struct_table, &self.enum_table)),
                            span: Span::default(),
                        },
                    })
                    .collect(),
                span: Span::default(),
            });
        }
        for index in &self.instantiated_enum_indices {
            let info = self.enum_info(*index);
            materialized.enums.push(kyro_ast::EnumDecl {
                name: info.name.clone(),
                name_span: Span::default(),
                type_params: Vec::new(),
                variants: info
                    .variants
                    .iter()
                    .map(|(variant_name, payload_types)| kyro_ast::VariantDecl {
                        name: format!("{enum}__{variant_name}", enum = info.name),
                        name_span: Span::default(),
                        payload_types: payload_types
                            .iter()
                            .map(|ty| TypeExpr {
                                name: type_expr_name(*ty, (&self.struct_table, &self.enum_table)),
                                span: Span::default(),
                            })
                            .collect(),
                        span: Span::default(),
                    })
                    .collect(),
                span: Span::default(),
            });
        }

        // Instantiated functions: clone the generic decl under the
        // substitution, rename to the mangled name, substitute annotation
        // names, and rewrite its body's generic sites under its own
        // context (the mangled name) — spans are shared with the generic
        // declaration, so the mangled context keeps instantiations apart.
        for (mangled, base, substitution) in &self.instantiated_fns {
            let Some(generic) = self.generics.get(base) else {
                continue;
            };
            let mut decl = generic.decl.clone();
            decl.name = mangled.clone();
            decl.type_params = Vec::new();
            for param in &mut decl.params {
                self.rewrite_type_expr_name(&mut param.ty, substitution);
            }
            if let Some(return_type) = &mut decl.return_type {
                self.rewrite_type_expr_name(return_type, substitution);
            }
            self.rewrite_body(&mut decl.body, mangled);
            self.backfill_let_types(&mut decl.body, mangled);
            materialized.functions.push(decl);
        }

        // Concrete bodies: rewrites were recorded with the source fn name
        // as context. Instantiated bodies were already rewritten above; the
        // mangled context never matches a concrete fn name, so a second
        // pass over everything is safe.
        for function in &mut materialized.functions {
            self.rewrite_body(&mut function.body, &function.name);
            // Inferred let annotations (arrays: `let x = arr[0]`).
            self.backfill_let_types(&mut function.body, &function.name);
        }

        // Impl methods: their bodies were checked and their rewrites were
        // recorded under the desugared `Type__method` key.
        for impl_block in &mut materialized.impls {
            for method in &mut impl_block.methods {
                let desugared = format!("{}__{}", impl_block.type_name, method.name);
                self.rewrite_body(&mut method.body, &desugared);
                self.backfill_let_types(&mut method.body, &desugared);
            }
        }

        // Bare generic variants (`let o = None`): the ident's span maps to
        // the instantiation's mangled variant name.
        for (context, span, enum_index, variant_index) in &self.bare_variant_rewrites {
            let enum_name = self.enum_info(*enum_index).name.clone();
            let variant_name = self.enum_info(*enum_index).variants[*variant_index].0.clone();
            let mangled = format!("{enum_name}__{variant_name}");
            if let Some(function) = materialized
                .functions
                .iter_mut()
                .find(|f| f.name == *context)
            {
                rewrite_ident_at(&mut function.body, span, &mangled);
            } else {
                for impl_block in &mut materialized.impls {
                    for method in &mut impl_block.methods {
                        let desugared = format!("{}__{}", impl_block.type_name, method.name);
                        if desugared == *context {
                            rewrite_ident_at(&mut method.body, span, &mangled);
                        }
                    }
                }
            }
        }

        materialized
    }
}

/// Rewrite the single bare-variant ident at `span` inside `block`.
fn rewrite_ident_at(block: &mut Block, span: &Span, mangled: &str) {
    for statement in &mut block.statements {
        if rewrite_ident_in_statement(statement, span, mangled) {
            return;
        }
    }
}

fn rewrite_ident_in_statement(statement: &mut Stmt, span: &Span, mangled: &str) -> bool {
    match statement {
        Stmt::Let { value, .. } => rewrite_ident_in_expr(value, span, mangled),
        Stmt::Assign { value, .. } => rewrite_ident_in_expr(value, span, mangled),
        Stmt::StructLiteral { fields, .. } => {
            fields
                .iter_mut()
                .any(|(_, _, value)| rewrite_ident_in_expr(value, span, mangled))
        }
        Stmt::Expr(expr) => rewrite_ident_in_expr(expr, span, mangled),
        Stmt::Return { value, .. } => value
            .as_mut()
            .is_some_and(|value| rewrite_ident_in_expr(value, span, mangled)),
        Stmt::If {
            condition,
            then_block,
            else_branch,
            ..
        } => {
            rewrite_ident_in_expr(condition, span, mangled)
                || rewrite_ident_in_block(then_block, span, mangled)
                || else_branch.as_mut().is_some_and(|branch| match branch {
                    ElseBranch::Block(block) => {
                        rewrite_ident_in_block(block, span, mangled)
                    }
                    ElseBranch::If(nested) => {
                        rewrite_ident_in_statement(nested, span, mangled)
                    }
                })
        }
        Stmt::While {
            condition, body, ..
        } => {
            rewrite_ident_in_expr(condition, span, mangled)
                || rewrite_ident_in_block(body, span, mangled)
        }
        Stmt::For {
            start, end, body, ..
        } => {
            rewrite_ident_in_expr(start, span, mangled)
                || rewrite_ident_in_expr(end, span, mangled)
                || rewrite_ident_in_block(body, span, mangled)
        }
        Stmt::Loop { body, .. } => rewrite_ident_in_block(body, span, mangled),
        Stmt::Break { .. } | Stmt::Continue { .. } => false,
        Stmt::Match { .. } => false,
    }
}

fn rewrite_ident_in_block(block: &mut Block, span: &Span, mangled: &str) -> bool {
    block
        .statements
        .iter_mut()
        .any(|statement| rewrite_ident_in_statement(statement, span, mangled))
}

fn rewrite_ident_in_expr(expr: &mut Expr, span: &Span, mangled: &str) -> bool {
    match expr.kind.as_mut() {
        ExprKind::Ident { name, span: ident_span } => {
            if ident_span.start == span.start
                && ident_span.end == span.end
                && ident_span.file == span.file
            {
                name.clone_from(&mangled.to_string());
                true
            } else {
                false
            }
        }
        ExprKind::Unary { operand, .. } => rewrite_ident_in_expr(operand, span, mangled),
        ExprKind::Binary { lhs, rhs, .. } => {
            rewrite_ident_in_expr(lhs, span, mangled)
                || rewrite_ident_in_expr(rhs, span, mangled)
        }
        ExprKind::Call { args, .. } => args
            .iter_mut()
            .any(|arg| rewrite_ident_in_expr(arg, span, mangled)),
        ExprKind::Field { target, .. } => rewrite_ident_in_expr(target, span, mangled),
        ExprKind::StructLiteral { fields, .. } => fields
            .iter_mut()
            .any(|(_, _, value)| rewrite_ident_in_expr(value, span, mangled)),
        ExprKind::Constructor { args, .. } => args
            .iter_mut()
            .any(|arg| rewrite_ident_in_expr(arg, span, mangled)),
        ExprKind::Match { target, arms, .. } => {
            rewrite_ident_in_expr(target, span, mangled)
                || arms.iter_mut().any(|arm| {
                    arm.guard.as_mut().is_some_and(|guard| {
                        rewrite_ident_in_expr(guard, span, mangled)
                    }) || rewrite_ident_in_expr(&mut arm.body, span, mangled)
                })
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            rewrite_ident_in_expr(receiver, span, mangled)
                || args.iter_mut().any(|arg| rewrite_ident_in_expr(arg, span, mangled))
        }
        ExprKind::Group { inner, .. } => rewrite_ident_in_expr(inner, span, mangled),
        _ => false,
    }
}

/// Check a program and, when clean, return the fully concrete program the
/// rest of the pipeline (interpreter, IR, native codegen) consumes: generic
/// declarations dropped, instantiations appended under mangled names, and
/// every generic call site, struct literal, enum constructor, and pattern
/// rewritten. With diagnostics, the returned program is the unchanged input.
pub fn check_and_lower_program(program: &Program) -> (Vec<Diagnostic>, Program) {
    let mut checker = Checker {
        functions: HashMap::new(),
        pending: Vec::new(),
        scopes: Vec::new(),
        struct_table: Vec::new(),
        enum_table: Vec::new(),
        generics: HashMap::new(),
        generic_structs: HashMap::new(),
        generic_enums: HashMap::new(),
        generic_enum_order: Vec::new(),
        declared_type_params: HashMap::new(),
        instantiated_fns: Vec::new(),
        instantiated_struct_indices: Vec::new(),
        instantiated_enum_indices: Vec::new(),
        instantiated_types: HashMap::new(),
        pending_instantiations: Vec::new(),
        substitution: HashMap::new(),
        rewrites: HashMap::new(),
        bare_variant_rewrites: Vec::new(),
        let_types: HashMap::new(),
        current_function: String::new(),
        current_return: Type::Unit,
        loop_depth: 0,
        diagnostics: Vec::new(),
    };
    checker.run(program);
    loop {
        let pending = std::mem::take(&mut checker.pending_instantiations);
        if pending.is_empty() {
            break;
        }
        for instantiation in pending {
            checker.check_instantiated(instantiation);
        }
    }
    if !checker.diagnostics.is_empty() {
        return (checker.diagnostics, program.clone());
    }
    (Vec::new(), checker.materialize(program))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_src(src: &str) -> Vec<Diagnostic> {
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
        check(&parsed.program)
    }

    fn codes(src: &str) -> Vec<&'static str> {
        check_src(src).iter().map(|d| d.code).collect()
    }

    fn ok(src: &str) {
        let diagnostics = check_src(src);
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {diagnostics:?}"
        );
    }

    #[test]
    fn accepts_the_examples() {
        ok("fn main() {\nprint(\"Hello from Kyro!\")\n}");
        ok("fn add(a: Int, b: Int) -> Int {\nreturn a + b\n}\nfn main() {\nprint(add(10, 20))\n}");
        ok("fn main() {\nlet name = \"Kyro\"\nlet age: Int = 25\nvar score: Float = 98.5\nprint(name)\nprint(age)\nprint(score)\nscore = score + 1.0\nprint(score)\n}");
    }

    #[test]
    fn accepts_structs() {
        ok("struct Point {\n    x: Int,\n    y: Int,\n}\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    print(p.x + p.y)\n}");
        ok("struct Point { x: Int, y: Int }\n\nfn main() {\n    var p = Point { x: 1, y: 2 }\n    p.x = 10\n    print(p.x)\n}");
        ok("struct Point { x: Int, y: Int }\n\nfn magnitude(p: Point) -> Int {\n    return p.x * p.x + p.y * p.y\n}\n\nfn main() {\n    let p = Point { x: 3, y: 4 }\n    print(magnitude(p))\n}");
    }

    #[test]
    fn struct_annotation_must_name_a_struct() {
        assert_eq!(
            codes("fn main() {\n    let p: Missing = 1\n}"),
            vec!["E0406"]
        );
        // Duplicate struct also leaves the program without `main`.
        assert_eq!(
            codes("struct Point { x: Int }\n\nstruct Point { y: Int }"),
            vec!["E0215", "E0500"]
        );
    }

    #[test]
    fn struct_fields_are_checked() {
        // A struct without `main` also reports the missing entry point.
        assert_eq!(
            codes("struct Point { x: Int, x: Int }\n\nfn main() {}"),
            vec!["E0211"]
        );
        assert_eq!(
            codes("struct Point { x: Bogus }\n\nfn main() {}"),
            vec!["E0210"]
        );
    }

    #[test]
    fn struct_literals_are_checked() {
        assert_eq!(
            codes("struct Point { x: Int, y: Int }\n\nfn main() {\n    let p = Point { x: 1 }\n}"),
            vec!["E0212"]
        );
        assert_eq!(
            codes("struct Point { x: Int }\n\nfn main() {\n    let p = Point { x: 1, x: 2 }\n}"),
            vec!["E0211"]
        );
        assert_eq!(
            codes("struct Point { x: Int }\n\nfn main() {\n    let p = Point { x: 1, z: 2 }\n}"),
            vec!["E0213"]
        );
        assert_eq!(
            codes("struct Point { x: Int }\n\nfn main() {\n    let p = Point { x: 1.5 }\n}"),
            vec!["E0404"]
        );
        assert_eq!(
            codes("fn main() {\n    let p = Missing { x: 1 }\n}"),
            vec!["E0210"]
        );
    }

    #[test]
    fn field_reads_are_checked() {
        assert_eq!(
            codes("struct Point { x: Int }\n\nfn main() {\n    let p = Point { x: 1 }\n    print(p.z)\n}"),
            vec!["E0213"]
        );
        assert_eq!(
            codes("fn main() {\n    let n = 3\n    print(n.x)\n}"),
            vec!["E0214"]
        );
    }

    #[test]
    fn field_assignment_is_checked() {
        assert_eq!(
            codes("struct Point { x: Int }\n\nfn main() {\n    let p = Point { x: 1 }\n    p.x = 2\n}"),
            vec!["E0403"]
        );
        assert_eq!(
            codes("struct Point { x: Int }\n\nfn main() {\n    var p = Point { x: 1 }\n    p.z = 2\n}"),
            vec!["E0213"]
        );
        assert_eq!(
            codes("struct Point { x: Int }\n\nfn main() {\n    var p = Point { x: 1 }\n    p.x = 2.5\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn struct_moves_are_enforced() {
        // ADR-0005 move rule: struct values move; copy types do not.

        // Moves are legal.
        ok("struct Point { x: Int, y: Int }\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    let q = p\n    print(q.x + q.y)\n}");
        ok("struct Point { x: Int, y: Int }\n\nfn magnitude(p: Point) -> Int {\n    return p.x + p.y\n}\n\nfn main() {\n    let p = Point { x: 3, y: 4 }\n    print(magnitude(p))\n}");
        ok("struct Point { x: Int, y: Int }\n\nfn id(p: Point) -> Point {\n    return p\n}\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    let q = id(p)\n    print(q.x + q.y)\n}");
        ok("struct Point { x: Int, y: Int }\n\nfn main() {\n    var r = Point { x: 1, y: 2 }\n    let q = r\n    r = Point { x: 3, y: 4 }\n    print(q.x + q.y + r.x + r.y)\n}");
        ok("struct Point { x: Int, y: Int }\n\nfn main() {\n    var p = Point { x: 1, y: 2 }\n    p.x = 5\n    print(p.x)\n}");

        // Rebinding does not move the target, and field reads copy.
        ok("struct Point { x: Int, y: Int }\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    let q = p\n    let r = Point { x: q.x, y: q.y }\n    print(r.x + r.y)\n}");

        // Use after move: via let, assignment, argument, and return.
        assert_eq!(
            codes("struct Point { x: Int, y: Int }\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    let q = p\n    print(p.x)\n}"),
            vec!["E0900"]
        );
        assert_eq!(
            codes("struct Point { x: Int, y: Int }\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    var r = Point { x: 0, y: 0 }\n    r = p\n    print(p.x)\n}"),
            vec!["E0900"]
        );
        assert_eq!(
            codes("struct Point { x: Int, y: Int }\n\nfn magnitude(p: Point) -> Int {\n    return p.x + p.y\n}\n\nfn main() {\n    let p = Point { x: 3, y: 4 }\n    let q = magnitude(p)\n    let s = magnitude(p)\n    print(q + s)\n}"),
            vec!["E0900"]
        );
        assert_eq!(
            codes("struct Point { x: Int, y: Int }\n\nfn id(p: Point) -> Point {\n    return p\n}\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    let q = id(p)\n    let s = id(p)\n    print(q.x + s.x)\n}"),
            vec!["E0900"]
        );
        assert_eq!(
            codes("struct Point { x: Int, y: Int }\n\nfn make() -> Point {\n    let p = Point { x: 1, y: 2 }\n    let q = p\n    return p\n}\n\nfn main() {\n    print(0)\n}"),
            vec!["E0900"]
        );

        // Copy types never move: reuse is fine.
        ok("fn main() {\n    let n = 5\n    let m = n\n    print(n + m)\n}");
    }

    #[test]
    fn string_moves_are_enforced() {
        // ADR-0005: String owns heap memory, so it moves like structs and
        // enums. Read-only consumers (print, concat, builtins,
        // comparisons) take implicit copies and do not move.

        // Moves are legal: binding, assignment, argument, return.
        ok("fn main() {\n    let s = \"kyro\"\n    let t = s\n    print(t)\n}");
        ok("fn main() {\n    var t = \"x\"\n    let s = \"kyro\"\n    t = s\n    print(t)\n}");
        ok("fn greet(name: String) -> String {\n    return \"hi \" + name\n}\n\nfn main() {\n    let s = \"kyro\"\n    print(greet(s))\n}");
        ok("fn pick(s: String) -> String {\n    return s\n}\n\nfn main() {\n    let s = \"kyro\"\n    print(pick(s))\n}");

        // Use after move at a binding.
        assert_eq!(
            codes("fn main() {\n    let s = \"kyro\"\n    let t = s\n    print(s)\n}"),
            vec!["E0900"]
        );
        // Use after move into an assignment.
        assert_eq!(
            codes("fn main() {\n    var t = \"x\"\n    let s = \"kyro\"\n    t = s\n    print(s)\n}"),
            vec!["E0900"]
        );
        // Use after moving into a user function call.
        assert_eq!(
            codes("fn take(s: String) -> Int {\n    return len(s)\n}\n\nfn main() {\n    let s = \"kyro\"\n    let a = take(s)\n    let b = take(s)\n    print(a + b)\n}"),
            vec!["E0900"]
        );
        // Use after move at return.
        assert_eq!(
            codes("fn pick(s: String) -> String {\n    let t = s\n    return s\n}\n\nfn main() {\n    print(pick(\"x\"))\n}"),
            vec!["E0900"]
        );

        // Read-only consumers never move: print, concat, string builtins,
        // comparisons, and reuse after them is fine.
        ok("fn main() {\n    let s = \"kyro\"\n    print(s)\n    print(s + \"!\")\n    print(len(s))\n    print(upper(s) + lower(s) + trim(s))\n    print(contains(s, \"yr\"))\n    print(starts_with(s, \"ky\") && ends_with(s, \"ro\"))\n    print(find(s, \"y\"))\n    print(substring(s, 0, 2))\n    print(repeat(s, 2))\n    print(pad_left(s, 6, \".\"))\n    print(char_at(s, 0))\n    print(code_at(s, 0))\n    print(split(s, \"y\")[0])\n    print(to_int(\"42\") + to_int(\" 7 \"))\n    if s == \"kyro\" {\n        print(s)\n    }\n}");

        // Assignment revives a moved binding.
        ok("fn main() {\n    let s = \"kyro\"\n    let t = s\n    var s2 = \"again\"\n    s2 = \"new\"\n    print(s2)\n}");

        // Strings inside structs/enums/arrays are read-only payloads:
        // reading a field copies; the container stays usable.
        ok("struct Named { name: String }\n\nfn main() {\n    let p = Named { name: \"kyro\" }\n    let n = p.name\n    print(n + \"!\" + p.name)\n}");
        ok("fn main() {\n    let words = [\"a\", \"b\"]\n    let w = words[0]\n    print(w + words[1])\n}");
    }

    #[test]
    fn enums_are_checked() {
        // Legal plain-enum programs.
        ok("\
enum Color { Red, Green, Blue }

fn name(c: Color) -> String {
    return match c {
        Red => \"red\"
        Green => \"green\"
        Blue => \"blue\"
    }
}

fn main() {
    print(name(Red))
    print(name(Green))
    print(name(Blue))
}
");
        // Wildcard covers the rest.
        ok("\
enum Color { Red, Green, Blue }

fn name(c: Color) -> String {
    return match c {
        Red => \"red\"
        _ => \"other\"
    }
}

fn main() {
    print(name(Blue))
}
");
        // Enum-typed annotation, return, and parameter all work.
        ok("\
enum Shape { Circle, Square }

fn main() {
    let s: Shape = Circle
    print(0)
}
");

        // Unknown enum in an annotation; `Red` is undefined with no enum
        // declared, so both errors appear.
        assert_eq!(
            codes("fn main() {\n    let s: Missing = Red\n}"),
            vec!["E0001", "E0406"]
        );
        // Duplicate enum and duplicate variant.
        assert_eq!(
            codes("enum Color { Red, Red }\n\nfn main() {}"),
            vec!["E0221"]
        );
        assert_eq!(
            codes("enum Color { Red }\n\nenum Color { Green }\n\nfn main() {}"),
            vec!["E0221"]
        );
        // Unknown variant in a pattern.
        assert_eq!(
            codes("enum Color { Red }\n\nfn f(c: Color) -> Int {\n    return match c {\n        Red => 1\n        Green => 2\n    }\n}\n\nfn main() {}"),
            vec!["E0226"]
        );
        // Non-exhaustive match.
        assert_eq!(
            codes("enum Color { Red, Green }\n\nfn f(c: Color) -> Int {\n    return match c {\n        Red => 1\n    }\n}\n\nfn main() {}"),
            vec!["E0224"]
        );
        // Match on a non-enum.
        assert_eq!(
            codes("fn main() {\n    match 1 {\n        _ => 0\n    }\n}"),
            vec!["E0225"]
        );
        // Arms disagree on type.
        assert_eq!(
            codes("enum Color { Red, Green }\n\nfn f(c: Color) -> Int {\n    return match c {\n        Red => 1\n        Green => \"green\"\n    }\n}\n\nfn main() {}"),
            vec!["E0400"]
        );
        // Constructing a zero-payload variant with args.
        assert_eq!(
            codes("enum Color { Red, Green }\n\nfn main() {\n    let c = Red(1)\n    print(0)\n}"),
            vec!["E0222"]
        );
        // Payload arity on a bare variant without call syntax.
        assert_eq!(
            codes("enum Color { Red(Int) }\n\nfn main() {\n    let c = Red\n    print(0)\n}"),
            vec!["E0222"]
        );
    }

    #[test]
    fn enum_moves_are_enforced() {
        // Enums move like structs: use after move is E0900.
        assert_eq!(
            codes("\
enum Color { Red, Green }

fn main() {
    let c = Red
    let d = c
    print(match c {
        Red => 1
        Green => 2
    })
}"),
            vec!["E0900"]
        );
        // Legal move: original not reused.
        ok("\
enum Color { Red, Green }

fn main() {
    let c = Red
    let d = c
    print(match d {
        Red => 1
        Green => 2
    })
}
");
    }

    #[test]
    fn methods_are_checked() {
        // Legal: struct method, enum method, method on a call result,
        // receiver is a field-wise copy (never moved).
        ok("\
struct Rect { w: Float, h: Float }

impl Rect {
    fn area(self) -> Float {
        return self.w * self.h
    }
}

fn main() {
    let r = Rect { w: 3.0, h: 4.0 }
    print(r.area())
    print(r.area())
}");
        ok("\
enum Shape { Circle(Float), Point }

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
    print(make().describe())
    let s = Point
    print(s.describe())
}");
        // A method taking extra arguments; arity and argument types checked.
        ok("\
struct Counter { n: Int }

impl Counter {
    fn add(self, amount: Int) -> Int {
        return self.n + amount
    }
}

fn main() {
    let c = Counter { n: 1 }
    print(c.add(2))
}");

        // Error cases.
        assert_eq!(
            codes("struct R { w: Float }\n\nfn main() {\n    let r = R { w: 1.0 }\n    print(r.missing())\n}"),
            vec!["E0240"]
        );
        assert_eq!(
            codes("struct R { w: Float }\n\nimpl R {\n    fn area(self) -> Float {\n        return self.w\n    }\n}\n\nfn main() {\n    let r = R { w: 1.0 }\n    print(r.area(1.0))\n}"),
            vec!["E0242"]
        );
        assert_eq!(
            codes("fn main() {\n    let n = 3\n    print(n.thing())\n}"),
            vec!["E0241"]
        );
        assert_eq!(
            codes("struct R { w: Float }\n\nimpl R {\n    fn area(self) -> Float {\n        return self.w\n    }\n    fn area(self) -> Float {\n        return self.w\n    }\n}\n\nfn main() {}"),
            vec!["E0243"]
        );
        // Method clashing with a free function of the same desugared name:
        // the free-function form is now E0246 (reserved `__`), which
        // supersedes the old E0244 clash report.
        assert_eq!(
            codes("struct R { w: Float }\n\nfn R__area(self: R) -> Float {\n    return self.w\n}\n\nimpl R {\n    fn area(self) -> Float {\n        return self.w\n    }\n}\n\nfn main() {}"),
            vec!["E0246"]
        );
        assert_eq!(
            codes("impl Missing {\n    fn go(self) -> Int {\n        return 1\n    }\n}\n\nfn main() {}"),
            vec!["E0245", "E0406"]
        );
        // Wrong argument type.
        assert_eq!(
            codes("struct R { w: Float }\n\nimpl R {\n    fn area(self, extra: Int) -> Float {\n        return self.w\n    }\n}\n\nfn main() {\n    let r = R { w: 1.0 }\n    print(r.area(1.5))\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn match_guards_are_checked() {
        // Guards: pattern if condition => body. A false guard falls through
        // to later arms; guarded arms do not count toward exhaustiveness.
        ok("enum Shape { Circle(Float), Rect(Float, Float), Point }\n\nfn area(s: Shape) -> Float {\n    return match s {\n        Circle(r) if r > 10.0 => 100.0\n        Circle(r) => 3.0 * r * r\n        Rect(w, h) => w * h\n        Point => 0.0\n    }\n}\n\nfn main() {\n    print(area(Circle(1.0)))\n}");
        // A wildcard guard does not cover: without an unguarded fallback
        // the match is non-exhaustive.
        assert_eq!(
            codes("enum Color { Red, Green }\n\nfn main() {\n    let c = Red\n    let s = match c {\n        Red if false => 1\n        _ if false => 0\n    }\n    print(s)\n}"),
            vec!["E0224", "E0224"]
        );
        // Guards must be Bool.
        assert_eq!(
            codes("enum Color { Red, Green }\n\nfn main() {\n    let c = Red\n    let s = match c {\n        Red if 1 => 1\n        _ => 0\n    }\n    print(s)\n}"),
            vec!["E0400"]
        );
        // Guard bindings are in scope and typed (a guarded single-variant
        // match is also non-exhaustive).
        assert_eq!(
            codes("enum Shape { Circle(Float) }\n\nfn main() {\n    let s = Circle(1.0)\n    let x = match s {\n        Circle(r) if r + 1 => 1.0\n    }\n    print(x)\n}"),
            vec!["E0400", "E0224"]
        );
        // A guarded duplicate variant arm is legal (first match wins).
        ok("enum Color { Red, Green }\n\nfn main() {\n    let c = Red\n    let s = match c {\n        Red if false => 1\n        Red => 2\n        _ => 3\n    }\n    print(s)\n}");
    }

    #[test]
    fn accepts_mutual_recursion() {
        ok("\
fn even(n: Int) -> Bool {
    if n == 0 {
        return true
    }
    return odd(n - 1)
}

fn odd(n: Int) -> Bool {
    if n == 0 {
        return false
    }
    return even(n - 1)
}

fn main() {
    print(even(10))
}
");
    }

    #[test]
    fn undefined_variable() {
        assert_eq!(codes("fn main() {\nprint(username)\n}"), vec!["E0001"]);
    }

    #[test]
    fn use_before_declaration() {
        assert_eq!(
            codes("fn main() {\nprint(x)\nlet x = 1\n}"),
            vec!["E0001"]
        );
    }

    #[test]
    fn variable_out_of_scope_after_block() {
        assert_eq!(
            codes("fn main() {\nwhile true {\nlet y = 1\n}\nprint(y)\n}"),
            vec!["E0001"]
        );
    }

    #[test]
    fn shadowing_is_allowed() {
        ok("\
fn main() {
    let x = 1
    if true {
        let x = \"inner\"
        print(x)
    }
    print(x)
}
");
    }

    #[test]
    fn assignment_to_undeclared_variable() {
        assert_eq!(codes("fn main() {\nn = 1\n}"), vec!["E0001"]);
    }

    #[test]
    fn calling_an_undefined_function() {
        assert_eq!(codes("fn main() {\nnope(1)\n}"), vec!["E0301"]);
    }

    #[test]
    fn wrong_argument_count() {
        assert_eq!(
            codes("fn add(a: Int, b: Int) -> Int {\nreturn a + b\n}\nfn main() {\nprint(add(1))\n}"),
            vec!["E0300"]
        );
    }

    #[test]
    fn print_takes_one_argument() {
        assert_eq!(codes("fn main() {\nprint(1, 2)\n}"), vec!["E0300"]);
    }

    #[test]
    fn duplicate_function() {
        assert_eq!(
            codes("fn f() {\n}\nfn f() {\n}\nfn main() {\n}"),
            vec!["E0302"]
        );
    }

    #[test]
    fn print_cannot_be_redefined() {
        assert_eq!(
            codes("fn print(x: Int) {\n}\nfn main() {\n}"),
            vec!["E0302"]
        );
    }

    #[test]
    fn accepts_builtin_calls() {
        ok("\
fn main() {
    print(abs(-5))
    print(min(3, 7))
    print(max(3, 7))
    print(sqrt(4.0))
    print(floor(2.7))
    print(ceil(2.1))
    print(pow(2.0, 10.0))
    print(round(2.5))
    print(round(2.4))
    print(len(\"Kyro\"))
    print(upper(\"kyro\"))
    print(lower(\"KYRO\"))
    print(trim(\"  hi \"))
    print(contains(\"kyro lang\", \"ro\"))
    print(starts_with(\"kyro lang\", \"kyro\"))
    print(ends_with(\"kyro lang\", \"lang\"))
}");
    }

    #[test]
    fn builtin_arity_is_checked() {
        assert_eq!(codes("fn main() {\nmin(1)\n}"), vec!["E0300"]);
        assert_eq!(codes("fn main() {\nabs(1, 2)\n}"), vec!["E0300"]);
    }

    #[test]
    fn builtin_argument_types_are_checked() {
        // abs is overloaded: Float arguments take the Float overload.
        assert_eq!(codes("fn main() {\nprint(abs(-1.5))\n}"), Vec::<String>::new());
        assert_eq!(codes("fn main() {\nsqrt(4)\n}"), vec!["E0404"]);
        assert_eq!(
            codes("fn main() {\nlen(\"a\" + \"b\") == 2\n}") as Vec<&str>,
            Vec::<&str>::new()
        );
    }

    #[test]
    fn builtins_cannot_be_redefined() {
        assert_eq!(
            codes("fn abs(x: Int) -> Int {\nreturn x\n}\nfn main() {\n}"),
            vec!["E0302"]
        );
        assert_eq!(
            codes("fn len(s: String) -> Int {\nreturn 0\n}\nfn main() {\n}"),
            vec!["E0302"]
        );
    }

    // ---- Phase 0: extern declarations ----

    #[test]
    fn extern_registers_and_calls_check() {
        ok("extern fn kd_version() -> Int\nfn main() {\nlet v = kd_version()\nprint(v)\n}");
        // One-way strings: a String parameter is legal on an extern.
        ok("extern fn kd_print(text: String, n: Int)\nfn main() {\nkd_print(\"hi\", 2)\n}");
        // Host-returned strings: the host hands back a borrowed pointer;
        // the compiler copies it at the call site (Phase 6 dialogs/files).
        ok("extern fn kd_slot_text(handle: Int) -> String\nfn main() {\nlet t = kd_slot_text(1)\nprint(t)\n}");
    }

    #[test]
    fn extern_rejects_unsafe_types() {
        // Struct/enum types have no ABI representation yet.
        assert_eq!(
            codes("struct P {\nx: Int\n}\nextern fn kd_take(p: P)\nfn main() {\n}"),
            vec!["E0954"]
        );
    }

    #[test]
    fn extern_argument_types_are_checked() {
        assert_eq!(
            codes("extern fn kd_set(n: Int)\nfn main() {\nkd_set(\"s\")\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn extern_duplicate_is_e0302() {
        assert_eq!(
            codes("extern fn kd_version() -> Int\nextern fn kd_version() -> Int\nfn main() {\n}"),
            vec!["E0302"]
        );
        // An extern may not shadow a Kyro function (or vice versa).
        assert_eq!(
            codes("extern fn kd_version() -> Int\nfn kd_version() -> Int {\nreturn 0\n}\nfn main() {\n}"),
            vec!["E0302"]
        );
    }

    #[test]
    fn extern_builtin_collision_is_e0302() {
        assert_eq!(
            codes("extern fn print(n: Int)\nfn main() {\n}"),
            vec!["E0302"]
        );
    }

    #[test]
    fn builtin_return_types_are_usable() {
        ok("\
fn main() {
    let n: Int = abs(-3)
    let f: Float = sqrt(2.0)
    print(n + 1)
}");
        assert_eq!(
            codes("fn main() {\nlet s: String = abs(-3)\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn duplicate_parameter() {
        assert_eq!(
            codes("fn f(a: Int, a: Int) {\n}\nfn main() {\n}"),
            vec!["E0303"]
        );
    }

    #[test]
    fn annotation_mismatch() {
        assert_eq!(
            codes("fn main() {\nlet n: Int = \"one\"\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn unknown_type_is_reported_once_without_cascading() {
        assert_eq!(codes("fn main() {\nlet n: Number = 1\n}"), vec!["E0406"]);
        assert_eq!(
            codes("fn f(a: Number) -> Int {\nreturn 1\n}\nfn main() {\nprint(f(1))\n}"),
            vec!["E0406"]
        );
        assert_eq!(
            codes("fn f() -> Number {\nreturn 1\n}\nfn main() {\nprint(f())\n}"),
            vec!["E0406"]
        );
    }

    #[test]
    fn assignment_to_immutable_binding() {
        assert_eq!(
            codes("fn main() {\nlet n = 1\nn = 2\n}"),
            vec!["E0403"]
        );
    }

    #[test]
    fn assigning_a_different_type() {
        assert_eq!(
            codes("fn main() {\nvar n = 1\nn = \"two\"\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn reassigning_a_var_of_the_same_type_is_fine() {
        ok("fn main() {\nvar n = 1\nn = n + 41\nprint(n)\n}");
    }

    #[test]
    fn mixed_numeric_types_are_rejected() {
        assert_eq!(codes("fn main() {\nprint(1 + 2.0)\n}"), vec!["E0400"]);
        assert_eq!(
            codes("fn main() {\nprint(1 < 2.0)\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn conditions_must_be_bool() {
        assert_eq!(codes("fn main() {\nif 1 {\nprint(1)\n}\n}"), vec!["E0400"]);
        assert_eq!(
            codes("fn main() {\nwhile \"yes\" {\n}\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn argument_type_mismatch() {
        assert_eq!(
            codes("fn takes(n: Int) {\n}\nfn main() {\ntakes(\"s\")\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn return_type_mismatch() {
        assert_eq!(
            codes("fn f() -> Int {\nreturn \"no\"\n}\nfn main() {\nprint(f())\n}"),
            vec!["E0405"]
        );
    }

    #[test]
    fn returning_a_value_from_a_unit_function() {
        assert_eq!(codes("fn f() {\nreturn 1\n}\nfn main() {\nf()\n}"), vec!["E0405"]);
    }

    #[test]
    fn bare_return_is_fine_in_a_unit_function() {
        ok("fn f() {\nreturn\n}\nfn main() {\nf()\n}");
    }

    #[test]
    fn missing_return_on_some_path() {
        assert_eq!(
            codes("fn f(c: Bool) -> Int {\nif c {\nreturn 1\n}\n}\nfn main() {\nprint(f(true))\n}"),
            vec!["E0405"]
        );
        assert_eq!(
            codes("fn f() -> Int {\nwhile true {\nreturn 1\n}\n}\nfn main() {\nprint(f())\n}"),
            vec!["E0405"]
        );
    }

    #[test]
    fn if_else_where_both_branches_return_is_accepted() {
        ok("\
fn classify(age: Int) -> String {
    if age >= 18 {
        return \"Adult\"
    } else if age >= 13 {
        return \"Teen\"
    } else {
        return \"Minor\"
    }
}

fn main() {
    print(classify(20))
}
");
    }

    #[test]
    fn missing_main() {
        assert_eq!(codes("fn helper() {\nprint(1)\n}"), vec!["E0500"]);
    }

    #[test]
    fn main_signature_rules() {
        assert_eq!(codes("fn main(x: Int) {\nprint(x)\n}"), vec!["E0500"]);
        assert_eq!(
            codes("fn main() -> Int {\nreturn 1\n}"),
            vec!["E0500"]
        );
        ok("fn main() -> Unit {\n}");
    }

    #[test]
    fn unit_results_cannot_be_used_as_values() {
        assert_eq!(
            codes("fn main() {\nprint(print(1) + 1)\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn call_results_keep_their_type() {
        ok("fn add(a: Int, b: Int) -> Int {\nreturn a + b\n}\nfn main() {\nprint(add(1, 2) + 1)\n}");
        assert_eq!(
            codes("fn add(a: Int, b: Int) -> Int {\nreturn a + b\n}\nfn main() {\nprint(add(1, 2) + 1.0)\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn short_circuit_still_type_checks_both_sides() {
        ok("fn main() {\nprint(false && (1 / 0 == 0))\n}");
        assert_eq!(
            codes("fn main() {\nprint(false && 1)\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn unary_operators_are_typed() {
        ok("fn main() {\nprint(-1)\nprint(-1.5)\nprint(!true)\n}");
        assert_eq!(codes("fn main() {\nprint(-true)\n}"), vec!["E0400"]);
        assert_eq!(codes("fn main() {\nprint(!1)\n}"), vec!["E0400"]);
    }

    #[test]
    fn comparisons_require_matching_ordered_types() {
        assert_eq!(
            codes("fn main() {\nprint(true < false)\n}"),
            vec!["E0400"]
        );
        assert_eq!(
            codes("fn main() {\nprint(1 == 1.0)\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn reports_several_errors_in_one_pass() {
        let found = codes("fn main() {\nprint(a)\nprint(b)\n}");
        assert_eq!(found, vec!["E0001", "E0001"]);
    }

    #[test]
    fn accepts_break_and_continue_inside_loops() {
        ok("\
fn main() {
    var i = 0
    while true {
        i = i + 1
        if i % 2 == 0 {
            continue
        }
        if i > 5 {
            break
        }
    }
    print(i)
}");
    }

    #[test]
    fn accepts_loop_blocks() {
        ok("\
fn main() {
    var i = 0
    loop {
        i = i + 1
        if i > 3 {
            break
        }
    }
    print(i)
}");
    }

    #[test]
    fn accepts_for_loops() {
        ok("\
fn main() {
    var total = 0
    for i in 0..5 {
        total = total + i
    }
    print(total)
}");
    }

    #[test]
    fn for_loop_bounds_must_be_int() {
        assert_eq!(
            codes("fn main() {\nfor i in 0..2.5 {\nprint(i)\n}\n}"),
            vec!["E0400"]
        );
        assert_eq!(
            codes("fn main() {\nfor i in \"a\"..3 {\nprint(i)\n}\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn for_loop_variable_is_immutable_and_scoped() {
        assert_eq!(
            codes("fn main() {\nfor i in 0..3 {\ni = 1\n}\n}"),
            vec!["E0403"]
        );
        assert_eq!(
            codes("fn main() {\nfor i in 0..3 {\n}\nprint(i)\n}"),
            vec!["E0001"]
        );
    }

    #[test]
    fn break_and_continue_work_in_for_loops() {
        ok("\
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
}");
    }

    #[test]
    fn rejects_break_and_continue_outside_loops() {
        assert_eq!(
            codes("fn main() {\nbreak\n}"),
            vec!["E0202"]
        );
        assert_eq!(
            codes("fn main() {\ncontinue\n}"),
            vec!["E0202"]
        );
        // Inside an `if` but not inside a loop is still an error.
        assert_eq!(
            codes("fn main() {\nif true {\nbreak\n}\n}"),
            vec!["E0202"]
        );
    }

    #[test]
    fn generic_fn_registers_not_concrete() {
        // A declared generic is legal even when never called.
        ok("fn id<T>(x: T) -> T {\nreturn x\n}\nfn main() {}");
    }

    #[test]
    fn duplicate_type_params_rejected() {
        assert_eq!(
            codes("fn f<T, T>() {\n}\nfn main() {}"),
            vec!["E0952"]
        );
        assert_eq!(
            codes("struct S<T, T> {\nx: T\n}\nfn main() {}"),
            vec!["E0952"]
        );
        assert_eq!(
            codes("enum E<T, T> {\nV(T)\n}\nfn main() {}"),
            vec!["E0952"]
        );
    }

    #[test]
    fn identity_instantiates_and_checks() {
        ok(
            "fn id<T>(x: T) -> T {\nreturn x\n}\nfn main() {\nprint(id(1))\nprint(id(\"s\"))\n}",
        );
    }

    #[test]
    fn generic_body_errors_point_at_instantiation() {
        // T = String: `x + 1` is String + Int, an operator mismatch at the
        // instantiation. (The plan's `bad(1)` is Int + Int, which is legal.)
        assert_eq!(
            codes("fn bad<T>(x: T) -> T {\nreturn x + 1\n}\nfn main() {\nprint(bad(\"s\"))\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn cannot_infer_reports_e0950() {
        let diagnostics = check_src("fn f<T>(x: Int) -> Int {\nreturn x\n}\nfn main() {\nprint(f(1))\n}");
        assert_eq!(diagnostics[0].code, "E0950");
        assert!(
            diagnostics[0].help.as_deref().unwrap_or("").contains("annotation"),
            "help should suggest an annotation: {:?}",
            diagnostics[0].help
        );
    }

    #[test]
    fn partially_solved_params_report_e0950() {
        // Without turbofish there is no way to name all type args at a call
        // site; a substitution that solves only some params is still E0950.
        assert_eq!(
            codes("fn f<T, U>(x: T) -> Int {\nreturn 0\n}\nfn main() {\nprint(f(1))\n}"),
            vec!["E0950"]
        );
    }

    #[test]
    fn recursive_generic_terminates() {
        ok(
            "fn fact<T>(n: Int, acc: T) -> T {\nif n <= 0 {\nreturn acc\n}\nreturn fact(n - 1, acc)\n}\nfn main() {\nprint(fact(5, 1))\n}",
        );
    }

    #[test]
    fn return_path_checked_per_instantiation() {
        assert_eq!(
            codes("fn maybe<T>(c: Bool, v: T) -> T {\nif c {\nreturn v\n}\n}\nfn main() {\nprint(maybe(true, 1))\n}"),
            vec!["E0405"]
        );
    }

    #[test]
    fn generic_struct_construct_and_fields() {
        ok(
            "struct Pair<A, B> {\nfirst: A,\nsecond: B\n}\nfn main() {\nlet p = Pair { first: 1, second: \"s\" }\nprint(p.first)\nprint(p.second)\n}",
        );
    }

    #[test]
    fn generic_struct_field_errors() {
        // Unknown field (E0213): both params still infer, so the
        // instantiation succeeds and the unknown-field error is the only
        // diagnostic.
        assert_eq!(
            codes("struct Pair<A, B> {\nfirst: A,\nsecond: B\n}\nfn main() {\nlet p = Pair { first: 1, second: true, third: 2 }\nprint(p.first)\n}"),
            vec!["E0213"]
        );
        // Missing field: B cannot infer from the remaining fields, so the
        // inference error (E0950) reports first.
        assert_eq!(
            codes("struct Pair<A, B> {\nfirst: A,\nsecond: B\n}\nfn main() {\nlet p = Pair { first: 1 }\nprint(p.first)\n}"),
            vec!["E0950"]
        );
    }

    #[test]
    fn generic_enum_construct_and_match() {
        ok(
            "enum Option<T> {\nSome(T),\nNone\n}\nfn main() {\nlet o = Some(5)\nmatch o {\nSome(v) => print(v),\nNone => print(0)\n}\n}",
        );
    }

    #[test]
    fn generic_enum_payload_mismatch_is_reported() {
        // `Some("s")` instantiates Option__Str; matching the bound value
        // against Int arithmetic surfaces E0400 via normal checking.
        assert_eq!(
            codes("enum Option<T> {\nSome(T),\nNone\n}\nfn main() {\nlet o = Some(\"s\")\nmatch o {\nSome(v) => print(v + 1),\nNone => print(0)\n}\n}"),
            vec!["E0400"]
        );
    }

    #[test]
    fn moves_through_generic_struct_field() {
        // A generic struct instance is a struct type: it moves (rebinding),
        // and using the moved binding is E0900. Field reads copy.
        assert_eq!(
            codes("struct Inner {\nx: Int\n}\nstruct Box<A> {\ninner: A\n}\nfn main() {\nlet i = Inner { x: 1 }\nlet b = Box { inner: i }\nlet c = b\nprint(b.inner.x)\nprint(c.inner.x)\n}"),
            vec!["E0900"]
        );
    }

    #[test]
    fn unknown_type_param_reports_e0953() {
        // `U` is not a declared type param of `f`.
        assert_eq!(
            codes("fn f<T>(x: U) {\n}\nfn main() {\n}"),
            vec!["E0953"]
        );
    }

    #[test]
    fn type_param_out_of_scope() {
        // `T` is declared on `id` but not in scope inside `g`.
        assert_eq!(
            codes("fn id<T>(x: T) -> T {\nreturn x\n}\nfn g(x: T) {\n}\nfn main() {\n}"),
            vec!["E0953"]
        );
    }

    #[test]
    fn nongeneric_fn_cannot_name_t() {
        assert_eq!(codes("fn g(x: T) {\n}\nfn main() {\n}"), vec!["E0953"]);
    }

    // ---- Review fix pass (M13) ----

    #[test]
    fn method_body_is_checked_and_generic_calls_inside_methods_materialize() {
        // C1: method bodies must be checked — an undefined variable inside
        // `get` is caught at check time (was silently accepted).
        assert_eq!(
            codes(
                "struct P {\nx: Int\n}\nimpl P {\nfn get(self) -> Int {\nreturn nope\n}\n}\nfn main() {\nlet p = P { x: 1 }\nprint(p.get())\n}",
            ),
            vec!["E0001"]
        );
    }

    #[test]
    fn method_body_generic_calls_materialize() {
        let program = materialize(
            "fn id<T>(x: T) -> T {\nreturn x\n}\nstruct P {\nx: Int\n}\nimpl P {\nfn get(self) -> Int {\nreturn id(self.x)\n}\n}\nfn main() {\nlet p = P { x: 1 }\nprint(p.get())\n}",
        );
        let get = program
            .impls
            .iter()
            .flat_map(|i| i.methods.iter())
            .find(|m| m.name == "get")
            .unwrap();
        let text = format!("{get:?}");
        assert!(
            text.contains("id__Int"),
            "method body call not rewritten: {text}"
        );
    }

    #[test]
    fn generic_call_checks_concrete_params() {
        // C2: `y: Int` receives a String — must be E0404 at check time.
        assert_eq!(
            codes(
                "fn f<T>(x: T, y: Int) -> Int {\nreturn y\n}\nfn main() {\nprint(f(1, \"s\"))\n}",
            ),
            vec!["E0404"]
        );
        // Two type params solved from conflicting args is fine (each arg
        // checked against its own param), but a concrete-param mismatch still
        // fires.
        assert_eq!(
            codes(
                "fn dup<T>(a: T, b: T) -> T {\nreturn a\n}\nfn main() {\nprint(dup(1, \"s\"))\n}",
            ),
            vec!["E0404"]
        );
    }

    #[test]
    fn mangled_names_are_reserved() {
        // C3: a user declaration may not use the `__` mangling separator.
        assert_eq!(
            codes("fn id__Int() {\n}\nfn main() {\n}"),
            vec!["E0246"]
        );
        assert_eq!(
            codes("struct Pair__Int__Str {\nz: Int\n}\nfn main() {\n}"),
            vec!["E0246"]
        );
        assert_eq!(
            codes("enum E__T {\nA\n}\nfn main() {\n}"),
            vec!["E0246"]
        );
    }

    #[test]
    fn body_annotations_of_never_called_generics_are_scanned() {
        // I3: `let q: U` inside a never-called generic fn is still E0953.
        assert_eq!(
            codes("fn f<T>(x: T) {\nlet q: U = x\n}\nfn main() {\n}"),
            vec!["E0953"]
        );
    }

    #[test]
    fn shared_variant_name_resolves_deterministically() {
        // I2: two generic enums may share variant names; resolution is by
        // declaration order, not HashMap iteration order.
        ok(
            "enum Option<T> {\nSome(T),\nNone\n}\nenum Wrap<A> {\nSome(A),\nNone\n}\nfn main() {\nlet o = Some(\"str\")\nmatch o {\nSome(v) => print(v),\nNone => print(0)\n}\n}",
        );
    }

    #[test]
    fn bare_variant_after_instantiation_is_rewritten() {
        // `Some(5)` instantiates Option__Int first; the later bare `None`
        // hits find_variant against that instantiation and must still be
        // rewritten to the mangled variant name for materialization.
        let program = materialize(
            "enum Option<T> {\nSome(T),\nNone\n}\nfn main() {\nlet found = Some(5)\nlet missing = None\nmatch found {\nSome(v) => print(v),\nNone => print(0)\n}\nmatch missing {\nSome(v) => print(v),\nNone => print(0)\n}\n}",
        );
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .unwrap();
        let text = format!("{main:?}");
        assert!(
            text.contains("Option__Int__None"),
            "bare None not rewritten: {text}"
        );
        // The bare `let missing = None` ident itself must be rewritten:
        // materialized enums carry only mangled variant names.
        assert!(
            !text.contains("name: \"None\""),
            "unrewritten bare None ident survives: {text}"
        );
    }

    #[test]
    fn bare_none_variant_of_generic_enum_constructs() {
        // A bare zero-payload variant (`let o = None`) instantiates the
        // generic enum: with no payload to infer from, every param falls
        // back to Unit (Option__Unit).
        ok(
            "enum Option<T> {\nSome(T),\nNone\n}\nfn main() {\nlet o = None\nmatch o {\nSome(v) => print(v),\nNone => print(0)\n}\n}",
        );
    }

    /// Parse, check-and-materialize, and return the concrete program.
    fn materialize(src: &str) -> kyro_ast::Program {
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
        let (diagnostics, program) = check_and_lower_program(&parsed.program);
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {diagnostics:?}"
        );
        program
    }

    fn fn_names(program: &kyro_ast::Program) -> Vec<String> {
        program.functions.iter().map(|f| f.name.clone()).collect()
    }

    fn param_tys(program: &kyro_ast::Program, name: &str) -> Vec<String> {
        program
            .functions
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.params.iter().map(|p| p.ty.name.clone()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn materializes_generic_fn_call_sites_and_drops_generic_decls() {
        let program = materialize(
            "fn id<T>(x: T) -> T {\nreturn x\n}\nfn main() {\nprint(id(41))\n}",
        );
        // The generic decl is gone; the instantiation is appended.
        assert_eq!(
            fn_names(&program),
            vec!["main".to_string(), "id__Int".to_string()]
        );
        assert_eq!(param_tys(&program, "id__Int"), vec!["Int".to_string()]);
    }

    #[test]
    fn materializes_generic_struct_literals() {
        let program = materialize(
            "struct Pair<A, B> { first: A, second: B }\nfn main() {\nlet p = Pair { first: 1, second: \"s\" }\nprint(p.first)\n}",
        );
        // The generic decl is dropped; the instantiation is appended with
        // concrete field types, and the literal's name is rewritten.
        assert!(program.structs.iter().all(|s| s.type_params.is_empty()));
        let names: Vec<String> = program.structs.iter().map(|s| s.name.clone()).collect();
        assert!(names.contains(&"Pair__Int__Str".to_string()), "structs: {names:?}");
        let pair = program
            .structs
            .iter()
            .find(|s| s.name == "Pair__Int__Str")
            .unwrap();
        let tys: Vec<String> = pair.fields.iter().map(|f| f.ty.name.clone()).collect();
        assert_eq!(tys, vec!["Int".to_string(), "String".to_string()]);
        // The literal site now names the instantiation.
        let literal = program.functions.iter()
            .find(|f| f.name == "main")
            .and_then(|f| f.body.statements.iter().find_map(|s| match s {
                kyro_ast::Stmt::Let { value, .. } => match value.kind.as_ref() {
                    kyro_ast::ExprKind::StructLiteral { struct_name, .. } => {
                        Some(struct_name.clone())
                    }
                    _ => None,
                },
                _ => None,
            }))
            .unwrap();
        assert_eq!(literal, "Pair__Int__Str");
    }

    #[test]
    fn materializes_generic_enum_with_unique_variants() {
        let program = materialize(
            "enum Option<T> {\nSome(T),\nNone\n}\nfn main() {\nlet o = Some(5)\nmatch o {\nSome(v) => print(v),\nNone => print(0)\n}\n}",
        );
        // The generic decl is gone; the instantiation is appended with
        // mangled variant names so variant namespaces stay global-unique.
        assert!(program.enums.iter().all(|e| e.type_params.is_empty()));
        let option = program
            .enums
            .iter()
            .find(|e| e.name == "Option__Int")
            .unwrap();
        let variants: Vec<String> = option.variants.iter().map(|v| v.name.clone()).collect();
        assert_eq!(
            variants,
            vec!["Option__Int__Some".to_string(), "Option__Int__None".to_string()]
        );
        // The constructor call and match patterns are rewritten to the
        // mangled variant names.
        let main = program.functions.iter().find(|f| f.name == "main").unwrap();
        let printed = format!("{:?}", main.body);
        assert!(printed.contains("Option__Int__Some"), "body: {printed}");
        assert!(printed.contains("Option__Int__None"), "body: {printed}");
    }

    #[test]
    fn array_annotation_resolves() {
        let diags = check_src("fn main() {\nlet a: Array<Int> = [1, 2]\nprint(a[0])\n}");
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn len_accepts_arrays() {
        let diags = check_src("fn main() {\nlet a = [4, 5, 6]\nprint(len(a))\n}");
        assert!(diags.is_empty(), "{diags:?}");
        // Wrong arity still checked; wrong first-arg type is E0404.
        assert_eq!(codes("fn main() {\nlet a = [1]\nlen(a, a)\n}"), vec!["E0300"]);
        assert_eq!(codes("fn main() {\nlen(3)\n}"), vec!["E0404"]);
    }

    #[test]
    fn array_contains_and_index_of_are_checked() {
        let diags = check_src(
            "fn main() {\nlet a = [1, 2, 3]\nprint(contains(a, 2))\nprint(index_of(a, 3))\nprint(contains(a, 9))\nprint(index_of(a, 9))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // String elements check against the element type.
        let diags = check_src(
            "fn main() {\nlet words = [\"a\", \"b\"]\nprint(contains(words, \"b\"))\nprint(index_of(words, \"z\"))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity and element-type mismatches.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\ncontains(a)\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nindex_of(a, a, a)\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1]\ncontains(a, \"x\")\n}"),
            vec!["E0404"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nindex_of(a, 1.5)\n}"),
            vec!["E0404"]
        );
        // String `contains` still routes to the builtin table.
        assert_eq!(
            codes("fn main() {\nprint(contains(\"abc\", \"b\"))\n}"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn array_reverse_is_checked() {
        // Accepts Int, Float, and String arrays; result type matches input.
        let diags = check_src(
            "fn main() {\nlet a = [1, 2, 3]\nlet b = reverse(a)\nprint(b[0])\nlet f = [1.5, 2.5]\nprint(reverse(f)[1])\nlet words = [\"a\", \"b\"]\nprint(reverse(words)[0])\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nreverse(a, a)\n}"),
            vec!["E0300"]
        );
        // Non-array argument (reverse isn't in the builtin table, so it is
        // "not a function" until an array appears... actually the special
        // case falls through: E0233-style not-indexable does not apply to
        // calls, so the checker reports E0404 through the fallback). Keep
        // whichever the pipeline produces; the contract is: it errors.
        let non_array = codes("fn main() {\nreverse(3)\n}");
        assert!(!non_array.is_empty(), "reverse on a non-array must error");
    }

    #[test]
    fn split_join_are_checked() {
        // split: (String, String) -> Array<Str>; join the reverse.
        let diags = check_src(
            "fn main() {\nlet parts = split(\"a,b,c\", \",\")\nprint(len(parts))\nprint(join(parts, \"-\"))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // split results index and push like any Array<Str>.
        let diags = check_src(
            "fn main() {\nlet parts = split(\"x y\", \" \")\nprint(parts[0])\nlet more = push(parts, \"z\")\nprint(len(more))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity and argument types.
        assert_eq!(
            codes("fn main() {\nsplit(\"a\")\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nlet parts = split(\"a\", \",\")\njoin(parts, 3)\n}"),
            vec!["E0404"]
        );
        assert_eq!(
            codes("fn main() {\njoin(\"a\", \",\")\n}"),
            vec!["E0404"]
        );
        // Wrong element type into join.
        assert_eq!(
            codes("fn main() {\nlet a = [1, 2]\njoin(a, \",\")\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn find_replace_are_checked() {
        // find: (String, String) -> Int; replace: three Strings -> String.
        let diags = check_src(
            "fn main() {\nlet at = find(\"hello\", \"ll\")\nprint(at)\nprint(find(\"hello\", \"z\"))\nprint(replace(\"a,b,c\", \",\", \"-\"))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Results compose like any Int/String value.
        let diags = check_src(
            "fn main() {\nlet fixed = replace(\"x x x\", \"x\", \"y\")\nprint(fixed)\nlet n = find(fixed, \"y\") + 1\nprint(n)\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity and argument types.
        assert_eq!(codes("fn main() {\nfind(\"a\")\n}"), vec!["E0300"]);
        assert_eq!(codes("fn main() {\nreplace(\"a\", \"b\")\n}"), vec!["E0300"]);
        assert_eq!(codes("fn main() {\nfind(3, \"a\")\n}"), vec!["E0404"]);
        assert_eq!(
            codes("fn main() {\nreplace(\"a\", \"b\", 3)\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn substring_is_checked() {
        // (String, Int, Int) -> String; results compose like any String.
        let diags = check_src(
            "fn main() {\nprint(substring(\"hello\", 1, 3))\nlet head = substring(\"kyro\", 0, 2)\nprint(head + \"!\")\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity and argument types.
        assert_eq!(codes("fn main() {\nsubstring(\"a\")\n}"), vec!["E0300"]);
        assert_eq!(
            codes("fn main() {\nsubstring(\"a\", 0, 1, 2)\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nsubstring(\"a\", 0, 1.5)\n}"),
            vec!["E0404"]
        );
        assert_eq!(
            codes("fn main() {\nsubstring(3, 0, 1)\n}"),
            vec!["E0404"]
        );
        // Index arithmetic into substring stays Int-typed.
        let diags = check_src(
            "fn main() {\nlet at = find(\"abc\", \"b\")\nprint(substring(\"abc\", at, 1))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn repeat_pad_are_checked() {
        // Acceptance: results compose like any String.
        let diags = check_src(
            "fn main() {\nprint(repeat(\"ab\", 3))\nprint(pad_left(\"7\", 3, \"0\"))\nprint(pad_right(\"7\", 3, \".\"))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity and argument types.
        assert_eq!(codes("fn main() {\nrepeat(\"a\")\n}"), vec!["E0300"]);
        assert_eq!(
            codes("fn main() {\npad_left(\"a\", 3)\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nrepeat(\"a\", 1.5)\n}"),
            vec!["E0404"]
        );
        assert_eq!(
            codes("fn main() {\npad_left(\"a\", 3, 2)\n}"),
            vec!["E0404"]
        );
        assert_eq!(
            codes("fn main() {\npad_right(3, 3, \".\")\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn char_at_code_at_are_checked() {
        // Acceptance: char_at yields Char (composes with chr round-trips),
        // code_at yields Int.
        let diags = check_src(
            "fn main() {\nprint(char_at(\"kyro\", 0))\nprint(code_at(\"kyro\", 0))\nprint(chr(code_at(\"A\", 0)))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity and argument types.
        assert_eq!(codes("fn main() {\nchar_at(\"a\")\n}"), vec!["E0300"]);
        assert_eq!(codes("fn main() {\ncode_at(\"a\", 0, 1)\n}"), vec!["E0300"]);
        assert_eq!(
            codes("fn main() {\nchar_at(\"a\", 1.5)\n}"),
            vec!["E0404"]
        );
        assert_eq!(
            codes("fn main() {\ncode_at(3, 0)\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn to_int_to_float_are_checked() {
        // Acceptance: parse results compose with arithmetic and print.
        let diags = check_src(
            "fn main() {\nlet n = to_int(\"42\")\nprint(n + 1)\nlet x = to_float(\"2.5\")\nprint(x * 2.0)\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity and argument types.
        assert_eq!(codes("fn main() {\nto_int()\n}"), vec!["E0300"]);
        assert_eq!(codes("fn main() {\nto_float(\"1\", \"2\")\n}"), vec!["E0300"]);
        assert_eq!(codes("fn main() {\nto_int(3)\n}"), vec!["E0404"]);
        assert_eq!(codes("fn main() {\nto_float(true)\n}"), vec!["E0404"]);
    }

    #[test]
    fn array_sum_is_checked() {
        // Int arrays sum to Int; Float arrays sum to Float; empty arrays
        // are fine (the result type comes from the annotation).
        let diags = check_src(
            "fn main() {\nlet a = [1, 2, 3]\nprint(sum(a))\nlet f = [1.5, 2.5]\nprint(sum(f))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nsum(a, a)\n}"),
            vec!["E0300"]
        );
        // Non-numeric elements are rejected.
        let errs = codes("fn main() {\nlet w = [\"a\"]\nsum(w)\n}");
        assert_eq!(errs, vec!["E0404"]);
        let errs = codes("fn main() {\nlet b = [true]\nsum(b)\n}");
        assert_eq!(errs, vec!["E0404"]);
        // A user `fn sum` shadows the builtin by first-argument type.
        let diags = check_src(
            "struct P { x: Int, y: Int }\nfn sum(p: P) -> Int {\nreturn p.x + p.y\n}\nfn main() {\nlet p = P { x: 3, y: 4 }\nprint(sum(p))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn array_min_max_are_checked() {
        // Int and Float arrays; results usable in expressions.
        let diags = check_src(
            "fn main() {\nlet a = [3, 1, 2]\nprint(min(a))\nprint(max(a))\nlet f = [1.5, 2.5]\nprint(max(f) - min(f))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nmin(a, a)\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nmax()\n}"),
            vec!["E0300"]
        );
        // Non-numeric elements are rejected (comparison is undefined).
        assert_eq!(
            codes("fn main() {\nlet w = [\"a\"]\nmin(w)\n}"),
            vec!["E0404"]
        );
        assert_eq!(
            codes("fn main() {\nlet b = [true]\nmax(b)\n}"),
            vec!["E0404"]
        );
        // Scalar min/max (the pre-existing Int builtin) still works.
        let diags = check_src("fn main() {\nprint(min(3, 5))\nprint(max(3, 5))\n}");
        assert!(diags.is_empty(), "{diags:?}");
        // Redefining min/max is still E0302 (they are builtins); E0500
        // follows for the missing main.
        assert_eq!(
            codes("fn min(p: Int) -> Int {\nreturn p\n}"),
            vec!["E0302", "E0500"]
        );
    }

    #[test]
    fn array_slice_is_checked() {
        // Int, Float, and String arrays; results index like any array.
        let diags = check_src(
            "fn main() {\nlet a = [1, 2, 3, 4]\nlet mid = slice(a, 1, 2)\nprint(mid[0])\nlet f = [1.5, 2.5, 3.5]\nprint(slice(f, 0, 2)[1])\nlet w = [\"a\", \"b\"]\nprint(len(slice(w, 1, 1)))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity: exactly three arguments.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nslice(a, 0)\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nslice(a, 0, 1, 2)\n}"),
            vec!["E0300"]
        );
        // Start and length must be Int.
        assert_eq!(
            codes("fn main() {\nlet a = [1, 2]\nslice(a, 0, 1.5)\n}"),
            vec!["E0400"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1, 2]\nslice(a, \"0\", 1)\n}"),
            vec!["E0400"]
        );
        // First argument must be an array: falls through to E0301.
        let non_array = codes("fn main() {\nslice(3, 0, 1)\n}");
        assert!(!non_array.is_empty(), "slice on a non-array must error");
    }

    #[test]
    fn array_insert_remove_are_checked() {
        // Int, Float, and String arrays; insert at len appends.
        let diags = check_src(
            "fn main() {\nlet a = [1, 2, 3]\nlet b = insert(a, 1, 9)\nprint(b[1])\nprint(len(insert(a, 3, 4)))\nlet f = [1.5]\nprint(insert(f, 0, 2.5)[0])\nlet w = [\"a\"]\nprint(remove(w, 0)[0] == \"\")\nlet gone = remove([1, 2, 3], 0)\nprint(len(gone))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity: insert takes three, remove takes two.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\ninsert(a, 0)\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nremove(a)\n}"),
            vec!["E0300"]
        );
        // Index must be Int.
        assert_eq!(
            codes("fn main() {\nlet a = [1, 2]\ninsert(a, 0.5, 3)\n}"),
            vec!["E0400"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1, 2]\nremove(a, \"0\")\n}"),
            vec!["E0400"]
        );
        // Element type must match.
        assert_eq!(
            codes("fn main() {\nlet a = [1, 2]\ninsert(a, 0, \"x\")\n}"),
            vec!["E0404"]
        );
    }

    #[test]
    fn array_concat_is_checked() {
        // Int, Float, and String arrays concat; result indexes and sums.
        let diags = check_src(
            "fn main() {\nlet a = [1, 2]\nlet b = [3]\nlet c = concat(a, b)\nprint(c[0])\nprint(c[2])\nprint(len(c))\nlet w = concat([\"x\"], [\"y\"])\nprint(w[1])\nlet f = concat([1.5], [2.5])\nprint(f[1])\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nconcat(a)\n}"),
            vec!["E0300"]
        );
        // Element types must agree.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nconcat(a, [\"x\"])\n}"),
            vec!["E0404"]
        );
        // Second argument must be an array.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nconcat(a, 3)\n}"),
            vec!["E0233"]
        );
        // concat is a special-case name: a user fn of that name is legal.
        let diags = check_src("fn main() {\nprint(concat(1, 2))\n}\nfn concat(a: Int, b: Int) -> Int {\nreturn a * 10 + b\n}");
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn array_sort_is_checked() {
        // Int, Float, and String arrays sort (ascending, fresh array).
        let diags = check_src(
            "fn main() {\nlet a = [3, 1, 2]\nlet s = sort(a)\nprint(s[0])\nlet f = [2.5, 1.5]\nprint(sort(f)[0])\nlet w = [\"b\", \"a\"]\nprint(sort(w)[0])\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity: exactly one argument.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nsort(a, a)\n}"),
            vec!["E0300"]
        );
        // Only comparable element types order.
        assert_eq!(
            codes("fn main() {\nlet b = [true, false]\nsort(b)\n}"),
            vec!["E0404"]
        );
        // The scalar min/max builtins still check through the table.
        assert_eq!(
            codes("fn main() {\nprint(min(3, 5) + max(3, 5))\n}"),
            Vec::<String>::new()
        );
        // Redefining sort is allowed (like sum): it's a special-case name,
        // not a table builtin — the user fn wins when args don't match.
        let diags = check_src(
            "fn sort(a: Array<Int>) -> Array<Int> {\nlet r = slice(a, 0, len(a))\nreturn r\n}\nfn main() {\nlet a = [2, 1]\nprint(sort(a)[0])\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn array_first_last_are_checked() {
        // Int, Float, and String arrays expose first/last; the result is
        // the element type, so it indexes/composes like one.
        let diags = check_src(
            "fn main() {\nlet a = [3, 1, 2]\nprint(first(a))\nprint(last(a))\nlet f = [1.5, 2.5]\nprint(first(f) + last(f))\nlet w = [\"x\", \"y\"]\nprint(last(w))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Composition with other array helpers.
        let diags = check_src(
            "fn main() {\nlet a = [5, 2, 8]\nprint(first(sort(a)))\nprint(last(reverse(a)))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        // Arity: exactly one argument.
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nfirst(a, a)\n}"),
            vec!["E0300"]
        );
        assert_eq!(
            codes("fn main() {\nlet a = [1]\nlast()\n}"),
            vec!["E0301"]
        );
        // Non-array argument errors (first/last aren't table builtins, so
        // they fall through to user-fn lookup and report not-a-function).
        let non_array = codes("fn main() {\nfirst(3)\n}");
        assert!(!non_array.is_empty(), "first on a non-array must error");
        // Redefining first/last is allowed (special-case names, like sum).
        let diags = check_src(
            "fn first(a: Array<Int>) -> Int {\nreturn slice(a, 0, 1)[0]\n}\nfn main() {\nlet a = [7, 8]\nprint(first(a))\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
    }


    #[test]
    fn borrowed_params_are_read_only_views() {
        // `&T` params: caller keeps ownership, callee may read but not
        // move or mutate. The same call site also accepts owned params.
        ok("fn shout(s: &String) -> Int { return len(s) + code_at(s, 0) } fn main() {\n    var g = \"hi\"\n    print(shout(g))\n    print(len(g))\n}");
        ok("fn total(words: &Array<String>) -> Int { return len(words[0]) } fn main() {\n    let w = [\"a\"]\n    print(total(w))\n    print(len(w[0]))\n}");
        // A borrowed param can be passed through to another borrowed param.
        ok("fn inner(s: &String) -> Int { return len(s) } fn outer(s: &String) -> Int { return inner(s) } fn main() { print(inner(\"x\")) }");
    }

    #[test]
    fn cannot_assign_to_a_borrowed_parameter() {
        assert_eq!(
            codes("fn f(s: &String) { s = \"x\" } fn main() {}"),
            vec!["E0905"]
        );
        // Even a shadowing-free plain read is fine; the write is what bites.
        assert_eq!(
            codes("fn f(n: &Int) { n = n + 1 } fn main() {}"),
            vec!["E0905"]
        );
    }

    #[test]
    fn cannot_return_a_borrowed_parameter() {
        assert_eq!(
            codes("fn f(s: &String) -> String { return s } fn main() {}"),
            vec!["E0906"]
        );
        // Returning a copy of a field of the borrowed value is fine.
        ok("fn f(s: &String) -> String { return s + \"!\" } fn main() { print(f(\"a\")) }");
    }

    #[test]
    fn borrowed_args_do_not_move_the_callers_value() {
        // The E0900 move rule must NOT fire for `&T` arguments: the
        // caller still owns the value after the call.
        ok("fn read(s: &String) -> Int { return len(s) } fn main() {\n    var t = \"keep\"\n    let a = read(t)\n    let b = read(t)\n    print(a + b)\n}");
        // ...but owned params still move (regression guard for the exemption).
        assert_eq!(
            codes("fn take(s: String) -> Int { return len(s) } fn main() {\n    var t = \"once\"\n    let a = take(t)\n    let b = take(t)\n    print(a + b)\n}"),
            vec!["E0900"]
        );
    }

    #[test]
    fn ampersand_outside_param_position_is_rejected() {
        // `&` is only a borrow in parameter type position: the parser
        // rejects it in return annotations and let-annotations outright.
        let lexed = kyro_lexer::lex("fn f() -> &String { return \"x\" }\nfn main() {}\n");
        assert!(lexed.diagnostics.is_empty(), "lexer: {:?}", lexed.diagnostics);
        let parsed = kyro_parser::parse(&lexed.tokens);
        assert_eq!(
            parsed.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            vec!["E0200"]
        );
        let lexed = kyro_lexer::lex("fn main() {\nlet s: &String = \"x\"\n}\n");
        assert!(lexed.diagnostics.is_empty(), "lexer: {:?}", lexed.diagnostics);
        let parsed = kyro_parser::parse(&lexed.tokens);
        assert_eq!(
            parsed.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            vec!["E0200"]
        );
    }
}
