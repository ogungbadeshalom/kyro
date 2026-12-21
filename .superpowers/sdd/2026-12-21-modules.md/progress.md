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

Final review: fresh subagent (ses_d67f96811ffeeZ8zCNB3uQNsbM), 242/242 verified.
Final: fixed Finding 1 (Critical) — cycle detection only caught cycles through the entry; loader restructured from BFS to recursive load_imports_of with in_progress held during nested imports. Tests self_import_is_a_cycle + cycle_not_through_the_entry_is_detected RED→GREEN, suite 244/244.
Final: fixed Finding 2 (Important) — entry-file lex/parse errors render with source+caret again (file-0 spans render against entry_source in frontend). check_reports_syntax_errors_without_running strengthened (bad.kyro:1 + snippet) RED→GREEN, suite 244/244.
Final: fixed Finding 3 (Minor, folded in) — module doc said breadth-first; loading is depth-first; doc corrected to match code (comment-only, no behavior).
Final: minor (deferred): Finding 4 — E0251 message names the importing module as "X imports itself (directly or through its imports)" without the full a -> b -> a chain; diagnostic is correct and actionable, full chain-building is polish.
Final: minor (deferred): Finding 5 — public load() misreports an unreadable entry as E0250; CLI avoids it via load_entry; a library caller could get a misleading message.
Final: minor (deferred): Finding 6 — per-file Program clone to read .imports; wasteful but harmless.
