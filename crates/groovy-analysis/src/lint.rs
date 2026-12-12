//! Conservative static Groovy lint diagnostics.
//!
//! Rules are based only on parser and semantic evidence. Dynamic or unresolved
//! references are not treated as certain errors.

use std::collections::HashSet;

use crate::{ReferenceAccess, ReferenceKind, SemanticModel, SymbolKind};
use groovy_syntax::{GroovyDocument, SyntaxNode, SyntaxRange};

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
    diagnostics.extend(unused_import_diagnostics(&model));
    for symbol in model
        .symbols
        .iter()
        .filter(|symbol| symbol.kind == SymbolKind::Local)
    {
        let is_read = model.references.iter().any(|reference| {
            reference.resolved_symbol == Some(symbol.id)
                && reference.access == ReferenceAccess::Read
        });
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

    diagnostics.extend(duplicate_map_key_diagnostics(document));
    diagnostics.extend(duplicate_switch_case_diagnostics(document));
    diagnostics.extend(assignment_in_condition_diagnostics(document));
    diagnostics.extend(constant_condition_diagnostics(document));
    diagnostics.extend(unreachable_statement_diagnostics(document));
    diagnostics.extend(empty_catch_diagnostics(document));
    diagnostics.extend(swallowed_thread_death_diagnostics(document));

    diagnostics.sort_by(|left, right| {
        left.range
            .bytes
            .start
            .cmp(&right.range.bytes.start)
            .then_with(|| left.rule_id.cmp(right.rule_id))
    });
    diagnostics
}

fn unused_import_diagnostics(model: &SemanticModel) -> Vec<LintDiagnostic> {
    let mut diagnostics = Vec::new();
    for import in &model.imports {
        if import.is_wildcard {
            continue;
        }
        let import_symbol = model
            .symbols
            .iter()
            .find(|symbol| symbol.kind == SymbolKind::Import && symbol.range == import.range)
            .map(|symbol| symbol.id);
        let used = if import.is_static {
            model.references.iter().any(|reference| {
                reference.name == import.name
                    && matches!(
                        reference.kind,
                        ReferenceKind::Variable | ReferenceKind::MethodCall
                    )
            })
        } else {
            let Some(import_symbol) = import_symbol else {
                continue;
            };
            model.references.iter().any(|reference| {
                reference.name == import.name
                    && reference.kind == ReferenceKind::Type
                    && (reference.resolved_symbol == Some(import_symbol)
                        || reference.candidates.contains(&import_symbol))
            })
        };
        if !used {
            diagnostics.push(LintDiagnostic {
                rule_id: "groovy/unused-import",
                severity: LintSeverity::Warning,
                message: format!("import '{}' is never used", import.qualified_name),
                range: import.range.clone(),
            });
        }
    }
    diagnostics
}

fn duplicate_map_key_diagnostics(document: &GroovyDocument) -> Vec<LintDiagnostic> {
    let nodes = document.nodes();
    let mut diagnostics = Vec::new();
    for map_index in 0..nodes.len() {
        if nodes[map_index].kind != "map_literal" {
            continue;
        }
        let mut seen = HashSet::new();
        for entry_index in &nodes[map_index].children {
            let entry = &nodes[*entry_index];
            if entry.kind != "map_entry" {
                continue;
            }
            let Some(key_index) = field_child(entry, &nodes, "key") else {
                continue;
            };
            let key = &nodes[key_index];
            let Some(identity) = literal_identity(document.source(), key) else {
                continue;
            };
            if !seen.insert(identity) {
                diagnostics.push(LintDiagnostic {
                    rule_id: "groovy/duplicate-map-key",
                    severity: LintSeverity::Warning,
                    message: "map literal contains a duplicate constant key".into(),
                    range: key.range.clone(),
                });
            }
        }
    }
    diagnostics
}

fn duplicate_switch_case_diagnostics(document: &GroovyDocument) -> Vec<LintDiagnostic> {
    let nodes = document.nodes();
    let mut diagnostics = Vec::new();
    for switch_index in 0..nodes.len() {
        if nodes[switch_index].kind != "switch_block" {
            continue;
        }
        let mut seen = HashSet::new();
        for case_index in &nodes[switch_index].children {
            let case = &nodes[*case_index];
            if !matches!(case.kind.as_str(), "switch_case" | "switch_arrow_case") {
                continue;
            }
            let Some(value_index) = field_child(case, &nodes, "value") else {
                continue;
            };
            let value = &nodes[value_index];
            let Some(identity) = literal_identity(document.source(), value) else {
                continue;
            };
            if !seen.insert(identity) {
                diagnostics.push(LintDiagnostic {
                    rule_id: "groovy/duplicate-switch-case",
                    severity: LintSeverity::Warning,
                    message: "switch contains a duplicate constant case label".into(),
                    range: value.range.clone(),
                });
            }
        }
    }
    diagnostics
}

fn assignment_in_condition_diagnostics(document: &GroovyDocument) -> Vec<LintDiagnostic> {
    let nodes = document.nodes();
    let mut diagnostics = Vec::new();
    for index in 0..nodes.len() {
        if !matches!(
            nodes[index].kind.as_str(),
            "if_statement" | "while_statement" | "do_while_statement" | "for_statement"
        ) {
            continue;
        }
        let Some(condition_index) = field_child(&nodes[index], &nodes, "condition") else {
            continue;
        };
        let mut assignments = Vec::new();
        collect_condition_assignments(condition_index, &nodes, &mut assignments);
        for assignment_index in assignments {
            let assignment = &nodes[assignment_index];
            let Some(operator_index) = field_child(assignment, &nodes, "operator") else {
                continue;
            };
            diagnostics.push(LintDiagnostic {
                rule_id: "groovy/assignment-in-condition",
                severity: LintSeverity::Warning,
                message: "assignment expression used in a control-flow condition".into(),
                range: nodes[operator_index].range.clone(),
            });
        }
    }
    diagnostics
}

fn collect_condition_assignments(index: usize, nodes: &[SyntaxNode], output: &mut Vec<usize>) {
    let node = &nodes[index];
    if node.kind == "closure" {
        return;
    }
    if node.kind == "assignment_expression" {
        output.push(index);
    }
    for child in &node.children {
        collect_condition_assignments(*child, nodes, output);
    }
}

fn constant_condition_diagnostics(document: &GroovyDocument) -> Vec<LintDiagnostic> {
    let nodes = document.nodes();
    let mut diagnostics = Vec::new();
    for index in 0..nodes.len() {
        if !matches!(
            nodes[index].kind.as_str(),
            "if_statement" | "ternary_expression"
        ) {
            continue;
        }
        let Some(condition_index) = field_child(&nodes[index], &nodes, "condition") else {
            continue;
        };
        let condition = &nodes[condition_index];
        if condition.kind != "boolean_literal" {
            continue;
        }
        let value = document
            .source()
            .get(condition.range.bytes.clone())
            .unwrap_or("");
        diagnostics.push(LintDiagnostic {
            rule_id: "groovy/constant-condition",
            severity: LintSeverity::Warning,
            message: format!("condition is always {value}"),
            range: condition.range.clone(),
        });
    }
    diagnostics
}

fn unreachable_statement_diagnostics(document: &GroovyDocument) -> Vec<LintDiagnostic> {
    let nodes = document.nodes();
    let mut diagnostics = Vec::new();
    for block_index in 0..nodes.len() {
        if nodes[block_index].kind != "block" {
            continue;
        }
        let mut has_unconditional_exit = false;
        for child_index in &nodes[block_index].children {
            let child = &nodes[*child_index];
            if !child.named || is_comment_node(&child.kind) {
                continue;
            }
            if has_unconditional_exit {
                diagnostics.push(LintDiagnostic {
                    rule_id: "groovy/unreachable-statement",
                    severity: LintSeverity::Warning,
                    message: "statement is unreachable after an unconditional exit".into(),
                    range: child.range.clone(),
                });
            } else if is_unconditional_exit(&child.kind) {
                has_unconditional_exit = true;
            }
        }
    }
    diagnostics
}

fn is_unconditional_exit(kind: &str) -> bool {
    matches!(
        kind,
        "return_statement" | "throw_statement" | "break_statement" | "continue_statement"
    )
}

fn is_comment_node(kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment" | "groovydoc_comment")
}

fn empty_catch_diagnostics(document: &GroovyDocument) -> Vec<LintDiagnostic> {
    let nodes = document.nodes();
    let mut diagnostics = Vec::new();
    for index in 0..nodes.len() {
        if nodes[index].kind != "catch_clause" {
            continue;
        }
        let Some(body_index) = field_child(&nodes[index], &nodes, "body") else {
            continue;
        };
        let body = &nodes[body_index];
        if body.kind != "block" {
            continue;
        }
        let has_statement = body.children.iter().any(|child_index| {
            let child = &nodes[*child_index];
            child.named && !is_comment_node(&child.kind)
        });
        if !has_statement {
            diagnostics.push(LintDiagnostic {
                rule_id: "groovy/empty-catch",
                severity: LintSeverity::Warning,
                message: "catch block is empty".into(),
                range: body.range.clone(),
            });
        }
    }
    diagnostics
}

fn swallowed_thread_death_diagnostics(document: &GroovyDocument) -> Vec<LintDiagnostic> {
    let nodes = document.nodes();
    let mut diagnostics = Vec::new();
    for index in 0..nodes.len() {
        if nodes[index].kind != "catch_clause" {
            continue;
        }
        let Some(parameter_index) = field_child(&nodes[index], &nodes, "parameter") else {
            continue;
        };
        let parameter = &nodes[parameter_index];
        let Some(type_index) = field_child(parameter, &nodes, "type") else {
            continue;
        };
        let exception_type = document.source().get(nodes[type_index].range.bytes.clone());
        if !matches!(
            exception_type,
            Some("ThreadDeath" | "java.lang.ThreadDeath")
        ) {
            continue;
        }
        let Some(name_index) = field_child(parameter, &nodes, "name") else {
            continue;
        };
        let Some(name) = document.source().get(nodes[name_index].range.bytes.clone()) else {
            continue;
        };
        let Some(body_index) = field_child(&nodes[index], &nodes, "body") else {
            continue;
        };
        if contains_direct_rethrow(body_index, name, document.source(), &nodes) {
            continue;
        }
        diagnostics.push(LintDiagnostic {
            rule_id: "groovy/swallowed-thread-death",
            severity: LintSeverity::Warning,
            message: "ThreadDeath is caught without rethrowing the caught exception".into(),
            range: nodes[type_index].range.clone(),
        });
    }
    diagnostics
}

fn contains_direct_rethrow(index: usize, name: &str, source: &str, nodes: &[SyntaxNode]) -> bool {
    let node = &nodes[index];
    if node.kind == "closure" {
        return false;
    }
    if node.kind == "throw_statement" {
        return node.children.iter().any(|child_index| {
            let child = &nodes[*child_index];
            child.kind == "identifier" && source.get(child.range.bytes.clone()) == Some(name)
        });
    }
    node.children
        .iter()
        .any(|child_index| contains_direct_rethrow(*child_index, name, source, nodes))
}

fn field_child(parent: &SyntaxNode, nodes: &[SyntaxNode], field: &str) -> Option<usize> {
    parent
        .children
        .iter()
        .copied()
        .find(|index| nodes[*index].field_name.as_deref() == Some(field))
}

// Compare source spellings only; Groovy coercion and numeric suffix equivalence require evaluation.
fn literal_identity(source: &str, node: &SyntaxNode) -> Option<String> {
    let text = source.get(node.range.bytes.clone())?;
    match node.kind.as_str() {
        "number_literal" => Some(format!("number:{text}")),
        "boolean_literal" => Some(format!("boolean:{text}")),
        "null_literal" => Some("null".into()),
        "string_literal" if text.starts_with('\'') && text.ends_with('\'') => {
            Some(format!("string:{text}"))
        }
        _ => None,
    }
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
    #[test]
    fn reports_duplicate_literal_map_keys() {
        let diagnostics = lint_source("def values = ['name': 1, 'name': 2, 3: 'a', 3: 'b']\n");
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/duplicate-map-key")
                .count(),
            2
        );
    }

    #[test]
    fn ignores_dynamic_map_keys_and_distinct_literals() {
        let diagnostics = lint_source(
            "def key = 'name'\ndef values = [(key): 1, (key): 2, 'one': 1, 'two': 2]\n",
        );
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/duplicate-map-key"));
    }

    #[test]
    fn reports_duplicate_switch_case_literals_across_case_styles() {
        let diagnostics = lint_source("switch (value) { case 'a': break; case 'a' -> break; case 2: break; case 2 -> break }\n");
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/duplicate-switch-case")
                .count(),
            2
        );
    }

    #[test]
    fn does_not_compare_dynamic_switch_labels() {
        let diagnostics = lint_source("switch (value) { case first: break; case second: break }\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/duplicate-switch-case"));
    }

    #[test]
    fn duplicate_literal_ranges_are_utf16_correct() {
        let source = "def map = ['é': 1, 'é': 2]\n";
        let diagnostics = lint_source(source);
        let duplicate = diagnostics
            .iter()
            .find(|item| item.rule_id == "groovy/duplicate-map-key")
            .unwrap();
        assert_eq!(&source[duplicate.range.bytes.clone()], "'é'");
        assert_eq!(duplicate.range.start.character, 19);
    }

    #[test]
    fn suppresses_duplicate_rules_for_parser_recovery_trees() {
        let diagnostics = lint_source("def map = ['x': 1, 'x':\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/duplicate-map-key"
                || item.rule_id == "groovy/duplicate-switch-case"));
    }

    #[test]
    fn reports_duplicate_boolean_and_null_map_keys() {
        let diagnostics = lint_source("def values = [true: 1, true: 2, null: 3, null: 4]\n");
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/duplicate-map-key")
                .count(),
            2
        );
    }

    #[test]
    fn analyzes_nested_map_literals_independently() {
        let diagnostics =
            lint_source("def values = ['outer': ['inner': 1, 'inner': 2], 'outer': [:]]\n");
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/duplicate-map-key")
                .count(),
            2
        );
    }
    #[test]
    fn reports_plain_assignment_in_if_and_loop_conditions() {
        let diagnostics = lint_source(
            "if (ready = true) {}\nwhile (done = false) {}\ndo {} while (active = true)\nfor (; valid = true;) {}\n",
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/assignment-in-condition")
                .count(),
            4
        );
    }

    #[test]
    fn reports_compound_assignment_in_condition() {
        let diagnostics = lint_source("if (count += 1) {}\n");
        let diagnostic = diagnostics
            .iter()
            .find(|item| item.rule_id == "groovy/assignment-in-condition")
            .unwrap();
        assert_eq!(&"if (count += 1) {}"[diagnostic.range.bytes.clone()], "+=");
    }

    #[test]
    fn ignores_assignments_outside_condition_slots_and_inside_closures() {
        let diagnostics = lint_source(
            "for (index = 0; index < 3; index++) {}\ndef value = (ready = true)\nif ({ ready = true }) {}\n",
        );
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/assignment-in-condition"));
    }

    #[test]
    fn assignment_condition_operator_range_uses_utf16_positions() {
        let source = "// é\nif (ready = true) {}\n";
        let diagnostics = lint_source(source);
        let diagnostic = diagnostics
            .iter()
            .find(|item| item.rule_id == "groovy/assignment-in-condition")
            .unwrap();
        assert_eq!(&source[diagnostic.range.bytes.clone()], "=");
        assert_eq!(diagnostic.range.start.line, 1);
        assert_eq!(diagnostic.range.start.character, 10);
    }
    #[test]
    fn reports_boolean_literal_conditions_in_if_and_ternary_expressions() {
        let diagnostics = lint_source(
            "if (true) {}\nif (false) {}\ndef first = true ? 1 : 2\ndef second = false ? 3 : 4\n",
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/constant-condition")
                .count(),
            4
        );
        assert!(diagnostics
            .iter()
            .any(|item| item.message == "condition is always true"));
        assert!(diagnostics
            .iter()
            .any(|item| item.message == "condition is always false"));
    }

    #[test]
    fn ignores_computed_dynamic_and_loop_conditions() {
        let diagnostics = lint_source(
            "if (1 == 1) {}\nif (flag) {}\nwhile (true) {}\ndef value = (flag == true) ? 1 : 2\n",
        );
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/constant-condition"));
    }

    #[test]
    fn constant_condition_range_uses_utf16_positions() {
        let source = "// é\nif (false) {}\n";
        let diagnostics = lint_source(source);
        let diagnostic = diagnostics
            .iter()
            .find(|item| item.rule_id == "groovy/constant-condition")
            .unwrap();
        assert_eq!(&source[diagnostic.range.bytes.clone()], "false");
        assert_eq!(diagnostic.range.start.line, 1);
        assert_eq!(diagnostic.range.start.character, 4);
    }

    #[test]
    fn suppresses_constant_condition_findings_for_parser_recovery() {
        let diagnostics = lint_source("if (true) {\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/constant-condition"));
    }
    #[test]
    fn reports_statements_after_return_and_throw() {
        let diagnostics = lint_source(
            "def first() { return 1; println 'dead' }\ndef second() { throw error; println 'dead' }\n",
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/unreachable-statement")
                .count(),
            2
        );
    }

    #[test]
    fn reports_statements_after_break_and_continue() {
        let diagnostics = lint_source(
            "while (true) { break; println 'dead' }\nfor (item in items) { continue; println item }\n",
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/unreachable-statement")
                .count(),
            2
        );
    }

    #[test]
    fn ignores_comments_and_conditional_exits() {
        let diagnostics = lint_source(
            "def run() { if (flag) { return; println 'dead' } println 'reachable' }\ndef other() { return; // note\n println 'dead' }\n",
        );
        let findings = diagnostics
            .iter()
            .filter(|item| item.rule_id == "groovy/unreachable-statement")
            .collect::<Vec<_>>();
        assert_eq!(findings.len(), 2);
        assert!(findings.iter().all(|item| {
            item.message == "statement is unreachable after an unconditional exit"
        }));
    }

    #[test]
    fn analyzes_nested_blocks_without_leaking_exit_state() {
        let diagnostics = lint_source(
            "def run() { if (flag) { return; println 'nested dead' } println 'outer reachable' }\n",
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/unreachable-statement")
                .count(),
            1
        );
    }

    #[test]
    fn suppresses_unreachable_findings_for_parser_recovery() {
        let diagnostics = lint_source("def run() { return; println 'dead'\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/unreachable-statement"));
    }
    #[test]
    fn reports_empty_and_comment_only_catch_blocks() {
        let diagnostics = lint_source(
            "try { work() } catch (Exception error) {}\ntry { work() } catch (Exception error) { // ignored\n }\n",
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/empty-catch")
                .count(),
            2
        );
    }

    #[test]
    fn ignores_catch_blocks_with_statements() {
        let diagnostics = lint_source("try { work() } catch (Exception error) { log(error) }\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/empty-catch"));
    }

    #[test]
    fn analyzes_nested_catch_blocks_independently() {
        let diagnostics =
            lint_source("try {} catch (Exception outer) { try {} catch (Exception inner) {} }\n");
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/empty-catch")
                .count(),
            1
        );
    }

    #[test]
    fn suppresses_empty_catch_findings_for_parser_recovery() {
        let diagnostics = lint_source("try {} catch (Exception error) {\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/empty-catch"));
    }
    #[test]
    fn reports_thread_death_caught_without_rethrow() {
        let diagnostics = lint_source(
            "try { work() } catch (ThreadDeath death) { log(death) }\ntry { work() } catch (java.lang.ThreadDeath stop) { return }\n",
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/swallowed-thread-death")
                .count(),
            2
        );
    }

    #[test]
    fn accepts_direct_rethrow_of_caught_thread_death() {
        let diagnostics = lint_source("try { work() } catch (ThreadDeath death) { throw death }\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/swallowed-thread-death"));
    }

    #[test]
    fn ignores_other_catch_types_multicatch_and_different_throw_variables() {
        let diagnostics = lint_source(
            "try {} catch (Exception error) { log(error) }\ntry {} catch (ThreadDeath | Exception death) { log(death) }\ntry {} catch (ThreadDeath death) { throw other }\n",
        );
        assert_eq!(
            diagnostics
                .iter()
                .filter(|item| item.rule_id == "groovy/swallowed-thread-death")
                .count(),
            1
        );
    }

    #[test]
    fn suppresses_swallowed_thread_death_findings_for_parser_recovery() {
        let diagnostics = lint_source("try {} catch (ThreadDeath death) { log(death)\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/swallowed-thread-death"));
    }
    #[test]
    fn reports_unused_explicit_type_imports() {
        let diagnostics = lint_source("import java.util.Date\nclass Demo {}\n");
        let diagnostic = diagnostics
            .iter()
            .find(|item| item.rule_id == "groovy/unused-import")
            .unwrap();
        assert!(diagnostic.message.contains("java.util.Date"));
    }

    #[test]
    fn keeps_used_type_imports_and_aliases() {
        let diagnostics = lint_source(
            "import java.util.Date\nimport java.time.Instant as Moment\nclass Demo { Date date; Moment now }\n",
        );
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/unused-import"));
    }

    #[test]
    fn detects_unused_static_imports_and_keeps_referenced_aliases() {
        let unused = lint_source("import static demo.Util.answer\nclass Demo {}\n");
        assert!(unused
            .iter()
            .any(|item| item.rule_id == "groovy/unused-import"));
        let used = lint_source(
            "import static demo.Util.answer as response\nclass Demo { def run() { println response } }\n",
        );
        assert!(!used
            .iter()
            .any(|item| item.rule_id == "groovy/unused-import"));
    }

    #[test]
    fn skips_regular_and_static_wildcard_imports() {
        let diagnostics =
            lint_source("import java.util.*\nimport static demo.Util.*\nclass Demo {}\n");
        assert!(!diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/unused-import"));
    }

    #[test]
    fn local_shadowing_does_not_count_as_type_import_usage() {
        let diagnostics = lint_source(
            "import java.util.Date\nclass Demo { def run() { def Date = 1; println Date } }\n",
        );
        assert!(diagnostics
            .iter()
            .any(|item| item.rule_id == "groovy/unused-import"));
    }
}
