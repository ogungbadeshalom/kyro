# SDD ledger — plan: docs/superpowers/plans/2026-12-21-generics.md

Suite baseline: 244/244 green at c0d7920.
Pre-flight: T4 consumes T2 tables + T3's check path; T5 consumes T1–T4; no conflicts found (interfaces flow forward only).
Task 1: complete (commit 78e9435, cargo test -> 248 passed)
Task 2: complete (commit e4a45f7, cargo test --workspace -> 250 passed). Notes: GenericFn holds decl clone (FnDecl) not a resolved sig; symbolic signature resolution deferred to instantiation via substitution. Ruling: mangled String uses Str for Type::String (matches Type__method style).
Task 3: Ruling: plan's bad(1) test case is Int+Int (legal, no E0400) - amended to bad("s") (String+Int) so the instantiation error fires - cost if wrong: none, same code path exercised
