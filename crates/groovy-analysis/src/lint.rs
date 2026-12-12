//! Conservative static Groovy lint diagnostics.
//!
//! Rules are based only on parser and semantic evidence. Dynamic or unresolved
//! references are not treated as certain errors.

use crate::{ReferenceAccess, SemanticModel, SymbolKind};
use groovy_syntax::{GroovyDocument, SyntaxRange};

/// Severity of one lint finding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LintSeverity {
    Error,
    Warning,
    Information,
}

/// A stable, source-ranged lint finding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LintDiagnostic {
    pub rule_id: &'static str,
    pub severity: LintSeverity,
    pub message: String,
    pub range: SyntaxRange,
}

/// Run the built-in high-confidence Groovy lint rules.
pub fn lint(document: &GroovyDocument) -> Vec<LintDiagnostic> {
    let mut diagnostics = document
        .diagnostics()
        .into_iter()
        .map(|diagnostic| LintDiagnostic {
            rule_id: "groovy/syntax-error",
            severity: LintSeverity::Error,
            message: diagnostic.message,
            range: diagnostic.range,
        })
        .collect::<Vec<_>>();

    // Semantic analysis of a recovered tree can produce misleading results.
    if !diagnostics.is_empty() {
        return diagnostics;
    }

    let model = SemanticModel::analyze(document);
    for symbol in model
        .symbols
        .iter()
        .filter(|symbol| symbol.kind == SymbolKind::Local)
    {
        let references = model
            .references
            .iter()
            .filter(|reference| reference.resolved_symbol == Some(symbol.id))
            .collect::<Vec<_>>();
        let is_read = references
            .iter()
            .any(|reference| reference.access == ReferenceAccess::Read);
        let has_unresolved_same_name = model
            .references
            .iter()
            .any(|reference| reference.name == symbol.name && reference.resolved_symbol.is_none());

        if !is_read && !has_unresolved_same_name {
            diagnostics.push(LintDiagnostic {
                rule_id: "groovy/unused-local",
                severity: LintSeverity::Warning,
                message: format!("local variable '{}' is never read", symbol.name),
                range: symbol.range.clone(),
            });
        }
    }

    diagnostics.sort_by(|left, right| {
        left.range
            .bytes
            .start
            .cmp(&right.range.bytes.start)
            .then_with(|| left.rule_id.cmp(right.rule_id))
    });
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;
    use groovy_syntax::PositionEncoding;

    fn lint_source(source: &str) -> Vec<LintDiagnostic> {
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        lint(&document)
    }

    #[test]
    fn reports_parser_errors_with_stable_rule_and_range() {
        let diagnostics = lint_source("def value = (");
        assert!(!diagnostics.is_empty());
        assert!(diagnostics
            .iter()
            .all(|item| item.rule_id == "groovy/syntax-error"));
        assert!(diagnostics
            .iter()
            .all(|item| item.severity == LintSeverity::Error));
    }

    #[test]
    fn reports_unused_locals_but_not_read_locals() {
        let diagnostics = lint_source("def unused = 1\ndef used = 2\nprintln used\n");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].rule_id, "groovy/unused-local");
        assert_eq!(
            diagnostics[0].message,
            "local variable 'unused' is never read"
        );
    }

    #[test]
    fn reports_write_only_locals() {
        let diagnostics = lint_source("def value = 1\nvalue = 2\n");
        assert!(diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/unused-local"));
    }

    #[test]
    fn does_not_guess_about_unresolved_dynamic_references() {
        let diagnostics = lint_source("def value = 1\ndynamicCall(value)\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/unused-local"));
    }

    #[test]
    fn diagnostics_are_sorted_by_source_range() {
        let diagnostics = lint_source("def second = 2\ndef first = 1\n");
        assert!(diagnostics
            .windows(2)
            .all(|pair| { pair[0].range.bytes.start <= pair[1].range.bytes.start }));
    }
}
