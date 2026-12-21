//! The multi-file loader.
//!
//! Reads the entry file and follows `import` declarations depth-first (each
//! module's imports load before the next sibling), merging every file's
//! top-level items into one `Program`. Modules resolve to
//! `<dir-of-importing-file>/name.kyro`. Already-loaded modules are skipped, so
//! diamond imports load once; a module re-entered while still being loaded is
//! an import cycle. Collision detection is not done here — the merged program
//! goes through `kyro_semantics::check`, which already reports duplicates.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use kyro_ast::Program;
use kyro_diagnostics::{self, Diagnostic, Span};

#[derive(Debug)]
pub struct LoadOutput {
    pub program: Program,
    /// (path, source) in span-file-index order; the entry file is index 0.
    pub files: Vec<(String, String)>,
}

/// Load `entry` and everything it imports into one program.
pub fn load(entry: &Path) -> Result<LoadOutput, Vec<Diagnostic>> {
    let source = match std::fs::read_to_string(entry) {
        Ok(source) => source,
        Err(_) => {
            let name = entry
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Err(vec![module_not_found(&name, entry, Span::point(0))]);
        }
    };
    load_entry(entry, &source)
}
/// Like `load`, but with the entry file's source already read.
pub fn load_entry(entry: &Path, source: &str) -> Result<LoadOutput, Vec<Diagnostic>> {
    let mut loader = Loader {
        files: Vec::new(),
        loaded: HashSet::new(),
        // The entry file is on the stack for the whole load; importing it
        // back is a cycle.
        in_progress: vec![canonical(entry)],
    };
    loader.parse_and_queue(entry, source.to_string())?;
    // Load the entry's imports (and theirs, recursively) before merging.
    let entry_path = loader.files.first().map(|(path, _, _)| path.clone());
    if let Some(entry_path) = entry_path {
        loader.load_imports_of(&entry_path)?;
    }
    loader.merge()
}

impl Loader {
    /// Load every module imported by the file most recently parsed from
    /// `path`, and, recursively, their imports. A module stays on
    /// `in_progress` until its own imports are done, so any import that
    /// re-enters it — directly or through a chain — is a cycle.
    fn load_imports_of(&mut self, path: &Path) -> Result<(), Vec<Diagnostic>> {
        let program = match self.files.iter().rev().find(|(p, _, _)| p == path) {
            Some((_, program, _)) => program.clone(),
            None => return Ok(()),
        };
        for import in &program.imports {
            let import_path = module_path(path, &import.name);
            let canonical = canonical(&import_path);
            if self.loaded.contains(&canonical) {
                continue;
            }
            if self.in_progress.contains(&canonical) {
                return Err(vec![Diagnostic::error(
                    "E0251",
                    format!(
                        "import cycle detected: {} imports itself (directly or through its imports)",
                        import.name
                    ),
                    import.name_span,
                )]);
            }
            let source = match std::fs::read_to_string(&import_path) {
                Ok(source) => source,
                // Only reachable from an import statement, so naming the
                // missing module with the import's span is right.
                Err(_) => {
                    return Err(vec![module_not_found(&import.name, &import_path, import.name_span)])
                }
            };
            self.in_progress.push(canonical.clone());
            self.parse_and_queue(&import_path, source)?;
            self.load_imports_of(&import_path)?;
            self.in_progress.pop();
            self.loaded.insert(canonical);
        }
        Ok(())
    }
}

struct Loader {
    /// (path, parsed program, source text) in load order; the index is the
    /// span file index.
    files: Vec<(PathBuf, Program, String)>,
    loaded: HashSet<PathBuf>,
    in_progress: Vec<PathBuf>,
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `name.kyro` next to the importing file (one level only).
fn module_path(importing_file: &Path, name: &str) -> PathBuf {
    importing_file.parent().unwrap_or(Path::new(".")).join(format!("{name}.kyro"))
}

fn module_not_found(name: &str, path: &Path, span: Span) -> Diagnostic {
    Diagnostic::error("E0250", format!("module `{name}` not found"), span)
        .with_help(format!("expected `{}`", path.display()))
}

impl Loader {
    /// Merge all parsed files into one `Program` in load order.
    fn merge(&mut self) -> Result<LoadOutput, Vec<Diagnostic>> {
        let mut merged = Program {
            imports: Vec::new(),
            externs: Vec::new(),
            functions: Vec::new(),
            structs: Vec::new(),
            enums: Vec::new(),
            impls: Vec::new(),
            span: Span::default(),
        };
        let mut span: Option<Span> = None;
        let mut files = Vec::new();
        for (path, program, source) in self.files.drain(..) {
            merged.imports.extend(program.imports);
            merged.externs.extend(program.externs);
            merged.functions.extend(program.functions);
            merged.structs.extend(program.structs);
            merged.enums.extend(program.enums);
            merged.impls.extend(program.impls);
            span = Some(match span {
                Some(prev) => prev.merge(program.span),
                None => program.span,
            });
            files.push((path.to_string_lossy().into_owned(), source));
        }
        if let Some(span) = span {
            merged.span = span;
        }
        Ok(LoadOutput {
            program: merged,
            files,
        })
    }

    /// Parse one already-read file, appending it to `self.files`. Lex or parse
    /// diagnostics abort the load.
    fn parse_and_queue(&mut self, path: &Path, source: String) -> Result<(), Vec<Diagnostic>> {
        let file_index = self.files.len() as u32;
        kyro_diagnostics::set_file(file_index);
        let lexed = kyro_lexer::lex(&source);
        if !lexed.diagnostics.is_empty() {
            kyro_diagnostics::set_file(0);
            return Err(lexed.diagnostics);
        }
        let parsed = super::parse(&lexed.tokens);
        kyro_diagnostics::set_file(0);
        if !parsed.diagnostics.is_empty() {
            return Err(parsed.diagnostics);
        }
        self.files.push((path.to_path_buf(), parsed.program, source));
        Ok(())
    }
}
