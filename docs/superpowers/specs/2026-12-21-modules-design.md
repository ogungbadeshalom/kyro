# Modules design (M12)

## Intent

Kyro programs are currently one file. Before programs can grow, they need to be
split across files. This milestone adds minimal, flat modules: `import name`
merges every top-level item from `name.kyro` (same directory) into the program.

## Approach

Three options were considered:

- **A. Flat merge (chosen).** `import math_utils` loads `math_utils.kyro` from
  the same directory and merges its items into one program. Items are used by
  plain name. Collisions across files are duplicate-definition errors. Cycles
  are errors. Smallest change that fully solves splitting a program.
- **B. Selective imports.** A plus `import m (a, b)`. More resolution work,
  marginal benefit now.
- **C. Qualified namespaces.** `math_utils::double(x)` keeps module prefixes
  through every stage. Real design, but touches parser, resolver, checker,
  methods, and codegen naming — several times the work of A.

B and C can be layered on top of A later without rework.

## Design

- Syntax: `import math_utils` at the top of the file, before other items.
  `import` becomes a keyword.
- Resolution: `name.kyro` in the same directory as the importing file.
  Transitive: a imports b imports c → a sees both. Cycle → E0251.
- Missing module file → E0250.
- Cross-file name collisions → duplicate-definition error (E0302 semantics).
- `main()` must exist exactly once, in the entry file.
- No `pub` keyword: everything is public. No selective imports, no qualified
  names, no packages — deferred.
- Spans gain a `file: u32` index (default 0, existing code unchanged).
  `render` takes the list of `(path, source)` pairs. Entry file = 0; each
  imported file gets the next index.
- Pipeline: `load(entry)` → lex/parse each file → merge into one `Program` →
  check/run/codegen as before. Interpreter, IR, codegen untouched.

## New diagnostics

- E0250 module not found
- E0251 import cycle

## Tests

Two-file fixtures: cross-file functions, structs, enums, methods; transitive
imports; cycle error; missing module error; collision error; `kyro run`
end-to-end on a multi-file example; new `examples/modules/`. All existing
tests stay green.

## Out of scope (deferred)

Selective imports, qualified names, `pub`, packages.
