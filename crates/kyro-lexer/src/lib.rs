//! The Kyro lexer.
//!
//! Source text becomes a flat token stream. Newlines are tokens because Kyro
//! statements are newline-terminated; the parser decides where they matter.

#![forbid(unsafe_code)]

use kyro_diagnostics::{Diagnostic, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    // Implemented keywords.
    Fn,
    Let,
    Var,
    Return,
    If,
    Else,
    While,
    For,
    In,
    True,
    False,
    // Implemented language keywords.
    Struct,
    Enum,
    Match,
    Impl,
    Extern,
    // Reserved for planned features. The parser rejects these with a clear message.
    Loop,
    Break,
    Continue,
    Import,
    Pub,
    Const,
    // Literals and names.
    Ident,
    Int,
    Float,
    Str,
    Char,
    // Operators.
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
    Eq,
    /// `&` — currently only valid in parameter type position (borrowed
    /// parameters, M36a). The lexer emits it; the parser validates where
    /// it appears.
    Amp,
    // Punctuation.
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    DotDot,
    Arrow,
    FatArrow,
    Underscore,
    // Layout.
    Newline,
    Eof,
}

impl TokenKind {
    pub fn description(self) -> &'static str {
        use TokenKind::*;
        match self {
            Fn => "`fn`",
            Let => "`let`",
            Var => "`var`",
            Return => "`return`",
            If => "`if`",
            Else => "`else`",
            While => "`while`",
            For => "`for`",
            In => "`in`",
            True => "`true`",
            False => "`false`",
            Struct => "`struct`",
            Enum => "`enum`",
            Match => "`match`",
            Impl => "`impl`",
            Extern => "`extern`",
            Loop => "`loop`",
            Break => "`break`",
            Continue => "`continue`",
            Import => "`import`",
            Pub => "`pub`",
            Const => "`const`",
            Ident => "identifier",
            Int => "integer literal",
            Float => "float literal",
            Str => "string literal",
            Char => "character literal",
            Plus => "`+`",
            Minus => "`-`",
            Star => "`*`",
            Slash => "`/`",
            Percent => "`%`",
            EqEq => "`==`",
            NotEq => "`!=`",
            Lt => "`<`",
            Le => "`<=`",
            Gt => "`>`",
            Ge => "`>=`",
            AndAnd => "`&&`",
            OrOr => "`||`",
            Bang => "`!`",
            Eq => "`=`",
            Amp => "`&`",
            LParen => "`(`",
            RParen => "`)`",
            LBracket => "`[`",
            RBracket => "`]`",
            LBrace => "`{`",
            RBrace => "`}`",
            Comma => "`,`",
            Colon => "`:`",
            Dot => "`.`",
            DotDot => "`..`",
            Arrow => "`->`",
            FatArrow => "`=>`",
            Underscore => "`_`",
            Newline => "newline",
            Eof => "end of file",
        }
    }

    /// Keywords that Kyro reserves but does not implement yet.
    pub fn is_reserved(self) -> bool {
        use TokenKind::*;
        matches!(
            self,
            Import | Pub | Const
        )
    }
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    /// Decoded payload: identifier name, string contents, char, or number text.
    pub text: String,
}

impl Token {
    pub fn is(&self, kind: TokenKind) -> bool {
        self.kind == kind
    }
}

pub struct LexOutput {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn lex(source: &str) -> LexOutput {
    Lexer::new(source).run()
}

struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn run(mut self) -> LexOutput {
        while let Some(c) = self.peek() {
            let start = self.pos;
            match c {
                ' ' | '\t' | '\r' => {
                    self.bump();
                }
                '\n' => {
                    self.bump();
                    self.push(TokenKind::Newline, start, self.pos, String::new());
                }
                '/' if self.rest().starts_with("//") => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                c if c.is_ascii_alphabetic() || c == '_' => self.identifier_or_wildcard(),
                // A bare `_` is the match wildcard; `_name` is an ordinary
                // identifier.
                c if c.is_ascii_digit() => self.number(),
                '"' => self.string(),
                '\'' => self.char_literal(),
                _ => self.operator(),
            }
        }
        let end = self.pos;
        self.push(TokenKind::Eof, end, end, String::new());
        LexOutput {
            tokens: self.tokens,
            diagnostics: self.diagnostics,
        }
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn push(&mut self, kind: TokenKind, start: usize, end: usize, text: String) {
        self.tokens.push(Token {
            kind,
            span: Span::new(start, end),
            text,
        });
    }

    fn error(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(code, message, span));
    }

    /// A `_` alone is the match wildcard; `_name` is an ordinary identifier.
    fn identifier_or_wildcard(&mut self) {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '_' {
                self.bump();
            } else {
                break;
            }
        }
        let text = &self.src[start..self.pos];
        if text == "_" {
            self.push(TokenKind::Underscore, start, self.pos, text.to_string());
        } else {
            let kind = keyword(text).unwrap_or(TokenKind::Ident);
            self.push(kind, start, self.pos, text.to_string());
        }
    }

    fn number(&mut self) {
        let start = self.pos;
        let mut is_float = false;

        // Hex integers: 0x followed by hex digits (used for colors and
        // bit flags in desktop code). Underscores allowed as separators.
        if self.peek() == Some('0') && matches!(self.peek_at(1), Some('x' | 'X')) {
            self.bump(); // 0
            self.bump(); // x
            let digits_start = self.pos;
            while matches!(self.peek(), Some(c) if c.is_ascii_hexdigit() || c == '_') {
                self.bump();
            }
            let raw = self.src[digits_start..self.pos].replace('_', "");
            let span = Span::new(start, self.pos);
            if raw.is_empty() {
                self.error("E0103", "hex literal `0x` needs at least one hex digit".to_string(), span);
            } else {
                match i64::from_str_radix(&raw, 16) {
                    Ok(_) => self.push(TokenKind::Int, start, self.pos, format!("0x{raw}")),
                    Err(_) => self.error(
                        "E0103",
                        format!("hex literal `0x{raw}` does not fit in `Int` (i64)"),
                        span,
                    ),
                }
            }
            return;
        }

        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || c == '_' {
                self.bump();
            } else {
                break;
            }
        }

        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
            is_float = true;
            self.bump();
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() || c == '_' {
                    self.bump();
                } else {
                    break;
                }
            }
        }

        if matches!(self.peek(), Some('e' | 'E')) {
            let exponent_follows = match self.peek_at(1) {
                Some(c) if c.is_ascii_digit() => true,
                Some('+' | '-') => self.peek_at(2).is_some_and(|c| c.is_ascii_digit()),
                _ => false,
            };
            if exponent_follows {
                is_float = true;
                self.bump();
                if matches!(self.peek(), Some('+' | '-')) {
                    self.bump();
                }
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.bump();
                }
            }
        }

        let raw = self.src[start..self.pos].replace('_', "");
        let span = Span::new(start, self.pos);
        if is_float {
            match raw.parse::<f64>() {
                Ok(value) if value.is_finite() => self.push(TokenKind::Float, start, self.pos, raw),
                _ => self.error(
                    "E0104",
                    format!("float literal `{}` is out of range", raw),
                    span,
                ),
            }
        } else {
            match raw.parse::<i64>() {
                Ok(_) => self.push(TokenKind::Int, start, self.pos, raw),
                Err(_) => self.error(
                    "E0103",
                    format!("integer literal `{}` does not fit in `Int` (i64)", raw),
                    span,
                ),
            }
        }
    }

    fn string(&mut self) {
        let start = self.pos;
        self.bump(); // opening quote
        let mut value = String::new();
        loop {
            match self.peek() {
                None => {
                    self.error("E0101", "unterminated string literal", Span::new(start, self.pos));
                    return;
                }
                Some('"') => {
                    self.bump();
                    self.push(TokenKind::Str, start, self.pos, value);
                    return;
                }
                Some('\n') => {
                    self.error("E0101", "unterminated string literal", Span::new(start, self.pos));
                    return;
                }
                Some('\\') => {
                    self.bump();
                    if let Some(c) = self.escape(start) {
                        value.push(c);
                    }
                }
                Some(c) => {
                    self.bump();
                    value.push(c);
                }
            }
        }
    }

    fn char_literal(&mut self) {
        let start = self.pos;
        self.bump(); // opening quote

        let value = match self.peek() {
            None => {
                self.error(
                    "E0105",
                    "unterminated character literal",
                    Span::new(start, self.pos),
                );
                return;
            }
            Some('\'') => {
                self.bump();
                self.error(
                    "E0106",
                    "character literal must contain exactly one character",
                    Span::new(start, self.pos),
                );
                return;
            }
            Some('\n') => {
                self.error(
                    "E0105",
                    "unterminated character literal",
                    Span::new(start, self.pos),
                );
                return;
            }
            Some('\\') => {
                self.bump();
                match self.escape(start) {
                    Some(c) => c,
                    None => return,
                }
            }
            Some(c) => {
                self.bump();
                c
            }
        };

        match self.peek() {
            Some('\'') => {
                self.bump();
                self.push(TokenKind::Char, start, self.pos, value.to_string());
            }
            Some('\n') | None => {
                self.error(
                    "E0105",
                    "unterminated character literal",
                    Span::new(start, self.pos),
                );
            }
            Some(_) => {
                while let Some(c) = self.peek() {
                    if c == '\'' || c == '\n' {
                        break;
                    }
                    self.bump();
                }
                if self.peek() == Some('\'') {
                    self.bump();
                }
                self.error(
                    "E0106",
                    "character literal must contain exactly one character",
                    Span::new(start, self.pos),
                );
            }
        }
    }

    /// Consume one escape sequence; the backslash is already consumed.
    fn escape(&mut self, start: usize) -> Option<char> {
        let c = match self.bump() {
            Some(c) => c,
            None => {
                self.error("E0101", "unterminated literal", Span::new(start, self.pos));
                return None;
            }
        };
        match c {
            'n' => Some('\n'),
            't' => Some('\t'),
            'r' => Some('\r'),
            '0' => Some('\0'),
            '\\' => Some('\\'),
            '"' => Some('"'),
            '\'' => Some('\''),
            other => {
                self.error(
                    "E0102",
                    format!("invalid escape sequence `\\{other}`"),
                    Span::new(start, self.pos),
                );
                None
            }
        }
    }

    fn operator(&mut self) {
        let start = self.pos;
        let two = self.rest().chars().take(2).collect::<String>();
        let (kind, width) = match two.as_str() {
            "->" => (TokenKind::Arrow, 2),
            "=>" => (TokenKind::FatArrow, 2),
            "==" => (TokenKind::EqEq, 2),
            "!=" => (TokenKind::NotEq, 2),
            "<=" => (TokenKind::Le, 2),
            ">=" => (TokenKind::Ge, 2),
            "&&" => (TokenKind::AndAnd, 2),
            "||" => (TokenKind::OrOr, 2),
            ".." => (TokenKind::DotDot, 2),
            _ => {
                let kind = match self.peek() {
                    Some('+') => TokenKind::Plus,
                    Some('-') => TokenKind::Minus,
                    Some('*') => TokenKind::Star,
                    Some('/') => TokenKind::Slash,
                    Some('%') => TokenKind::Percent,
                    Some('<') => TokenKind::Lt,
                    Some('>') => TokenKind::Gt,
                    Some('!') => TokenKind::Bang,
                    Some('&') => TokenKind::Amp,
                    Some('=') => TokenKind::Eq,
                    Some('(') => TokenKind::LParen,
                    Some(')') => TokenKind::RParen,
                    Some('[') => TokenKind::LBracket,
                    Some(']') => TokenKind::RBracket,
                    Some('{') => TokenKind::LBrace,
                    Some('}') => TokenKind::RBrace,
                    Some(',') => TokenKind::Comma,
                    Some(':') => TokenKind::Colon,
                    Some('.') => TokenKind::Dot,
                    Some(other) => {
                        self.bump();
                        let span = Span::new(start, self.pos);
                        let mut diag = Diagnostic::error(
                            "E0100",
                            format!("unexpected character `{other}`"),
                            span,
                        );
                        if !other.is_ascii() {
                            diag = diag.with_help(
                                "identifiers are ASCII; string and character literals accept Unicode",
                            );
                        }
                        self.diagnostics.push(diag);
                        return;
                    }
                    None => return,
                };
                (kind, 1)
            }
        };
        for _ in 0..width {
            self.bump();
        }
        self.push(kind, start, self.pos, String::new());
    }
}

fn keyword(text: &str) -> Option<TokenKind> {
    use TokenKind::*;
    Some(match text {
        "fn" => Fn,
        "let" => Let,
        "var" => Var,
        "return" => Return,
        "if" => If,
        "else" => Else,
        "while" => While,
        "true" => True,
        "false" => False,
        "for" => For,
        "in" => In,
        "struct" => Struct,
        "enum" => Enum,
        "match" => Match,
        "impl" => Impl,
        "extern" => Extern,
        "loop" => Loop,
        "break" => Break,
        "continue" => Continue,
        "import" => Import,
        "pub" => Pub,
        "const" => Const,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        let out = lex(src);
        assert!(
            out.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            out.diagnostics
        );
        out.tokens.into_iter().map(|t| t.kind).collect()
    }

    fn codes(src: &str) -> Vec<&'static str> {
        lex(src).diagnostics.iter().map(|d| d.code).collect()
    }

    #[test]
    fn lexes_a_function() {
        assert_eq!(
            kinds("fn main() { print(1) }"),
            vec![
                TokenKind::Fn,
                TokenKind::Ident,
                TokenKind::LParen,
                TokenKind::RParen,
                TokenKind::LBrace,
                TokenKind::Ident,
                TokenKind::LParen,
                TokenKind::Int,
                TokenKind::RParen,
                TokenKind::RBrace,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn keywords_are_case_sensitive() {
        assert_eq!(
            kinds("fn Fn LET let"),
            vec![
                TokenKind::Fn,
                TokenKind::Ident,
                TokenKind::Ident,
                TokenKind::Let,
                TokenKind::Eof
            ]
        );
    }

    #[test]
    fn import_is_a_keyword() {
        assert_eq!(
            kinds("import math_utils"),
            vec![TokenKind::Import, TokenKind::Ident, TokenKind::Eof]
        );
    }

    #[test]
    fn extern_is_an_implemented_keyword() {
        assert_eq!(
            kinds("extern fn kd_version() -> Int"),
            vec![
                TokenKind::Extern,
                TokenKind::Fn,
                TokenKind::Ident,
                TokenKind::LParen,
                TokenKind::RParen,
                TokenKind::Arrow,
                TokenKind::Ident,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn identifiers_allow_digits_and_underscores() {
        let out = lex("foo_1 _bar");
        assert_eq!(out.tokens[0].text, "foo_1");
        assert_eq!(out.tokens[1].text, "_bar");
    }

    #[test]
    fn integers_allow_separators() {
        let out = lex("1_000_000");
        assert_eq!(out.tokens[0].kind, TokenKind::Int);
        assert_eq!(out.tokens[0].text, "1000000");
    }

    #[test]
    fn hex_integers() {
        let out = lex("0xFF 0x10_20 0x0");
        assert_eq!(
            out.tokens.iter().map(|t| t.text.clone()).collect::<Vec<_>>(),
            vec!["0xFF", "0x1020", "0x0", ""]
        );
        assert_eq!(out.diagnostics.len(), 0);
    }

    #[test]
    fn bare_hex_prefix_is_rejected() {
        let out = lex("0x ZZ");
        assert_eq!(out.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(), vec!["E0103"]);
    }

    #[test]
    fn floats() {
        assert_eq!(kinds("1.5 2e3 1.5e-3"), vec![TokenKind::Float, TokenKind::Float, TokenKind::Float, TokenKind::Eof]);
    }

    #[test]
    fn a_dot_after_an_integer_is_not_a_float() {
        assert_eq!(kinds("1.5"), vec![TokenKind::Float, TokenKind::Eof]);
        // Since field access exists, `1.foo` lexes as separate tokens.
        assert_eq!(
            kinds("1.foo"),
            vec![
                TokenKind::Int,
                TokenKind::Dot,
                TokenKind::Ident,
                TokenKind::Eof
            ]
        );
    }

    #[test]
    fn string_escapes_are_decoded() {
        let out = lex(r#""a\nb\t\"c\\d""#);
        assert_eq!(out.tokens[0].text, "a\nb\t\"c\\d");
    }

    #[test]
    fn char_literals() {
        let out = lex(r"'a' '\n' '\''");
        assert_eq!(out.tokens[0].text, "a");
        assert_eq!(out.tokens[1].text, "\n");
        assert_eq!(out.tokens[2].text, "'");
    }

    #[test]
    fn comments_run_to_end_of_line() {
        assert_eq!(kinds("// hi\nfn"), vec![TokenKind::Newline, TokenKind::Fn, TokenKind::Eof]);
    }

    #[test]
    fn newlines_are_tokens() {
        assert_eq!(
            kinds("let a = 1\nlet b = 2"),
            vec![
                TokenKind::Let,
                TokenKind::Ident,
                TokenKind::Eq,
                TokenKind::Int,
                TokenKind::Newline,
                TokenKind::Let,
                TokenKind::Ident,
                TokenKind::Eq,
                TokenKind::Int,
                TokenKind::Eof
            ]
        );
    }

    #[test]
    fn spans_cover_the_token() {
        let out = lex("let name = 42");
        let name = &out.tokens[1];
        assert_eq!(name.text, "name");
        assert_eq!(&"let name = 42"[name.span.start..name.span.end], "name");
    }

    #[test]
    fn unterminated_string_is_reported_once() {
        assert_eq!(codes("\"abc"), vec!["E0101"]);
    }

    #[test]
    fn invalid_escape_is_reported() {
        assert_eq!(codes(r#""\q""#), vec!["E0102"]);
    }

    #[test]
    fn integer_overflow_is_reported() {
        assert_eq!(codes("9223372036854775808"), vec!["E0103"]);
    }

    #[test]
    fn empty_char_literal_is_reported() {
        assert_eq!(codes("''"), vec!["E0106"]);
    }

    #[test]
    fn multi_char_literal_is_reported() {
        assert_eq!(codes("'ab'"), vec!["E0106"]);
    }

    #[test]
    fn unterminated_char_is_reported() {
        assert_eq!(codes("'a"), vec!["E0105"]);
    }

    #[test]
    fn bare_ampersand_outside_types_is_a_parser_error() {
        // M36a: `&` lexes (it is legal in parameter type position); a
        // stray one in expression position is rejected by the parser.
        let want: Vec<TokenKind> =
            vec![TokenKind::Ident, TokenKind::Amp, TokenKind::Ident, TokenKind::Eof];
        assert_eq!(kinds("a & b"), want);
        assert!(codes("a & b").is_empty()); // lexer clean
    }
}
