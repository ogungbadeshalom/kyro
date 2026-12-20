# ADR-0004: Validate the front end with an interpreter before static checking and LLVM

- Status: accepted
- Date: 2026-12-20
- Update: Milestone 2 delivered `kyro-semantics` as planned. The runtime
  checks described below are now defensive post-conditions; the static
  checker is the primary enforcement point.

## Context

The brief orders the foundation as lexer, parser, AST, diagnostics, and a
minimal interpreter, then says: "After this milestone, proceed to static type
checking and native LLVM compilation." LLVM is not installed on the
development machine, and the type system (phase 4) is a separate milestone.

## Decision

Milestone 1 ends with a small tree-walking interpreter. It is not a product
component:

- It resolves names, checks annotations, parameter types, return types,
  arity, and operators at run time, using the same error codes the static
  checker will later use.
- `kyro check` therefore reports lexical and syntax errors only for now;
  semantic errors are reported by `kyro run`. This is documented in the CLI
  help, the specification, and `PROJECT_STATUS.md`.
- There is no `kyro-semantics` crate yet. It is created in milestone 2 with a
  defined responsibility, rather than as an empty placeholder now.
- The interpreter is not optimized and will be replaced as the execution path
  by Kyro IR + LLVM; it may remain as a test oracle for small programs.

## Alternatives considered

- **Build the type checker in milestone 1 too.** It would make `kyro check`
  fully meaningful immediately, but doubles the milestone and blurs the phase
  order the brief prescribes. Rejected for scope; it is the very next step.
- **Skip execution until LLVM exists.** Leaves the front end unvalidated on
  real programs and blocks the "Hello World runs" acceptance criterion.
  Rejected.

## Consequences

- Some errors (`E0001`, `E0300`, `E0301`, `E040x`, `E0500`) are currently
  runtime errors. When `kyro-semantics` lands they become compile-time
  diagnostics, and the interpreter can assume a checked program.
- The interpreter caps call depth at 512 and runs on a 32 MiB stack; native
  code will not have that cap.
- Tests written against interpreter behaviour (especially error codes) are the
  contract the static checker must preserve.
