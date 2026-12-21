# Kyro Grammar (implemented)

EBNF for the subset accepted by `kyro-parser`. Terminal tokens
come from `kyro-lexer`.

```ebnf
program     = { NEWLINE } { import_decl } { ( function | struct_decl | enum_decl | impl_decl ) { NEWLINE } } EOF ;

import_decl = "import" IDENT NEWLINE* ;

impl_decl   = "impl" IDENT "{" NEWLINE* { method_decl } "}" NEWLINE* ;
method_decl = "fn" IDENT "(" [ params ] ")" [ "->" type ] block ;

struct_decl = "struct" IDENT [ type_params ] "{" NEWLINE* [ fields ] "}" NEWLINE* ;
fields      = field { "," NEWLINE* field } [ "," ] NEWLINE* ;
field       = IDENT ":" type ;

enum_decl   = "enum" IDENT [ type_params ] "{" NEWLINE* [ variants ] "}" NEWLINE* ;
variants    = variant { "," NEWLINE* variant } [ "," ] NEWLINE* ;
variant     = IDENT [ "(" [ types ] ")" ] ;
type_params = "<" IDENT { "," NEWLINE* IDENT } [ "," ] ">" ;
types       = type { "," NEWLINE* type } [ "," ] NEWLINE* ;

function    = "fn" IDENT [ type_params ] "(" [ params ] ")" [ "->" type ] block ;
params      = param { "," NEWLINE* param } [ "," ] NEWLINE* ;
param       = "self" | IDENT ":" type ;
type        = IDENT ;

block       = "{" NEWLINE* { statement NEWLINE* } "}" ;

statement   = let | assign | field_assign | return | if | while | for | loop | break | continue | expr ;
let         = ( "let" | "var" ) IDENT [ ":" type ] "=" expr ;
assign      = IDENT "=" expr ;
field_assign= IDENT "." IDENT "=" expr ;
return      = "return" [ expr ] ;
if          = "if" expr block [ "else" ( if | block ) ] ;
while       = "while" expr block ;
for         = "for" IDENT "in" expr ".." expr block ;
loop        = "loop" block ;
break       = "break" ;
continue    = "continue" ;

expr        = or ;
match_expr  = "match" expr "{" NEWLINE* { match_arm } "}" ;
match_arm   = pattern [ "if" expr ] "=>" NEWLINE* expr NEWLINE* [ "," ] NEWLINE* ;
pattern     = IDENT [ "(" [ pattern_bindings ] ")" ] | "_" ;
pattern_bindings = IDENT { "," NEWLINE* IDENT } [ "," ] NEWLINE* ;
or          = and { "||" NEWLINE* and } ;
and         = equality { "&&" NEWLINE* equality } ;
equality    = comparison { ( "==" | "!=" ) NEWLINE* comparison } ;
comparison  = additive { ( "<" | "<=" | ">" | ">=" ) NEWLINE* additive } ;
additive    = multiplicative { ( "+" | "-" ) NEWLINE* multiplicative } ;
multiplicative = unary { ( "*" | "/" | "%" ) NEWLINE* unary } ;
unary       = ( "-" | "!" ) unary | primary ;
primary     = INT | FLOAT | STRING | CHAR | "true" | "false"
            | IDENT [ call_or_literal | { "." IDENT } ]
            | "(" NEWLINE* expr NEWLINE* ")"
            | match_expr ;
call_or_literal = "(" NEWLINE* [ args ] ")" | "{" NEWLINE* [ struct_fields ] "}" ;
struct_fields = IDENT ":" expr { "," NEWLINE* IDENT ":" expr } [ "," ] NEWLINE* ;
args        = expr { "," NEWLINE* expr } [ "," ] NEWLINE* ;
```

## Newline rules

- A newline ends a statement.
- Newlines are ignored inside `( ... )` (parameter lists, argument lists,
  grouping).
- A newline is ignored directly after a binary operator, so an expression can
  wrap to the next line.
- `else` may follow `}` on the same line or after one or more newlines.
- Blank lines and lines containing only comments are ignored.

## Reserved words

`import pub const` are lexed as
keywords and rejected by the parser with `E0202` ("reserved and not
implemented yet"). They cannot be used as identifiers. `break`/`continue`
(Milestone 3.5), `for`/`in`/`..` (Milestone 3.6), `loop` (Milestone 5.5),
and `enum`/`match`/`=>`/`_` (Milestone 10) are now part of the language.

## Notes on the implemented parser

- The parser is recursive descent for statements and a Pratt parser for
  expressions; precedence levels are the numbers in `kyro-parser::binary_op`.
- On a syntax error the parser resynchronises to the next newline (skipping
  balanced `{ ... }` groups) or, at top level, to the next `fn`, so one mistake
  usually produces one diagnostic.
- Call targets are plain identifiers (`IDENT "(" ... ")"`), not general
  expressions.
- A struct literal is an identifier followed by `{` and a `field: expr`
  list (`Name { x: 1, y: 2 }`); an identifier followed by `(` is a call.
- Postfix field access (`p.x`) chains (`p.x.y` is parsed, though nested
  struct fields are not typeable yet — see language-spec.md) and applies
  to call results (`make(3, 4).x`, supported since Milestone 8).
- A postfix `.` IDENT followed by `(` is a method call
  (`recv.method(args)`, Milestone 11); followed by anything else it is
  field access. In `impl` blocks the first parameter may be the bare
  keyword-free `self` (no `: Type`).

- Match arms are separated by newlines (commas optional after an arm);
  `=>` separates pattern from body; an arm may carry a guard
  (`pattern if condition => body`). `match` is parsed as a primary
  expression, so `return match c { ... }` works.
- Pattern payload bindings (`Circle(x, y)`, M10b) are parsed; a bare
  `_` lexes as the wildcard token, and `_`-prefixed identifiers remain
  ordinary identifiers.

Not in the grammar yet: `pub`, `const`, module paths (`mod::item`),
selective imports, method
calls, array and
tuple types, generic parameters. (`struct` declarations, struct
literals, and field access joined the language in Milestone 7; `enum`
declarations and the `match` expression in Milestone 10; `import`
declarations and multi-file programs in Milestone 12 — `import name`
must precede all other top-level items and resolves to `name.kyro` in
the same directory.)
