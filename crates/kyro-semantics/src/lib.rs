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
    ("len", &[Type::String], Type::Int),
];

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
            Type::Enum(i) => tables.1[i].name.clone(),            Type::Unknown => "Unknown".to_string(),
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
        declared_type_params: HashMap::new(),
        instantiated_fns: HashMap::new(),
        instantiated_types: HashMap::new(),
        pending_instantiations: Vec::new(),
        substitution: HashMap::new(),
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
    params: Vec<(String, Type)>,
    ret: Type,
    name_span: Span,
    ret_span: Option<Span>,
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
    pending: Vec<&'a FnDecl>,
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
    /// Declared type-param lists by generic base name (structs, enums, fns).
    declared_type_params: HashMap<String, Vec<String>>,
    /// Mangled names of instantiations already checked (dedup).
    instantiated_fns: HashMap<String, ()>,
    /// Mangled type names -> concrete table index (dedup).
    instantiated_types: HashMap<String, usize>,
    /// Instantiations queued during a call, drained after concrete checking.
    pending_instantiations: Vec<PendingInstantiation>,
    /// Type-param name -> concrete type, active while checking one
    /// instantiation's body.
    substitution: HashMap<String, Type>,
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
            if !struct_decl.type_params.is_empty() {
                self.generic_structs
                    .insert(struct_decl.name.clone(), symbolic_fields(&struct_decl.fields));
                self.declared_type_params
                    .insert(struct_decl.name.clone(), struct_decl.type_params.clone());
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
            if !enum_decl.type_params.is_empty() {
                self.generic_enums
                    .insert(enum_decl.name.clone(), symbolic_variants(&enum_decl.variants));
                self.declared_type_params
                    .insert(enum_decl.name.clone(), enum_decl.type_params.clone());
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

        // Pass 1: signatures, so calls may appear before declarations.
        for function in &program.functions {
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
                params.push((param.name.clone(), ty));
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
            self.pending.push(function);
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
                    params.push((param.name.clone(), ty));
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
                self.pending.push(method);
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

        // Pass 3: bodies.
        let pending = std::mem::take(&mut self.pending);
        for function in pending {
            self.check_function(function);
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
            params.push((param.name.clone(), ty));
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
            for (name, ty) in &signature.params {
                self.declare(
                    name,
                    Binding {
                        ty: *ty,
                        mutable: false,
                        moved: false,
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

        if !self.instantiated_fns.contains_key(&mangled) {
            self.instantiated_fns.insert(mangled.clone(), ());
            self.pending_instantiations.push(PendingInstantiation {
                base: callee.to_string(),
                mangled,
                substitution,
            });
        }
        ret
    }

    fn check_function(&mut self, function: &'a FnDecl) {
        let Some(signature) = self.functions.get(function.name.as_str()).cloned() else {
            return;
        };
        self.current_function = function.name.as_str().to_string();
        self.current_return = signature.ret;

        self.scopes.push(HashMap::new());
        for (name, ty) in &signature.params {
            self.declare(
                name,
                Binding {
                    ty: *ty,
                    mutable: false,
                    moved: false,
                },
            );
        }
        self.check_block(&function.body);
        self.scopes.pop();

        if signature.ret.is_value() && !block_always_returns(&function.body) {
            self.error_with_help(
                "E0405",
                format!(
                    "function `{}` must return `{}` on every path",
                    function.name,
                    signature.ret.name()
                ),
                function.name_span,
                "add a `return` at the end of the function or an `else` branch",
            );
        }
    }

    fn resolve_type(&mut self, annotated: &TypeExpr) -> Type {
        if let Some(concrete) = self.substitution.get(annotated.name.as_str()) {
            return *concrete;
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
                self.error_with_help(
                    "E0406",
                    format!("unknown type `{}`", annotated.name),
                    annotated.span,
                    "Kyro types are `Int`, `Float`, `Bool`, `String`, `Char`, `Unit`, a declared struct name, or a declared enum name",
                );
                Type::Unknown
            }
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
    /// variant index within that enum.
    fn find_generic_variant(&self, name: &str) -> Option<(String, usize)> {
        for (base, variants) in &self.generic_enums {
            if let Some(variant_index) =
                variants.iter().position(|(variant, _)| variant == name)
            {
                return Some((base.clone(), variant_index));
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
                self.declare(
                    name,
                    Binding {
                        ty: binding_ty,
                        mutable: *mutable,
                        moved: false,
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
                        if !binding.mutable {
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
                        return Type::Enum(enum_index);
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
            Add => matches!((left, right), (Int, Int) | (Float, Float) | (String, String)),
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
            Add | Sub | Mul | Div | Rem | And | Or => left,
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

        // Struct arguments move into the call (ADR-0005); copy-type
        // arguments do not. Marked after type checking so an argument
        // expression's own errors are reported first.
        for (arg, arg_ty) in args.iter().zip(&arg_types) {
            if let ExprKind::Ident { name, .. } = arg.kind.as_ref() {
                if Self::moves(*arg_ty) {
                    self.mark_moved(name);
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

        for ((arg, arg_ty), (_, param_ty)) in args.iter().zip(&arg_types).zip(&signature.params) {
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

        signature.ret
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
        for (arg, (_, param_ty)) in args.iter().zip(declared) {
            let arg_ty = self.check_expr(arg);
            if !compatible(*param_ty, arg_ty) {
                self.error(
                    "E0404",
                    format!(
                        "argument of `{type_name}.{method}` expects `{}`, found `{}`",
                        param_ty.name(),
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

    /// Struct and enum types move; the six built-in types copy. `Unknown`
    /// copies so an earlier error does not cascade into spurious move errors.
    fn moves(ty: Type) -> bool {
        matches!(ty, Type::Struct(_) | Type::Enum(_))
    }

    /// Record that `name`'s struct value moved away from here. Copy-type
    /// bindings are left untouched, so ordinary programs are unaffected.
    fn mark_moved(&mut self, name: &str) {
        if let Some(binding) = self.lookup_mut(name) {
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
        // Method clashing with a free function of the same desugared name.
        assert_eq!(
            codes("struct R { w: Float }\n\nfn R__area(self: R) -> Float {\n    return self.w\n}\n\nimpl R {\n    fn area(self) -> Float {\n        return self.w\n    }\n}\n\nfn main() {}"),
            vec!["E0244"]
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
    print(len(\"Kyro\"))
}");
    }

    #[test]
    fn builtin_arity_is_checked() {
        assert_eq!(codes("fn main() {\nmin(1)\n}"), vec!["E0300"]);
        assert_eq!(codes("fn main() {\nabs(1, 2)\n}"), vec!["E0300"]);
    }

    #[test]
    fn builtin_argument_types_are_checked() {
        assert_eq!(codes("fn main() {\nabs(-1.5)\n}"), vec!["E0404"]);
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
}
