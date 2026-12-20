# Contributing to Kyro

## Ground rules

- Keep the workspace buildable and `cargo test --workspace` green.
- Add tests with every feature, including one for each new diagnostic. Negative
  tests matter as much as positive ones.
- Do not couple the front end to LLVM. Semantics live in Kyro crates, not in
  the backend.
- Never claim a feature works until a test proves it. Update
  `PROJECT_STATUS.md` when a milestone changes.
- No new dependency without an ADR in `docs/decisions/` explaining why the
  standard library is not enough.

## Workflow

1. Pick the next incomplete item from `PROJECT_STATUS.md` / `docs/roadmap.md`.
2. Write the failing test first.
3. Implement the smallest change that makes it pass.
4. Run `cargo test --workspace`.
5. Update docs and `PROJECT_STATUS.md` if behavior or scope changed.
6. Commit one logical milestone per commit.

## Diagnostics

Every diagnostic has a stable code, a span, and (when possible) a `help:` line.

| Range  | Stage |
|--------|-------|
| E0001  | name resolution / bindings |
| E01xx  | lexer |
| E02xx  | parser |
| E03xx  | calls and function signatures |
| E04xx  | types and operations |
| E05xx  | program entry point |
| E06xx  | runtime limits |
