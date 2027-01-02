//! A TypeScript behaviour module: its source with the `export` keywords blanked in place, and the
//! hooks it exports.
//!
//! craft-script runs a script, not a module, so `export function onStep(...)` would not parse
//! there. Each top-level `export` keyword is overwritten with spaces (and `export { a, b }` lists
//! removed), which keeps every line and column the author wrote, so an error still points at their
//! own `file:line:column`. The exported functions are then ordinary top-level functions the
//! driver calls by name.
use std::collections::BTreeMap;

use oxc_allocator::Allocator;
use oxc_ast::ast::{BindingPattern, Declaration, ExportDefaultDeclaration, Statement};
use oxc_parser::Parser;
use oxc_span::SourceType;

/// The hooks a behaviour module may export, in the order the driver calls them in a step.
pub const HOOKS: &[&str] = &["onStart", "onCollision", "onTrigger", "onMessage", "onUse", "onStep"];

/// Why a module was refused before it ran: where, and what to write instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

/// A behaviour module ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BehaviourModule {
    /// The module's path in the game (`scripts/mover.ts`), as its errors name it.
    pub path: String,
    /// The TypeScript with its `export`s blanked: still TypeScript, same lines and columns.
    pub source: String,
    /// Exported name to the local name it refers to (`export { step as onStep }`).
    pub exports: BTreeMap<String, String>,
    /// Lines in the source: an error past them is in the driver, not the module.
    pub lines: usize,
}

impl BehaviourModule {
    /// The local name of an exported hook, if the module exports it.
    pub fn hook(&self, name: &str) -> Option<&str> {
        self.exports.get(name).map(String::as_str)
    }

    /// Reads a module: checks that it is erasable TypeScript, finds its exports and blanks them.
    pub fn parse(path: &str, source: &str) -> Result<BehaviourModule, ModuleError> {
        // craft-script's stripper refuses what can't run (imports, enums, `**`, deep nesting) with
        // the author's positions; after it passes, the parse below is safe on any input.
        craft_script::ts::strip(source).map_err(|e| ModuleError { line: e.line, column: e.column, message: e.message })?;
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
        if let Some(e) = parsed.diagnostics.first() {
            return Err(ModuleError { line: 1, column: 1, message: e.to_string() });
        }
        let mut out = source.as_bytes().to_vec();
        let mut exports = BTreeMap::new();
        for statement in &parsed.program.body {
            match statement {
                Statement::ExportDeclaration(d) => {
                    let at = d.span.start as usize;
                    if source.get(at..at + 6) == Some("export") {
                        blank(&mut out, source, at, at + 6);
                    }
                    for name in declared(&d.declaration) {
                        exports.insert(name.clone(), name);
                    }
                }
                Statement::ExportNamedDeclaration(d) if !d.export_kind.is_type() => {
                    for s in d.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                        exports.insert(s.exported.name().to_string(), s.local.name().to_string());
                    }
                    blank(&mut out, source, d.span.start as usize, d.span.end as usize);
                }
                Statement::ExportDefaultDeclaration(d) => return Err(refuse_default(source, d)),
                _ => {}
            }
        }
        let source = String::from_utf8(out).map_err(|e| ModuleError { line: 1, column: 1, message: e.to_string() })?;
        let lines = source.lines().count().max(1);
        Ok(BehaviourModule { path: path.to_owned(), source, exports, lines })
    }
}

fn refuse_default(source: &str, d: &ExportDefaultDeclaration<'_>) -> ModuleError {
    let (line, column) = line_col(source, d.span.start as usize);
    ModuleError {
        line,
        column,
        message: "a behaviour exports its hooks by name, not as a default export: write `export function onStep(self, dt) { ... }`".into(),
    }
}

/// The names a top-level declaration binds (destructuring patterns name nothing a hook can be).
fn declared(d: &Declaration<'_>) -> Vec<String> {
    match d {
        Declaration::FunctionDeclaration(f) => f.id.iter().map(|i| i.name.to_string()).collect(),
        Declaration::ClassDeclaration(c) => c.id.iter().map(|i| i.name.to_string()).collect(),
        Declaration::VariableDeclaration(v) if !v.declare => v
            .declarations
            .iter()
            .filter_map(|decl| match &decl.id {
                BindingPattern::BindingIdentifier(b) => Some(b.name.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
    .into_iter()
    .filter(|_| !matches!(d, Declaration::FunctionDeclaration(f) if f.declare || f.body.is_none()))
    .collect()
}

/// Overwrites `src[s..e]` with spaces (one per byte), keeping line breaks.
fn blank(out: &mut [u8], src: &str, s: usize, e: usize) {
    let Some(text) = src.get(s..e) else { return };
    for (i, c) in text.char_indices() {
        if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            continue;
        }
        for b in out.iter_mut().skip(s + i).take(c.len_utf8()) {
            *b = b' ';
        }
    }
}

/// Line and column (from 1) of byte `at`.
pub(crate) fn line_col(source: &str, at: usize) -> (usize, usize) {
    let before = source.get(..at.min(source.len())).unwrap_or_default();
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before.len() - start + 1)
}
