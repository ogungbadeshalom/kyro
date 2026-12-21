# SDD ledger — plan: docs/superpowers/plans/2026-12-21-modules.md

Pre-flight: Task 1→2→3→4→5 are a chain (Span.file → keyword → Program.imports → load() → frontend()); Task 4 consumes Task 1's set_file/current_file and Task 3's Program.imports; Task 5 consumes Task 4's load() and Task 1's render_files. No conflicts found in interface signatures.

Ruling: work proceeds directly on main (no worktree) — the established workflow for M1–M11 in this repo, confirmed by the user choosing "native" again after 11 milestones of main-branch commits.

Pre-flight: Task 1 sets set_file/current_file/render_files; Task 4 load() and Task 5 CLI both consume. Task 3 Program.imports consumed by Task 4 loader. Interfaces consistent.

Task 1: complete (commits c75cfbb, tests: cargo test --workspace → 225/225)

Ruling: Task 2 — `TokenKind::Import` already existed in the lexer (defined alongside Pub/Const in an earlier milestone); no production change needed. Added the plan's pinning test `import_is_a_keyword` only (it passed immediately, as expected for existing behavior).
Task 2: complete (commits aa3c8f0, tests: cargo test -p kyro-lexer → 19/19)

Ruling: Task 3 — Token payload is `Token.text`, not a tuple variant; `import_decl` reads `name_token.text` after an `Ident` kind check. (Implementation detail, interface unchanged.)
Task 3: complete (commits ad787ba, tests: cargo test --workspace → 229/229)

Ruling: Task 4 — Kyro has no implicit trailing-expression returns (spec 4.3: explicit `return` required on every path, E0405). Initial loader fixtures used expression bodies like `fn double(x: Int) -> Int { x * 2 }` and failed E0405 on the single-file path too; fixtures corrected to explicit `return`. Not a compiler bug. Cost if wrong: fixtures are the only loss; no production code changed.
Ruling: Task 4 — mid-task `git checkout ad787ba -- crates/kyro-parser/src/lib.rs` (for a failed experiment) reverted the `mod load;` wiring; re-added it. Lesson: don't checkout lib.rs to test old behavior; use a scratch crate instead.
Task 4: complete (commits b089e31, tests: cargo test --workspace → 236/236)

Ruling: Task 5 — an unreadable entry file keeps its long-standing "kyro: cannot read" CLI error (distinct from an import's E0250); load gained `load_entry(path, &source)` so the CLI pre-reads the entry file. Existing test `missing_file_is_reported` pins this.
Ruling: Task 5 — load-time diagnostics (E0250/E0251/parse errors in imports) render message+help only, without source context, because the loader doesn't return sources on error; the messages carry file paths. Full span rendering stays for post-check diagnostics, which is where spans matter.
Task 5: complete (commits 94bd635, tests: cargo test --workspace → 240/240)

Task 6: complete (commits 2a9cc4d, tests: cargo test --workspace → 242/242)
