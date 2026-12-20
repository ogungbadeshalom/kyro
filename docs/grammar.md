# Kyro Grammar (implemented)

EBNF for the subset accepted by `kyro-parser`. Terminal tokens
come from `kyro-lexer`.

```ebnf
program     = { NEWLINE } { function { NEWLINE } } EOF ;

function    = "fn" IDENT "(" [ params ] ")" [ "->" type ] block ;
params      = param { "," NEWLINE* param } [ "," ] NEWLINE* ;
param       = IDENT ":" type ;
type        = IDENT ;

block       = "{" NEWLINE* { statement NEWLINE* } "}" ;

statement   = let | assign | return | if | while | for | loop | break | continue | expr ;
let         = ( "let" | "var" ) IDENT [ ":" type ] "=" expr ;
assign      = IDENT "=" expr ;
return      = "return" [ expr ] ;
if          = "if" expr block [ "else" ( if | block ) ] ;
while       = "while" expr block ;
for         = "for" IDENT "in" expr ".." expr block ;
loop        = "loop" block ;
break       = "break" ;
continue    = "continue" ;

expr        = or ;
or          = and { "||" NEWLINE* and } ;
and         = equality { "&&" NEWLINE* equality } ;
equality    = comparison { ( "==" | "!=" ) NEWLINE* comparison } ;
comparison  = additive { ( "<" | "<=" | ">" | ">=" ) NEWLINE* additive } ;
additive    = multiplicative { ( "+" | "-" ) NEWLINE* multiplicative } ;
multiplicative = unary { ( "*" | "/" | "%" ) NEWLINE* unary } ;
unary       = ( "-" | "!" ) unary | primary ;
primary     = INT | FLOAT | STRING | CHAR | "true" | "false"
            | IDENT [ "(" NEWLINE* [ args ] ")" ]
            | "(" NEWLINE* expr NEWLINE* ")" ;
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

`struct enum match import pub const` are lexed as
keywords and rejected by the parser with `E0202` ("reserved and not
implemented yet"). They cannot be used as identifiers. `break`/`continue`
(Milestone 3.5), `for`/`in`/`..` (Milestone 3.6), and `loop` (Milestone 5.5)
are now part of the language.

## Notes on the implemented parser

- The parser is recursive descent for statements and a Pratt parser for
  expressions; precedence levels are the numbers in `kyro-parser::binary_op`.
- On a syntax error the parser resynchronises to the next newline (skipping
  balanced `{ ... }` groups) or, at top level, to the next `fn`, so one mistake
  usually produces one diagnostic.
- Call targets are plain identifiers (`IDENT "(" ... ")"`), not general
  expressions.

Not in the grammar yet: `struct`, `enum`, `match`,
`import`, `pub`, `const`, module paths, method calls, array and
tuple types, generic parameters.
