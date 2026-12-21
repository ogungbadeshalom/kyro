//! The multi-file loader.
//!
//! Reads the entry file, follows `import` declarations breadth-first, and
//! merges every file's top-level items into one `Program`. Modules resolve to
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
        // The entry file is on the stack from the start; importing it back is
        // a cycle.
        in_progress: vec![canonical(entry)],
    };
    loader.parse_and_queue(entry, source.to_string())?;
    load_rest(loader)
}

fn load_rest(mut loader: Loader) -> Result<LoadOutput, Vec<Diagnostic>> {
    let entry = loader.files.first().map(|(path, _, _)| path.clone());
    let mut queue: Vec<(PathBuf, String, Span)> = entry
        .map(|entry| {
            imports_of(loader.files.first().map(|(_, program, _)| program.clone()), &entry)
        })
        .unwrap_or_default();

    while let Some((path, name, name_span)) = queue.pop() {
        let canonical = canonical(&path);
        if loader.loaded.contains(&canonical) {
            continue;
        }
        if loader.in_progress.contains(&canonical) {
            let mut chain = name.clone();
            let mut current = canonical;
            for ancestor in loader.in_progress.iter().rev() {
                chain = format!(
                    "{} -> {}",
                    ancestor
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    chain
                );
                if ancestor == &current {
                    break;
                }
                current = ancestor.clone();
            }
            return Err(vec![Diagnostic::error(
                "E0251",
                format!("import cycle detected: {chain}"),
                name_span,
            )]);
        }
        loader.in_progress.push(canonical.clone());
        let source = match std::fs::read_to_string(&path) {
            Ok(source) => source,
            Err(_) => return Err(vec![module_not_found(&name, &path, name_span)]),
        };
        loader.parse_and_queue(&path, source)?;
        let parsed = loader.files.last().map(|(_, program, _)| program.clone());
        loader.in_progress.pop();
        loader.loaded.insert(canonical);
        if let Some(program) = parsed {
            for import in &program.imports {
                queue.push((
                    module_path(&path, &import.name),
                    import.name.clone(),
                    import.name_span,
                ));
            }
        }
    }

    let mut merged = Program {
        imports: Vec::new(),
        functions: Vec::new(),
        structs: Vec::new(),
        enums: Vec::new(),
        impls: Vec::new(),
        span: Span::default(),
    };
    let mut span: Option<Span> = None;
    let mut files = Vec::new();
    for (path, program, source) in loader.files.drain(..) {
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

/// The `(path, name, span)` imports a parsed file asks for.
fn imports_of(
    program: Option<kyro_ast::Program>,
    importing_file: &Path,
) -> Vec<(PathBuf, String, Span)> {
    program
        .map(|program| {
            program
                .imports
                .iter()
                .map(|import| {
                    (
                        module_path(importing_file, &import.name),
                        import.name.clone(),
                        import.name_span,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}
