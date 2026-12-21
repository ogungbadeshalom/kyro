//! The Kyro syntax tree.
//!
//! Every node carries a span so later stages can point at real source. The tree
//! is untyped: resolving names and checking types is a separate stage.

#![forbid(unsafe_code)]

use kyro_diagnostics::Span;

#[derive(Clone, Debug)]
pub struct Program {
    /// `import name` declarations, in source order. Resolution to files
    /// happens in the loader, not the parser.
    pub imports: Vec<ImportDecl>,
    /// `extern fn` declarations, in source order (Phase 0 FFI).
    pub externs: Vec<ExternDecl>,
    pub functions: Vec<FnDecl>,
    pub structs: Vec<StructDecl>,
    pub enums: Vec<EnumDecl>,
    /// `impl` blocks (M11): methods attached to a struct or enum type.
    pub impls: Vec<ImplBlock>,
    pub span: Span,
}

/// One `import name` line at the top of a file.
#[derive(Clone, Debug)]
pub struct ImportDecl {
    pub name: String,
    pub name_span: Span,
}

/// One `extern fn` declaration: a host function (C ABI) the compiled
/// program calls at link time. No body — the symbol comes from a linked
/// static library (e.g. `kd_*` from kyro-desktop).
#[derive(Clone, Debug)]
pub struct ExternDecl {
    pub name: String,
    pub name_span: Span,
    /// Parameters in order. `String` maps one-way to `const char*`.
    pub params: Vec<Param>,
    /// Return type; `None` means Unit (C `void`).
    pub return_type: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ImplBlock {
    /// The struct or enum the methods attach to.
    pub type_name: String,
    pub type_span: Span,
    /// Methods in declaration order. The first parameter of each is the
    /// implicit `self` receiver.
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub name: String,
    pub name_span: Span,
    /// Type parameters in declaration order (empty for non-generic).
    pub type_params: Vec<String>,
    /// Variants in declaration order. Positional payloads (M10).
    pub variants: Vec<VariantDecl>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct VariantDecl {
    pub name: String,
    pub name_span: Span,
    /// Payload types in order; empty for a plain variant.
    pub payload_types: Vec<TypeExpr>,
    pub span: Span,
}

/// One arm of a `match`: `Pattern [if condition] => expression`. A guard
/// makes the arm conditional: when the pattern matches but the guard is
/// false, matching continues with the later arms.
#[derive(Clone, Debug)]
pub struct MatchArm {
    pub pattern: Pattern,
    /// `pattern if guard => body`; `None` when the arm has no guard.
    pub guard: Option<Expr>,
    pub body: Expr,
}

#[derive(Clone, Debug)]
pub enum Pattern {
    /// `VariantName` (zero-payload) or `VariantName(a, b)`.
    Variant {
        name: String,
        name_span: Span,
        /// Pattern idents for the payload, in order.
        bindings: Vec<(String, Span)>,
        span: Span,
    },
    /// `_` catch-all.
    Wildcard {
        span: Span,
    },
}

impl Pattern {
    pub fn span(&self) -> Span {
        match self {
            Pattern::Variant { span, .. } => *span,
            Pattern::Wildcard { span } => *span,
        }
    }
}

#[derive(Clone, Debug)]
pub struct StructDecl {
    pub name: String,
    pub name_span: Span,
    /// Type parameters in declaration order (empty for non-generic).
    pub type_params: Vec<String>,
    /// Fields in declaration order; each must be a base type.
    pub fields: Vec<StructField>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct StructField {
    pub name: String,
    pub name_span: Span,
    pub ty: TypeExpr,
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: String,
    pub name_span: Span,
    /// Type parameters in declaration order (empty for non-generic).
    pub type_params: Vec<String>,
    pub params: Vec<Param>,
    pub return_type: Option<TypeExpr>,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub name_span: Span,
    pub ty: TypeExpr,
    pub span: Span,
}

/// A type as written in source. Validated by the type checker, not the parser.
#[derive(Clone, Debug)]
pub struct TypeExpr {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub statements: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ElseBranch {
    Block(Block),
    If(Box<Stmt>),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let {
        mutable: bool,
        name: String,
        name_span: Span,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
    },
    Assign {
        name: String,
        name_span: Span,
        value: Expr,
        span: Span,
    },
    /// Construct a struct: `let p = Point { x: 1, y: 2 }`.
    StructLiteral {
        struct_name: String,
        struct_span: Span,
        /// Field name, value pairs in source order.
        fields: Vec<(String, Span, Expr)>,
        span: Span,
    },
    /// Pattern-match statement/expression: `match s { ... }`.
    /// (M10: match is an expression; this statement form is unused and
    /// was replaced by ExprKind::Match.)
    Match {
        target: Expr,
        arms: Vec<MatchArm>,
        span: Span,
    },
    Expr(Expr),
    Return {
        value: Option<Expr>,
        span: Span,
    },
    If {
        condition: Expr,
        then_block: Block,
        else_branch: Option<ElseBranch>,
        span: Span,
    },
    While {
        condition: Expr,
        body: Block,
        span: Span,
    },
    For {
        /// The loop variable; immutable and scoped to `body`.
        name: String,
        name_span: Span,
        start: Expr,
        end: Expr,
        /// Exclusive: `for i in 0..3` yields 0, 1, 2.
        body: Block,
        span: Span,
    },
    Loop {
        /// Unbounded; only `break` exits.
        body: Block,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
}

impl Stmt {
    pub fn span(&self) -> Span {
        match self {
            Stmt::Let { span, .. }
            | Stmt::Assign { span, .. }
            | Stmt::StructLiteral { span, .. }
            | Stmt::Match { span, .. }
            | Stmt::Return { span, .. }
            | Stmt::If { span, .. }
            | Stmt::While { span, .. }
            | Stmt::For { span, .. }
            | Stmt::Loop { span, .. }
            | Stmt::Break { span }
            | Stmt::Continue { span } => *span,
            Stmt::Expr(expr) => expr.span(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

impl UnaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnaryOp::Neg => "-",
            UnaryOp::Not => "!",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl BinaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
            BinaryOp::Eq => "==",
            BinaryOp::Ne => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Ge => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: Box<ExprKind>,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int {
        value: i64,
        span: Span,
    },
    Float {
        value: f64,
        span: Span,
    },
    Bool {
        value: bool,
        span: Span,
    },
    Str {
        value: String,
        span: Span,
    },
    Char {
        value: char,
        span: Span,
    },
    Ident {
        name: String,
        span: Span,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        span: Span,
    },
    Call {
        callee: String,
        callee_span: Span,
        args: Vec<Expr>,
        span: Span,
    },
    /// Field read: `p.x` (also works chained: `a.b.c`).
    Field {
        target: Box<Expr>,
        field: String,
        field_span: Span,
        span: Span,
    },
    /// Construct a struct: `Point { x: 1, y: 2 }`.
    StructLiteral {
        struct_name: String,
        struct_span: Span,
        /// Field name, value pairs in source order.
        fields: Vec<(String, Span, Expr)>,
        span: Span,
    },
    /// Construct an enum variant: `Circle(2.0)` or bare `Point`.
    Constructor {
        enum_name: String,
        enum_span: Span,
        variant_name: String,
        variant_span: Span,
        /// Payload expressions in order.
        args: Vec<Expr>,
        span: Span,
    },
    /// Pattern-match expression: `match target { Pattern => expr, ... }`.
    Match {
        target: Box<Expr>,
        arms: Vec<MatchArm>,
        span: Span,
    },
    /// Array literal: `[1, 2, 3]`.
    Array {
        elements: Vec<Expr>,
        span: Span,
    },
    /// Index read: `arr[i]`.
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
        span: Span,
    },
    /// Method call: `receiver.method(args)` (M11).
    MethodCall {
        receiver: Box<Expr>,
        method: String,
        method_span: Span,
        args: Vec<Expr>,
        span: Span,
    },
    /// Field write: `p.x = 3` as a statement.
    FieldAssign {
        target_name: String,
        target_name_span: Span,
        field: String,
        field_span: Span,
        value: Expr,
        span: Span,
    },
    Group {
        inner: Box<Expr>,
        span: Span,
    },
}

impl Expr {
    pub fn new(kind: ExprKind) -> Expr {
        Expr {
            kind: Box::new(kind),
        }
    }

    pub fn span(&self) -> Span {
        self.kind.span()
    }
}

impl ExprKind {
    pub fn span(&self) -> Span {
        match self {
            ExprKind::Int { span, .. }
            | ExprKind::Float { span, .. }
            | ExprKind::Bool { span, .. }
            | ExprKind::Str { span, .. }
            | ExprKind::Char { span, .. }
            | ExprKind::Ident { span, .. }
            | ExprKind::Unary { span, .. }
            | ExprKind::Binary { span, .. }
            | ExprKind::Call { span, .. }
            | ExprKind::Field { span, .. }
            | ExprKind::StructLiteral { span, .. }
            | ExprKind::Constructor { span, .. }
            | ExprKind::Match { span, .. }
            | ExprKind::Array { span, .. }
            | ExprKind::Index { span, .. }
            | ExprKind::MethodCall { span, .. }
            | ExprKind::Group { span, .. } => *span,
            ExprKind::FieldAssign { span, .. } => *span,
        }
    }
}
