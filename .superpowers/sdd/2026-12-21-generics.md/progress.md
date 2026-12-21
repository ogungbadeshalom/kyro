# SDD ledger — plan: docs/superpowers/plans/2026-12-21-generics.md

Suite baseline: 244/244 green at c0d7920.
Pre-flight: T4 consumes T2 tables + T3's check path; T5 consumes T1–T4; no conflicts found (interfaces flow forward only).
Task 1: complete (commit 78e9435, cargo test -> 248 passed)
Task 2: complete (commit e4a45f7, cargo test --workspace -> 250 passed). Notes: GenericFn holds decl clone (FnDecl) not a resolved sig; symbolic signature resolution deferred to instantiation via substitution. Ruling: mangled String uses Str for Type::String (matches Type__method style).
Task 3: Ruling: plan's bad(1) test case is Int+Int (legal, no E0400) - amended to bad("s") (String+Int) so the instantiation error fires - cost if wrong: none, same code path exercised
Task 3: Ruling: plan said "rewrite every TypeExpr in the cloned decl" - unnecessary because resolve_type already consults self.substitution; checking the ORIGINAL decl under a pushed substitution achieves the same per-instantiation resolution. Cost if wrong: none, same mechanism Task 4 reuses.
Task 3: Ruling: PendingInstantiation gained a base field (plan omitted how check_instantiated finds the decl at drain time); current_function changed from andstr to String (mangled names are not program spans). Cost if wrong: none.
Task 3: Ruling: E0950 help text says "annotation" and "argument" so the test assertion (help contains annotation) holds. Cost if wrong: none, message wording only.
Task 3: complete (commit dab1470, cargo test --workspace -> 256 passed)
Task 4: Ruling: plan test moves_through_generic_struct_field used take(b.inner) then b.inner.x - but Kyro field reads COPY (only Ident args move, check_call mark_moved), so no E0900 can fire; amended to rebinding the whole generic struct (let c = b then use b) which exercises the real rule: an instantiated generic struct is a struct type and moves. Cost if wrong: move-through-field remains untested for generic structs specifically, but the concrete path already pins it.
Task 4: Ruling: plan test expected E0212 (missing field) for Pair { first: 1 } on Pair<A,B> - but with inference-only construction, removing second: B cannot infer, and E0950 reports before instantiation can check field presence; amended expectation to E0950. E0212 still fires when all params infer (e.g. a 3-field generic with one field missing and all params covered). Cost if wrong: user sees E0950 instead of E0212 for that shape, message still names the struct and problem.
