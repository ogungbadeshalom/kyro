//! Recursive-descent parser with a Pratt expression parser.
//!
//! Statements are newline-terminated. Newlines are ignored inside parentheses
//! and directly after a binary operator, so an expression may wrap onto the next
//! line without a continuation marker.

#![forbid(unsafe_code)]

use kyro_ast::{
    BinaryOp, Block, ElseBranch, EnumDecl, ExternDecl, Expr, ExprKind, FnDecl, ImplBlock,
    ImportDecl, MatchArm, Param, Pattern, Program, Stmt, StructDecl, StructField, TypeExpr,
    UnaryOp, VariantDecl,
};
use kyro_diagnostics::{Diagnostic, Span};
use kyro_lexer::{Token, TokenKind};

pub struct ParseOutput {
    pub program: Program,
    pub diagnostics: Vec<Diagnostic>,
}

mod load;
pub use load::{load, load_entry, LoadOutput};

pub fn parse(tokens: &[Token]) -> ParseOutput {
    let mut parser = Parser {
        tokens,
        pos: 0,
        diagnostics: Vec::new(),
    };
    let program = parser.program();
    ParseOutput {
        program,
        diagnostics: parser.diagnostics,
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &'a Token {
        let last = self.tokens.len().saturating_sub(1);
        &self.tokens[self.pos.min(last)]
    }

    fn peek_kind(&self) -> TokenKind {
        self.peek().kind
    }

    fn peek_at(&self, n: usize) -> TokenKind {
        self.tokens
            .get(self.pos + n)
            .map(|t| t.kind)
            .unwrap_or(TokenKind::Eof)
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.peek_kind() == kind
    }

    fn bump(&mut self) -> Token {
        let token = self.peek().clone();
        let last = self.tokens.len().saturating_sub(1);
        if self.pos < last {
            self.pos += 1;
        }
        token
    }

    fn eat(&mut self, kind: TokenKind) -> Option<Token> {
        if self.at(kind) {
            Some(self.bump())
        } else {
            None
        }
    }

    fn expect(&mut self, kind: TokenKind, what: &str) -> Option<Token> {
        if self.at(kind) {
            Some(self.bump())
        } else {
            self.unexpected(what);
            None
        }
    }

    fn unexpected(&mut self, expected: &str) {
        let token = self.peek();
        let message = format!("expected {}, found {}", expected, describe(token));
        self.error("E0200", message, token.span);
    }

    fn error(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics
            .push(Diagnostic::error(code, message, span));
    }

    fn skip_newlines(&mut self) {
        while self.at(TokenKind::Newline) {
            self.bump();
        }
    }

    /// Consume newlines if the next non-newline token is `kind`.
    fn newlines_before(&mut self, kind: TokenKind) -> bool {
        if self.at(kind) {
            return true;
        }
        let mut skipped = 0;
        while self.peek_at(skipped) == TokenKind::Newline {
            skipped += 1;
        }
        if skipped > 0 && self.peek_at(skipped) == kind {
            for _ in 0..skipped {
                self.bump();
            }
            true
        } else {
            false
        }
    }

    fn synchronize(&mut self) {
        let mut depth = 0usize;
        while !self.at(TokenKind::Eof) {
            match self.peek_kind() {
                TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    self.bump();
                    if depth == 0 {
                        break;
                    }
                }
                TokenKind::Newline if depth == 0 => {
                    self.bump();
                    break;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// At the top level only `fn` starts a declaration, so skip to the next one.
    fn synchronize_top(&mut self) {
        while !self.at(TokenKind::Fn) && !self.at(TokenKind::Eof) {
            self.bump();
        }
    }

    fn program(&mut self) -> Program {
        let start = self.peek().span;
        let mut imports = Vec::new();
        let mut externs = Vec::new();
        let mut functions = Vec::new();
        let mut structs = Vec::new();
        let mut enums = Vec::new();
        let mut impls = Vec::new();
        self.skip_newlines();
        while !self.at(TokenKind::Eof) {
            let before = self.pos;
            if self.at(TokenKind::Import) {
                if !functions.is_empty() || !structs.is_empty() || !enums.is_empty() || !impls.is_empty() {
                    self.error("E0200", "`import` must appear before other items", self.peek().span);
                    self.synchronize_top();
                } else if let Some(import) = self.import_decl() {
                    imports.push(import);
                } else {
                    self.synchronize_top();
                }
            } else if self.at(TokenKind::Extern) {
                if let Some(extern_decl) = self.extern_decl() {
                    externs.push(extern_decl);
                } else {
                    self.synchronize_top();
                }
            } else if self.at(TokenKind::Fn) {
                if let Some(function) = self.fn_decl() {
                    functions.push(function);
                } else {
                    self.synchronize_top();
                }
            } else if self.at(TokenKind::Struct) {
                if let Some(struct_decl) = self.struct_decl() {
                    structs.push(struct_decl);
                } else {
                    self.synchronize_top();
                }
            } else if self.at(TokenKind::Enum) {
                if let Some(enum_decl) = self.enum_decl() {
                    enums.push(enum_decl);
                } else {
                    self.synchronize_top();
                }
            } else if self.at(TokenKind::Impl) {
                if let Some(impl_block) = self.impl_decl() {
                    impls.push(impl_block);
                } else {
                    self.synchronize_top();
                }
            } else {
                self.unexpected("`import`, `fn`, `struct`, `enum`, or `impl`");
                self.synchronize_top();
            }
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
        }
        Program {
            imports,
            externs,
            functions,
            structs,
            enums,
            impls,
            span: start.merge(self.peek().span),
        }
    }

    /// Parses `import name` (the `import` token has been peeked, not consumed).
    fn import_decl(&mut self) -> Option<ImportDecl> {
        self.bump(); // `import`
        let name_token = self.peek().clone();
        if name_token.kind != TokenKind::Ident {
            self.error("E0200", "expected a module name after `import`", name_token.span);
            return None;
        }
        self.bump();
        Some(ImportDecl {
            name: name_token.text,
            name_span: name_token.span,
        })
    }

    /// Parses `( args )` after an opening parenthesis has been peeked but
    /// not consumed. Used by plain calls and method calls alike.
    fn call_args(&mut self) -> Option<Vec<Expr>> {
        self.expect(TokenKind::LParen, "`(`")?;
        self.skip_newlines();
        let mut args = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            match self.expression() {
                Some(arg) => args.push(arg),
                None => {
                    if self.pos == before {
                        self.bump();
                    }
                    break;
                }
            }
            self.skip_newlines();
            if self.eat(TokenKind::Comma).is_some() {
                self.skip_newlines();
            } else {
                break;
            }
        }
        let close = self.expect(TokenKind::RParen, "`)`");
        close?;
        Some(args)
    }

    /// Span of the most recently consumed token (or the current one at the
    /// start of input).
    fn prev_span(&self) -> Span {
        if self.pos == 0 {
            self.peek().span
        } else {
            self.tokens[self.pos - 1].span
        }
    }

    /// `impl Type { fn method(self, ...) -> T { ... } ... }` (M11). Methods
    /// are ordinary function declarations; the implicit `self` receiver is
    /// injected as the first parameter here.
    fn impl_decl(&mut self) -> Option<ImplBlock> {
        let keyword = self.bump(); // `impl`
        let type_name = self.expect(TokenKind::Ident, "a type name")?;
        self.expect(TokenKind::LBrace, "`{`")?;
        self.skip_newlines();

        let mut methods = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            if self.at(TokenKind::Fn) {
                if let Some(mut function) = self.fn_decl() {
                    // The parser parsed the bare `self` receiver; give it
                    // the impl block's type.
                    let self_ty = TypeExpr {
                        name: type_name.text.clone(),
                        span: type_name.span,
                    };
                    if let Some(first) = function.params.first_mut() {
                        if first.name == "self" {
                            first.ty = self_ty;
                        }
                    }
                    methods.push(function);
                } else {
                    self.synchronize();
                }
            } else {
                self.unexpected("`fn`");
                self.synchronize();
            }
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
        }
        let close = self.expect(TokenKind::RBrace, "`}`");
        self.skip_newlines();
        Some(ImplBlock {
            type_name: type_name.text,
            type_span: type_name.span,
            methods,
            span: keyword.span.merge(close.map(|t| t.span).unwrap_or_else(|| self.peek().span)),
        })
    }

    /// `enum Name { Variant, Variant(type, ...), ... }` (M10).
    fn enum_decl(&mut self) -> Option<EnumDecl> {
        let keyword = self.bump(); // `enum`
        let name = self.expect(TokenKind::Ident, "an enum name")?;
        let type_params = self.type_params();
        self.expect(TokenKind::LBrace, "`{`")?;
        self.skip_newlines();

        let mut variants = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let variant_name = self.expect(TokenKind::Ident, "a variant name")?;
            let mut payload_types = Vec::new();
            if self.eat(TokenKind::LParen).is_some() {
                self.skip_newlines();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    let type_token = self.expect(TokenKind::Ident, "a type name")?;
                    payload_types.push(TypeExpr {
                        name: type_token.text,
                        span: type_token.span,
                    });
                    self.skip_newlines();
                    if self.eat(TokenKind::Comma).is_some() {
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "`)`")?;
            }
            let close = variant_name.span;
            variants.push(VariantDecl {
                name: variant_name.text,
                name_span: variant_name.span,
                payload_types,
                span: close,
            });
            self.skip_newlines();
            if self.eat(TokenKind::Comma).is_some() {
                self.skip_newlines();
            } else {
                break;
            }
            if self.pos == before {
                self.bump();
            }
        }
        let close = self.expect(TokenKind::RBrace, "`}`");
        self.skip_newlines();
        Some(EnumDecl {
            name: name.text,
            name_span: name.span,
            type_params,
            variants,
            span: keyword
                .span
                .merge(close.map(|t| t.span).unwrap_or_else(|| self.peek().span)),
        })
    }

    fn struct_decl(&mut self) -> Option<StructDecl> {
        let keyword = self.bump(); // `struct`
        let name = self.expect(TokenKind::Ident, "a struct name")?;
        let type_params = self.type_params();
        self.expect(TokenKind::LBrace, "`{`")?;
        self.skip_newlines();

        let mut fields = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let field_name = self.expect(TokenKind::Ident, "a field name")?;
            self.expect(TokenKind::Colon, "`:`")?;
            let field_type = self.expect(TokenKind::Ident, "a type name")?;
            fields.push(StructField {
                name: field_name.text,
                name_span: field_name.span,
                ty: TypeExpr {
                    name: field_type.text,
                    span: field_type.span,
                },
            });
            self.skip_newlines();
            if self.eat(TokenKind::Comma).is_some() {
                self.skip_newlines();
            } else {
                break;
            }
            if self.pos == before {
                break;
            }
        }
        let close = self.expect(TokenKind::RBrace, "`}`");
        self.skip_newlines();
        Some(StructDecl {
            name: name.text,
            name_span: name.span,
            type_params,
            fields,
            span: keyword.span.merge(close.map(|t| t.span).unwrap_or_else(|| self.peek().span)),
        })
    }

    /// Parses `extern fn name(params) [-> type]` — a host function with no
    /// body. Unlike `fn`, a `{` after the parameter list is E0200: extern
    /// declarations are bodyless by definition.
    fn extern_decl(&mut self) -> Option<ExternDecl> {
        let keyword = self.bump();
        self.expect(TokenKind::Fn, "`fn` after `extern`")?;
        let name = self.expect(TokenKind::Ident, "a function name")?;
        if self.at(TokenKind::Lt) {
            self.error(
                "E0200",
                "`extern` functions cannot be generic",
                self.peek().span,
            );
            return None;
        }
        self.expect(TokenKind::LParen, "`(`")?;
        self.skip_newlines();

        let mut params = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            if let Some(param) = self.param() {
                params.push(param);
            }
            self.skip_newlines();
            if self.eat(TokenKind::Comma).is_some() {
                self.skip_newlines();
            } else {
                break;
            }
            if self.pos == before {
                break;
            }
        }

        self.expect(TokenKind::RParen, "`)`");
        let return_type = if self.eat(TokenKind::Arrow).is_some() {
            self.type_expr()
        } else {
            None
        };
        if self.at(TokenKind::LBrace) {
            self.error(
                "E0200",
                "`extern` functions have no body — the symbol comes from a linked library",
                self.peek().span,
            );
            return None;
        }
        let span = keyword.span.merge(name.span);
        Some(ExternDecl {
            name: name.text,
            name_span: name.span,
            params,
            return_type,
            span,
        })
    }

    fn fn_decl(&mut self) -> Option<FnDecl> {
        let keyword = self.bump();
        let name = self.expect(TokenKind::Ident, "a function name")?;
        let type_params = self.type_params();
        self.expect(TokenKind::LParen, "`(`")?;
        self.skip_newlines();

        let mut params = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            if let Some(param) = self.param() {
                params.push(param);
            }
            self.skip_newlines();
            if self.eat(TokenKind::Comma).is_some() {
                self.skip_newlines();
            } else {
                break;
            }
            if self.pos == before {
                break;
            }
        }

        self.expect(TokenKind::RParen, "`)`");
        let return_type = if self.eat(TokenKind::Arrow).is_some() {
            self.type_expr()
        } else {
            None
        };
        let body = self.block();
        let span = keyword.span.merge(body.span);
        Some(FnDecl {
            name: name.text,
            name_span: name.span,
            type_params,
            params,
            return_type,
            body,
            span,
        })
    }

    /// `<A, B, ...>` after a declaration name; empty when absent.
    /// Empty `<>` is E0200.
    fn type_params(&mut self) -> Vec<String> {
        let less = match self.eat(TokenKind::Lt) {
            Some(token) => token,
            None => return Vec::new(),
        };
        self.skip_newlines();
        let mut params = Vec::new();
        while !self.at(TokenKind::Gt) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            if let Some(ident) = self.expect(TokenKind::Ident, "a type parameter name") {
                params.push(ident.text);
            }
            self.skip_newlines();
            if self.eat(TokenKind::Comma).is_some() {
                self.skip_newlines();
            } else {
                break;
            }
            if self.pos == before {
                self.bump();
            }
        }
        if params.is_empty() {
            self.error(
                "E0200",
                "empty `<>`: type parameters cannot be empty",
                less.span,
            );
        }
        self.expect(TokenKind::Gt, "`>`");
        params
    }

    fn param(&mut self) -> Option<Param> {
        let name = self.expect(TokenKind::Ident, "a parameter name")?;
        // A bare `self` is the implicit method receiver: its type is
        // supplied by the enclosing `impl` block.
        if name.text == "self" && !self.at(TokenKind::Colon) {
            return Some(Param {
                name: name.text,
                name_span: name.span,
                span: name.span,
                ty: TypeExpr {
                    name: String::new(),
                    span: name.span,
                },
            });
        }
        self.expect(TokenKind::Colon, "`:` after the parameter name")?;
        // `&T` is allowed here (borrowed parameter, M36a); type_expr consumes
        // the leading `&` when present.
        let ty = self.type_expr_borrowable(true)?;
        Some(Param {
            name: name.text,
            name_span: name.span,
            span: name.span.merge(ty.span),
            ty,
        })
    }

    fn type_expr(&mut self) -> Option<TypeExpr> {
        self.type_expr_borrowable(false)
    }

    /// `borrow_params` is true only for parameter annotations: `&String` /
    /// `&Array<Int>` fold into the annotation name so semantics sees one
    /// flat type string. A `&` anywhere else (return types, `let`
    /// annotations) is rejected with a clear parse error.
    fn type_expr_borrowable(&mut self, borrow_params: bool) -> Option<TypeExpr> {
        let borrowed = if borrow_params && self.at(TokenKind::Amp) {
            let amp = self.peek();
            self.bump();
            Some(amp.span)
        } else {
            if self.at(TokenKind::Amp) {
                let amp = self.peek();
                self.error(
                    "E0200",
                    "unexpected `&`: borrowed parameters are the only supported reference form",
                    amp.span,
                );
                self.bump();
            }
            None
        };
        let token = self.expect(TokenKind::Ident, "a type name")?;
        let mut ty = TypeExpr {
            name: token.text,
            span: token.span,
        };
        if let Some(amp) = borrowed {
            ty.name = format!("&{}", ty.name);
            ty.span = amp.merge(token.span);
        }
        // Generic form: `Array<Int>` — the element type name folds into the
        // annotation (`Array__Int` semantics resolve it later).
        if ty.name.trim_start_matches('&') == "Array" && self.at(TokenKind::Lt) {
            self.bump();
            let element = self.expect(TokenKind::Ident, "an element type name")?;
            let close = self.expect(TokenKind::Gt, "`>`");
            ty.name = format!("{}Array<{}>", if borrowed.is_some() { "&" } else { "" }, element.text);
            ty.span = ty.span.merge(close.map(|t| t.span).unwrap_or(element.span));
        }
        Some(ty)
    }

    fn block(&mut self) -> Block {
        let open = match self.expect(TokenKind::LBrace, "`{`") {
            Some(token) => token,
            None => {
                return Block {
                    statements: Vec::new(),
                    span: self.peek().span,
                }
            }
        };
        let mut statements = Vec::new();
        self.skip_newlines();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            if let Some(statement) = self.statement() {
                statements.push(statement);
            }
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
        }
        let close = self.expect(TokenKind::RBrace, "`}`");
        let span = open.span.merge(close.map(|t| t.span).unwrap_or_else(|| self.peek().span));
        Block { statements, span }
    }

    fn statement(&mut self) -> Option<Stmt> {
        if self.peek_kind().is_reserved() {
            let token = self.peek();
            let message = format!(
                "`{}` is reserved and not implemented yet",
                token.text
            );
            self.error("E0202", message, token.span);
            self.diagnostics.last_mut().map(|d| {
                d.help = Some(
                    "use `let`, `var`, `if`, `while`, `for`, `break`, `continue`, `return`, or `fn` in this version of Kyro"
                        .to_string(),
                );
            });
            self.synchronize();
            return None;
        }

        let statement = match self.peek_kind() {
            TokenKind::Let | TokenKind::Var => self.let_stmt(),
            TokenKind::Return => self.return_stmt(),
            TokenKind::If => self.if_stmt(),
            TokenKind::Loop => self.loop_stmt(),
            TokenKind::While => self.while_stmt(),
            TokenKind::For => self.for_stmt(),
            TokenKind::Break => self.simple_stmt(|span| Stmt::Break { span }),
            TokenKind::Continue => self.simple_stmt(|span| Stmt::Continue { span }),
            TokenKind::Ident if self.peek_at(1) == TokenKind::Eq => self.assign_stmt(),
            TokenKind::Ident
                if self.peek_at(1) == TokenKind::Dot && self.peek_at(3) == TokenKind::Eq =>
            {
                self.field_assign_stmt()
            }
            // `match` needs no statement arm: it is an expression (M10), so
            // it arrives here through `expression()`.
            _ => self.expression().map(Stmt::Expr),
        };

        if statement.is_some() {
            self.end_statement();
        }
        statement
    }

    /// Parse a keyword statement that carries no payload: keyword, span, done.
    fn simple_stmt(&mut self, build: impl FnOnce(Span) -> Stmt) -> Option<Stmt> {
        let keyword = self.bump();
        Some(build(keyword.span))
    }

    /// `match target { Pattern => expr, ... }` (M10). Arms are newline-
    /// separated like statements; `=>` separates pattern from body.
    /// A match is an expression; as a statement it evaluates and discards
    /// the result through the generic expression-statement path.
    fn match_expr(&mut self) -> Option<Expr> {
        let keyword = self.bump(); // `match`
        let target = self.expression()?;
        self.expect(TokenKind::LBrace, "`{`")?;
        self.skip_newlines();

        let mut arms = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let pattern = self.pattern()?;
            // Optional guard: `pattern if condition => body`.
            let guard = if self.eat(TokenKind::If).is_some() {
                Some(self.expression()?)
            } else {
                None
            };
            self.expect(TokenKind::FatArrow, "`=>`")?;
            self.skip_newlines();
            let body = self.expression()?;
            arms.push(MatchArm { pattern, guard, body });
            self.skip_newlines();
            // Arms are comma- or newline-separated; a trailing comma is fine.
            self.eat(TokenKind::Comma);
            self.skip_newlines();
            if self.pos == before {
                self.bump();
            }
        }
        let close = self.expect(TokenKind::RBrace, "`}`")?;
        Some(Expr::new(ExprKind::Match {
            target: Box::new(target),
            arms,
            span: keyword.span.merge(close.span),
        }))
    }

    /// `VariantName`, `VariantName(a, b)`, or `_`.
    fn pattern(&mut self) -> Option<Pattern> {
        if self.at(TokenKind::Underscore) {
            let token = self.bump();
            return Some(Pattern::Wildcard { span: token.span });
        }
        let name = self.expect(TokenKind::Ident, "a variant name or `_`")?;
        let mut bindings = Vec::new();
        if self.eat(TokenKind::LParen).is_some() {
            self.skip_newlines();
            while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                // `_` in a binding position ignores the payload.
                let binding = if self.at(TokenKind::Underscore) {
                    let token = self.bump();
                    ("_".to_string(), token.span)
                } else {
                    let binding = self.expect(TokenKind::Ident, "a binding name")?;
                    (binding.text, binding.span)
                };
                bindings.push(binding);
                self.skip_newlines();
                if self.eat(TokenKind::Comma).is_some() {
                    self.skip_newlines();
                } else {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "`)`")?;
        }
        Some(Pattern::Variant {
            span: name.span,
            name: name.text,
            name_span: name.span,
            bindings,
        })
    }

    fn end_statement(&mut self) {
        if self.at(TokenKind::Newline) {
            self.bump();
        } else if self.at(TokenKind::RBrace) || self.at(TokenKind::Eof) {
            // The block or file ends here, which terminates the statement too.
        } else {
            let token = self.peek();
            let message = format!(
                "expected a newline after the statement, found {}",
                describe(token)
            );
            self.error("E0203", message, token.span);
            self.synchronize();
        }
    }

    fn let_stmt(&mut self) -> Option<Stmt> {
        let keyword = self.bump();
        let mutable = keyword.kind == TokenKind::Var;
        let name = self.expect(TokenKind::Ident, "a variable name")?;
        let ty = if self.eat(TokenKind::Colon).is_some() {
            self.type_expr()
        } else {
            None
        };
        self.expect(TokenKind::Eq, "`=` (variables must be initialized)")?;
        let value = self.expression()?;
        let span = keyword.span.merge(value.span());
        Some(Stmt::Let {
            mutable,
            name: name.text,
            name_span: name.span,
            ty,
            value,
            span,
        })
    }

    fn assign_stmt(&mut self) -> Option<Stmt> {
        let name = self.bump();
        self.bump(); // `=`
        let value = self.expression()?;
        let span = name.span.merge(value.span());
        Some(Stmt::Assign {
            name: name.text,
            name_span: name.span,
            value,
            span,
        })
    }

    fn field_assign_stmt(&mut self) -> Option<Stmt> {
        let name = self.bump();
        self.bump(); // `.`
        let field = self.expect(TokenKind::Ident, "a field name")?;
        self.expect(TokenKind::Eq, "`=`")?;
        let value = self.expression()?;
        let span = name.span.merge(value.span());
        Some(Stmt::Expr(Expr::new(ExprKind::FieldAssign {
            target_name: name.text,
            target_name_span: name.span,
            field: field.text,
            field_span: field.span,
            value,
            span,
        })))
    }

    fn return_stmt(&mut self) -> Option<Stmt> {
        let keyword = self.bump();
        let value = if self.at(TokenKind::Newline)
            || self.at(TokenKind::RBrace)
            || self.at(TokenKind::Eof)
        {
            None
        } else {
            self.expression()
        };
        let span = value
            .as_ref()
            .map(|expr| keyword.span.merge(expr.span()))
            .unwrap_or(keyword.span);
        Some(Stmt::Return { value, span })
    }

    fn if_stmt(&mut self) -> Option<Stmt> {
        let keyword = self.bump();
        let condition = self.expression_or_dummy();
        let then_block = self.block();
        let mut span = keyword.span.merge(then_block.span);

        let else_branch = if self.newlines_before(TokenKind::Else) {
            self.bump(); // `else`
            if self.at(TokenKind::If) {
                let nested = self.if_stmt();
                nested.map(|statement| {
                    span = span.merge(statement.span());
                    ElseBranch::If(Box::new(statement))
                })
            } else {
                let block = self.block();
                span = span.merge(block.span);
                Some(ElseBranch::Block(block))
            }
        } else {
            None
        };

        Some(Stmt::If {
            condition,
            then_block,
            else_branch,
            span,
        })
    }

    fn while_stmt(&mut self) -> Option<Stmt> {
        let keyword = self.bump();
        let condition = self.expression_or_dummy();
        let body = self.block();
        let span = keyword.span.merge(body.span);
        Some(Stmt::While {
            condition,
            body,
            span,
        })
    }

    fn loop_stmt(&mut self) -> Option<Stmt> {
        let keyword = self.bump();
        let body = self.block();
        let span = keyword.span.merge(body.span);
        Some(Stmt::Loop { body, span })
    }

    fn for_stmt(&mut self) -> Option<Stmt> {
        let keyword = self.bump();
        let name = self.expect(TokenKind::Ident, "a loop variable name")?;
        self.expect(TokenKind::In, "`in` after the loop variable")?;
        let start = self.expression_or_dummy();
        self.expect(TokenKind::DotDot, "`..` between the range bounds")?;
        let end = self.expression_or_dummy();
        let body = self.block();
        let span = keyword.span.merge(body.span);
        Some(Stmt::For {
            name: name.text,
            name_span: name.span,
            start,
            end,
            body,
            span,
        })
    }

    fn expression_or_dummy(&mut self) -> Expr {
        match self.expression() {
            Some(expr) => expr,
            None => Expr::new(ExprKind::Bool {
                value: false,
                span: self.peek().span,
            }),
        }
    }

    fn expression(&mut self) -> Option<Expr> {
        self.binary(0)
    }

    fn binary(&mut self, min_precedence: u8) -> Option<Expr> {
        let mut lhs = self.unary()?;
        while let Some((op, precedence)) = binary_op(self.peek_kind()) {
            if precedence < min_precedence {
                break;
            }
            self.bump();
            self.skip_newlines();
            let rhs = match self.binary(precedence + 1) {
                Some(rhs) => rhs,
                None => return Some(lhs),
            };
            let span = lhs.span().merge(rhs.span());
            lhs = Expr::new(ExprKind::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                span,
            });
        }
        Some(lhs)
    }

    fn unary(&mut self) -> Option<Expr> {
        let op = match self.peek_kind() {
            TokenKind::Minus => UnaryOp::Neg,
            TokenKind::Bang => UnaryOp::Not,
            _ => return self.primary(),
        };
        let token = self.bump();
        let operand = self.unary()?;
        let span = token.span.merge(operand.span());
        Some(Expr::new(ExprKind::Unary {
            op,
            operand: Box::new(operand),
            span,
        }))
    }

    fn primary(&mut self) -> Option<Expr> {
        let kind = self.peek_kind();
        let span = self.peek().span;
        match kind {
            TokenKind::Int => {
                let token = self.bump();
                // Hex literals keep their 0x prefix in the token text.
                let value = if let Some(raw) = token.text.strip_prefix("0x") {
                    i64::from_str_radix(raw, 16).unwrap_or(0)
                } else {
                    token.text.parse().unwrap_or(0)
                };
                Some(Expr::new(ExprKind::Int {
                    value,
                    span: token.span,
                }))
            }
            TokenKind::Float => {
                let token = self.bump();
                Some(Expr::new(ExprKind::Float {
                    value: token.text.parse().unwrap_or(0.0),
                    span: token.span,
                }))
            }
            TokenKind::Str => {
                let token = self.bump();
                Some(Expr::new(ExprKind::Str {
                    value: token.text,
                    span: token.span,
                }))
            }
            TokenKind::Char => {
                let token = self.bump();
                Some(Expr::new(ExprKind::Char {
                    value: token.text.chars().next().unwrap_or('\0'),
                    span: token.span,
                }))
            }
            TokenKind::True => {
                let token = self.bump();
                Some(Expr::new(ExprKind::Bool {
                    value: true,
                    span: token.span,
                }))
            }
            TokenKind::False => {
                let token = self.bump();
                Some(Expr::new(ExprKind::Bool {
                    value: false,
                    span: token.span,
                }))
            }
            TokenKind::Ident => self.ident_or_call(),
            // Array literal: `[1, 2, 3]`.
            TokenKind::LBracket => {
                let open = self.bump();
                self.array_literal(open)
            }
            // `match` is an expression (M10): `match target { arms }`.
            TokenKind::Match => self.match_expr(),
            TokenKind::LParen => {
                let open = self.bump();
                self.skip_newlines();
                let inner = self.expression()?;
                self.skip_newlines();
                let close = self.expect(TokenKind::RParen, "`)`");
                let span = open.span.merge(close.map(|t| t.span).unwrap_or(inner.span()));
                Some(Expr::new(ExprKind::Group {
                    inner: Box::new(inner),
                    span,
                }))
            }
            _ => {
                let message = format!("expected an expression, found {}", describe(self.peek()));
                self.error("E0201", message, span);
                None
            }
        }
    }

    fn ident_or_call(&mut self) -> Option<Expr> {
        let name = self.bump();

        // Struct literal: `Name { field: expr, ... }` — an identifier followed
        // by `{` and a field-name token (`Ident Colon`).
        if self.at(TokenKind::LBrace) && self.peek_at(1) == TokenKind::Ident && self.peek_at(2) == TokenKind::Colon
        {
            return self.struct_literal_rest(name);
        }

        let mut expr = if !self.at(TokenKind::LParen) {
            Expr::new(ExprKind::Ident {
                name: name.text,
                span: name.span,
            })
        } else {
            // `call_args` consumes the opening paren itself.
            let args = self.call_args()?;
            let span = name.span.merge(self.prev_span());
            Expr::new(ExprKind::Call {
                callee: name.text,
                callee_span: name.span,
                args,
                span,
            })
        };

        // Postfix field access and method calls: `p.x`, `p.area()`,
        // `p.x.y`, including on call results.
        while self.at(TokenKind::Dot) {
            self.bump(); // `.`
            let field = self.expect(TokenKind::Ident, "a field name")?;
            // `.name(...)` after a value is a method call (M11); `.name`
            // without a call is a field read.
            if self.at(TokenKind::LParen) {
                let args = self.call_args()?;
                let end = self.prev_span();
                let span = expr.span().merge(end);
                expr = Expr::new(ExprKind::MethodCall {
                    receiver: Box::new(expr),
                    method: field.text,
                    method_span: field.span,
                    args,
                    span,
                });
                continue;
            }
            let span = expr.span().merge(field.span);
            expr = Expr::new(ExprKind::Field {
                target: Box::new(expr),
                field: field.text,
                field_span: field.span,
                span,
            });
        }

        // Indexing: `arr[i]`, chainable and combinable with field access.
        while self.at(TokenKind::LBracket) {
            self.bump(); // `[`
            self.skip_newlines();
            let index = self.expression()?;
            self.skip_newlines();
            let close = self.expect(TokenKind::RBracket, "`]`");
            let span = expr.span().merge(close.map(|t| t.span).unwrap_or_else(|| self.peek().span));
            expr = Expr::new(ExprKind::Index {
                target: Box::new(expr),
                index: Box::new(index),
                span,
            });
        }

        Some(expr)
    }

    /// Array literal: `[expr, expr, ...]` (from `primary`).
    fn array_literal(&mut self, open: Token) -> Option<Expr> {
        self.skip_newlines();
        let mut elements = Vec::new();
        while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            if let Some(value) = self.expression() {
                elements.push(value);
            }
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
            if self.eat(TokenKind::Comma).is_some() {
                self.skip_newlines();
            } else {
                break;
            }
        }
        self.skip_newlines();
        let close = self.expect(TokenKind::RBracket, "`]`");
        let span = open.span.merge(close.map(|t| t.span).unwrap_or_else(|| self.peek().span));
        Some(Expr::new(ExprKind::Array { elements, span }))
    }

    fn struct_literal_rest(&mut self, name: Token) -> Option<Expr> {
        self.bump(); // `{`
        self.skip_newlines();
        let mut fields = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let field = self.expect(TokenKind::Ident, "a field name")?;
            self.expect(TokenKind::Colon, "`:`")?;
            self.skip_newlines();
            match self.expression() {
                Some(value) => fields.push((field.text, field.span, value)),
                None => break,
            }
            self.skip_newlines();
            if self.eat(TokenKind::Comma).is_some() {
                self.skip_newlines();
            } else {
                break;
            }
            if self.pos == before {
                self.bump();
            }
        }
        let close = self.expect(TokenKind::RBrace, "`}`");
        let span = name
            .span
            .merge(close.map(|t| t.span).unwrap_or_else(|| self.peek().span));
        Some(Expr::new(ExprKind::StructLiteral {
            struct_name: name.text,
            struct_span: name.span,
            fields,
            span,
        }))
    }
}

fn binary_op(kind: TokenKind) -> Option<(BinaryOp, u8)> {
    use TokenKind as T;
    Some(match kind {
        T::OrOr => (BinaryOp::Or, 1),
        T::AndAnd => (BinaryOp::And, 2),
        T::EqEq => (BinaryOp::Eq, 3),
        T::NotEq => (BinaryOp::Ne, 3),
        T::Lt => (BinaryOp::Lt, 4),
        T::Le => (BinaryOp::Le, 4),
        T::Gt => (BinaryOp::Gt, 4),
        T::Ge => (BinaryOp::Ge, 4),
        T::Plus => (BinaryOp::Add, 5),
        T::Minus => (BinaryOp::Sub, 5),
        T::Star => (BinaryOp::Mul, 6),
        T::Slash => (BinaryOp::Div, 6),
        T::Percent => (BinaryOp::Rem, 6),
        _ => return None,
    })
}

fn describe(token: &Token) -> String {
    match token.kind {
        TokenKind::Ident => format!("identifier `{}`", token.text),
        other => other.description().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_src(src: &str) -> ParseOutput {
        let lexed = kyro_lexer::lex(src);
        assert!(
            lexed.diagnostics.is_empty(),
            "lexer errors: {:?}",
            lexed.diagnostics
        );
        parse(&lexed.tokens)
    }

    fn clean(src: &str) -> Program {
        let out = parse_src(src);
        assert!(
            out.diagnostics.is_empty(),
            "parser errors: {:?}",
            out.diagnostics
        );
        out.program
    }

    fn only_statement(src: &str) -> Stmt {
        let program = clean(src);
        let body = &program.functions[0].body;
        assert_eq!(body.statements.len(), 1, "expected exactly one statement");
        body.statements[0].clone()
    }

    fn codes(src: &str) -> Vec<&'static str> {
        parse_src(src)
            .diagnostics
            .iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn parses_import_declarations() {
        let program = clean("import math_utils\nimport other\nfn main() {}\n");
        assert_eq!(
            program
                .imports
                .iter()
                .map(|i| i.name.as_str())
                .collect::<Vec<_>>(),
            vec!["math_utils", "other"]
        );
        assert_eq!(program.functions.len(), 1);
    }

    #[test]
    fn parses_extern_declarations() {
        let program = clean(
            "extern fn kd_version() -> Int\nextern fn kd_print(text: String)\nfn main() {}\n",
        );
        assert_eq!(program.externs.len(), 2);
        let version = &program.externs[0];
        assert_eq!(version.name, "kd_version");
        assert_eq!(version.params.len(), 0);
        assert_eq!(version.return_type.as_ref().map(|t| t.name.as_str()), Some("Int"));
        let print = &program.externs[1];
        assert_eq!(print.params.len(), 1);
        assert_eq!(print.params[0].name, "text");
        assert_eq!(print.params[0].ty.name, "String");
        assert!(print.return_type.is_none());
        assert_eq!(program.functions.len(), 1);
    }

    #[test]
    fn extern_with_a_body_is_an_error() {
        assert_eq!(
            codes("extern fn kd_version() -> Int { return 1 }\n"),
            vec!["E0200"]
        );
    }

    #[test]
    fn import_after_items_is_an_error() {
        assert_eq!(codes("fn main() {}\nimport math_utils"), vec!["E0200"]);
    }

    #[test]
    fn import_needs_a_name() {
        assert_eq!(codes("import\nfn main() {}"), vec!["E0200"]);
        assert_eq!(codes("import 5\nfn main() {}"), vec!["E0200"]);
    }

    #[test]
    fn parses_hello_world() {
        let program = clean("fn main() {\n    print(\"Hello from Kyro!\")\n}\n");
        assert_eq!(program.functions.len(), 1);
        let main = &program.functions[0];
        assert_eq!(main.name, "main");
        assert!(main.params.is_empty());
        assert!(main.return_type.is_none());
        match &main.body.statements[0] {
            Stmt::Expr(expr) => match expr.kind.as_ref() {
                ExprKind::Call { callee, args, .. } => {
                    assert_eq!(callee, "print");
                    assert_eq!(args.len(), 1);
                }
                other => panic!("unexpected expression: {other:?}"),
            },
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn multiplication_binds_tighter_than_addition() {
        let stmt = only_statement("fn f() { 1 + 2 * 3 }");
        let Stmt::Expr(expr) = &stmt else {
            panic!("expected binary expression, got {stmt:?}");
        };
        let ExprKind::Binary { op, rhs, .. } = expr.kind.as_ref() else {
            panic!("expected binary expression");
        };
        assert_eq!(*op, BinaryOp::Add);
        assert!(matches!(
            rhs.kind.as_ref(),
            ExprKind::Binary {
                op: BinaryOp::Mul,
                ..
            }
        ));
    }

    #[test]
    fn subtraction_is_left_associative() {
        let stmt = only_statement("fn f() { 1 - 2 - 3 }");
        let Stmt::Expr(expr) = &stmt else {
            panic!("expected binary expression");
        };
        let ExprKind::Binary { lhs, .. } = expr.kind.as_ref() else {
            panic!("expected binary expression");
        };
        assert!(matches!(
            lhs.kind.as_ref(),
            ExprKind::Binary {
                op: BinaryOp::Sub,
                ..
            }
        ));
    }

    #[test]
    fn parses_declarations_and_annotations() {
        let program = clean("fn main() {\nlet a = 1\nvar b: Float = 2.5\n}");
        let statements = &program.functions[0].body.statements;
        match &statements[0] {
            Stmt::Let { mutable, ty, .. } => {
                assert!(!mutable);
                assert!(ty.is_none());
            }
            other => panic!("unexpected statement: {other:?}"),
        }
        match &statements[1] {
            Stmt::Let { mutable, ty, .. } => {
                assert!(mutable);
                assert_eq!(ty.as_ref().map(|t| t.name.as_str()), Some("Float"));
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_calls_with_several_arguments() {
        let stmt = only_statement("fn f() { add(1, 2 + 3) }");
        let Stmt::Expr(expr) = &stmt else {
            panic!("expected call");
        };
        let ExprKind::Call { args, .. } = expr.kind.as_ref() else {
            panic!("expected call");
        };
        assert_eq!(args.len(), 2);
    }

    #[test]
    fn parses_functions_with_return_types() {
        let program = clean("fn add(a: Int, b: Int) -> Int {\nreturn a + b\n}");
        let add = &program.functions[0];
        assert_eq!(add.params.len(), 2);
        assert_eq!(add.return_type.as_ref().map(|t| t.name.as_str()), Some("Int"));
    }

    #[test]
    fn parses_if_else_chains() {
        let stmt = only_statement(
            "fn f() {\nif a {\nprint(1)\n} else if b {\nprint(2)\n} else {\nprint(3)\n}\n}",
        );
        let Stmt::If { else_branch, .. } = &stmt else {
            panic!("expected if");
        };
        let Some(ElseBranch::If(nested)) = else_branch else {
            panic!("expected else-if");
        };
        let Stmt::If { else_branch, .. } = &**nested else {
            panic!("expected nested if");
        };
        assert!(matches!(else_branch, Some(ElseBranch::Block(_))));
    }

    #[test]
    fn else_may_start_on_the_next_line() {
        let program = clean("fn f() {\nif a {\nprint(1)\n}\nelse {\nprint(2)\n}\n}");
        assert!(matches!(
            program.functions[0].body.statements[0],
            Stmt::If {
                else_branch: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn parses_while_loops() {
        let stmt = only_statement("fn f() {\nwhile running {\nupdate()\n}\n}");
        assert!(matches!(stmt, Stmt::While { .. }));
    }

    #[test]
    fn parses_break_and_continue() {
        let program = clean("fn f() {\nwhile true {\nbreak\n}\nwhile false {\ncontinue\n}\n}");
        let body = &program.functions[0].body;
        let Stmt::While { body: loop_body, .. } = &body.statements[0] else {
            panic!("expected while");
        };
        assert!(matches!(loop_body.statements[0], Stmt::Break { .. }));
        let Stmt::While { body: loop_body, .. } = &body.statements[1] else {
            panic!("expected while");
        };
        assert!(matches!(loop_body.statements[0], Stmt::Continue { .. }));
    }

    #[test]
    fn parses_loop_blocks() {
        let program = clean("fn f() {\nloop {\nbreak\n}\n}");
        assert!(matches!(
            program.functions[0].body.statements[0],
            Stmt::Loop { .. }
        ));
    }

    #[test]
    fn parses_generic_function() {
        let program = clean("fn id<T>(x: T) -> T { return x }\nfn main() {}\n");
        let f = &program.functions[0];
        assert_eq!(f.type_params, vec!["T"]);
        assert_eq!(f.params[0].ty.name, "T");
        assert_eq!(f.return_type.as_ref().unwrap().name, "T");
        assert_eq!(program.functions[1].type_params, Vec::<String>::new());
    }

    #[test]
    fn parses_generic_struct_and_enum() {
        let program = clean(
            "struct Pair<A, B> { first: A, second: B }\nenum Option<T> { Some(T), None }\nfn main() {}\n",
        );
        assert_eq!(program.structs[0].type_params, vec!["A", "B"]);
        assert_eq!(program.enums[0].type_params, vec!["T"]);
        assert_eq!(program.enums[0].variants[0].payload_types[0].name, "T");
    }

    #[test]
    fn parses_multi_type_params() {
        let program = clean("fn f<A,\n B,\n C>() {}\n");
        assert_eq!(program.functions[0].type_params, vec!["A", "B", "C"]);
    }

    #[test]
    fn empty_type_params_is_an_error() {
        assert_eq!(codes("fn f<>() {}\n"), vec!["E0200"]);
        assert_eq!(codes("struct S<> { a: Int }\n"), vec!["E0200"]);
        assert_eq!(codes("enum E<> { A }\n"), vec!["E0200"]);
    }

    #[test]
    fn reserved_keywords_still_report_e0202() {
        let out = parse_src("fn f() {\nimport x\n}");
        assert!(out
            .diagnostics
            .iter()
            .any(|d| d.code == "E0202" && d.message.contains("`import`")));
    }

    #[test]
    fn parses_bare_and_valued_returns() {
        let program = clean("fn f() {\nreturn\n}\nfn g() {\nreturn 1\n}");
        assert!(matches!(
            program.functions[0].body.statements[0],
            Stmt::Return { value: None, .. }
        ));
        assert!(matches!(
            program.functions[1].body.statements[0],
            Stmt::Return { value: Some(_), .. }
        ));
    }

    #[test]
    fn parses_assignments() {
        let stmt = only_statement("fn f() {\nscore = score + 1\n}");
        assert!(matches!(stmt, Stmt::Assign { .. }));
    }

    #[test]
    fn expressions_may_wrap_after_an_operator() {
        let stmt = only_statement("fn f() {\nlet total = 1 +\n2\n}");
        assert!(matches!(stmt, Stmt::Let { .. }));
    }

    #[test]
    fn missing_paren_is_reported() {
        assert_eq!(codes("fn main { }"), vec!["E0200"]);
    }

    #[test]
    fn missing_initializer_is_reported() {
        assert_eq!(codes("fn f() {\nlet a: Int\n}"), vec!["E0200"]);
    }

    #[test]
    fn reserved_keyword_is_reported() {
        let out = parse_src("fn f() {\nimport x\n}");
        assert_eq!(
            out.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            vec!["E0202"]
        );
    }

    #[test]
    fn parses_for_in_ranges() {
        let program = clean("fn f() {\nfor i in 0..3 {\nprint(i)\n}\n}");
        let body = &program.functions[0].body;
        let Stmt::For {
            name,
            start,
            end,
            body: loop_body,
            ..
        } = &body.statements[0]
        else {
            panic!("expected for");
        };
        assert_eq!(name, "i");
        assert!(matches!(start.kind.as_ref(), ExprKind::Int { value: 0, .. }));
        assert!(matches!(end.kind.as_ref(), ExprKind::Int { value: 3, .. }));
        assert_eq!(loop_body.statements.len(), 1);
    }

    #[test]
    fn parses_hex_int_literals() {
        let program = clean("fn f() {\nlet c = 0x101820\nlet m = 0x7FFFFFFFFFFFFFFF\n}");
        let Stmt::Let { value, .. } = &program.functions[0].body.statements[0] else {
            panic!("expected let");
        };
        assert!(matches!(value.kind.as_ref(), ExprKind::Int { value: 1054752, .. }));
        let Stmt::Let { value, .. } = &program.functions[0].body.statements[1] else {
            panic!("expected let");
        };
        assert!(matches!(value.kind.as_ref(), ExprKind::Int { value: i64::MAX, .. }));
    }

    #[test]
    fn missing_newline_between_statements_is_reported() {
        assert_eq!(codes("fn f() {\nlet a = 1 let b = 2\n}"), vec!["E0203"]);
    }

    #[test]
    fn missing_expression_is_reported() {
        assert_eq!(codes("fn f() {\nlet a =\n}"), vec!["E0201"]);
    }

    #[test]
    fn recovery_reports_one_error_per_bad_statement() {
        let out = parse_src("fn f() {\nlet a =\nlet b =\n}");
        assert_eq!(
            out.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
            vec!["E0201", "E0201"]
        );
    }

    #[test]
    fn top_level_junk_is_reported() {
        assert_eq!(codes("let a = 1"), vec!["E0200"]);
    }
}
