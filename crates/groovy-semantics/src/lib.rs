//! Conservative, parser-backed Groovy symbol and scope analysis.
//!
//! This crate intentionally models only facts supported by syntax and lexical
//! scope. Dynamic dispatch and unresolved imports remain explicitly unknown.

use std::collections::HashMap;
use groovy_syntax::{GroovyDocument, PositionEncoding, SyntaxNode, SyntaxRange};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScopeKind { CompilationUnit, Class, Method, Closure, Block }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SymbolKind { Package, Import, Class, Method, Field, Property, Parameter, LocalVariable }

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scope {
    pub id: usize,
    pub parent: Option<usize>,
    pub kind: ScopeKind,
    pub range: SyntaxRange,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Symbol {
    pub id: usize,
    pub name: String,
    pub qualified_name: Option<String>,
    pub kind: SymbolKind,
    pub scope_id: usize,
    pub declaration: SyntaxRange,
    pub type_name: Option<String>,
    pub signature: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub name: String,
    pub range: SyntaxRange,
    pub symbol_id: Option<usize>,
    pub ambiguous: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Resolution {
    Resolved(Symbol),
    Ambiguous(Vec<Symbol>),
    Unknown,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TypeInfo {
    pub name: Option<String>,
    pub ambiguous: bool,
}

#[derive(Clone, Debug)]
pub struct SemanticDocument {
    pub source: String,
    pub package: Option<String>,
    pub imports: HashMap<String, String>,
    pub scopes: Vec<Scope>,
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
    pub diagnostics: Vec<String>,
}

impl SemanticDocument {
    pub fn parse(source: impl Into<String>) -> Result<Self, String> {
        let source = source.into();
        let parsed = GroovyDocument::new(source.clone(), PositionEncoding::Utf16)?;
        let nodes = parsed.nodes();
        let mut scopes = vec![Scope {
            id: 0, parent: None, kind: ScopeKind::CompilationUnit,
            range: nodes.first().map(|n| n.range.clone()).ok_or("empty syntax tree")?,
        }];
        let mut node_scopes = vec![0usize; nodes.len()];
        let mut symbols = Vec::new();
        let mut imports = HashMap::new();
        let mut package = None;
        let mut declaration_nodes = HashMap::<usize, usize>::new();
        let mut diagnostics = Vec::new();

        for (index, node) in nodes.iter().enumerate() {
            let parent_scope = node.parent.map(|p| node_scopes[p]).unwrap_or(0);
            let scope_kind = match node.kind.as_str() {
                "class_declaration" | "interface_declaration" | "enum_declaration"
                | "trait_declaration" | "record_declaration" => Some(ScopeKind::Class),
                "method_declaration" | "constructor_declaration" => Some(ScopeKind::Method),
                "closure" | "lambda_expression" => Some(ScopeKind::Closure),
                "block" if node.parent.is_some() => Some(ScopeKind::Block),
                _ => None,
            };
            let scope_id = if let Some(kind) = scope_kind {
                let id = scopes.len();
                scopes.push(Scope { id, parent: Some(parent_scope), kind, range: node.range.clone() });
                id
            } else { parent_scope };
            node_scopes[index] = scope_id;

            if node.error || node.missing {
                diagnostics.push(format!("{} at {}:{}", if node.missing { "missing syntax" } else { "unexpected syntax" }, node.range.start.line, node.range.start.character));
            }

            let parent_kind = node.parent.map(|p| nodes[p].kind.as_str()).unwrap_or("");
            let kind = match (parent_kind, node.field.as_deref(), node.kind.as_str()) {
                ("package_declaration", Some("name"), "qualified_name") => Some(SymbolKind::Package),
                ("import_declaration", Some("name"), "qualified_name") => Some(SymbolKind::Import),
                ("class_declaration" | "interface_declaration" | "enum_declaration" | "trait_declaration" | "record_declaration", Some("name"), "identifier") => Some(SymbolKind::Class),
                ("method_declaration" | "constructor_declaration", Some("name"), "identifier" | "quoted_identifier") => Some(SymbolKind::Method),
                ("formal_parameter" | "closure_parameter", Some("name"), "identifier") => Some(SymbolKind::Parameter),
                ("variable_declarator", Some("name"), "identifier") => {
                    let owner = node.parent.map(|p| nodes[p].parent.map(|g| nodes[g].kind.as_str()).unwrap_or("")).unwrap_or("");
                    Some(if owner == "field_declaration" { SymbolKind::Property } else { SymbolKind::LocalVariable })
                }
                _ => None,
            };

            if let Some(kind) = kind {
                let raw_name = source.get(node.range.bytes.clone()).unwrap_or("").trim().to_owned();
                if raw_name.is_empty() { continue; }
                let alias = if kind == SymbolKind::Import {
                    node.parent.and_then(|p| child_by_field(&nodes, p, "alias"))
                        .map(|n| source.get(n.range.bytes.clone()).unwrap_or("").to_owned())
                        .filter(|s| !s.is_empty())
                } else { None };
                let name = if kind == SymbolKind::Import {
                    alias.clone().unwrap_or_else(|| raw_name.rsplit('.').next().unwrap_or(&raw_name).to_owned())
                } else { raw_name.clone() };
                let owner = node.parent;
                let declared_type = child_by_field(&nodes, index, "type")
                    .or_else(|| owner.and_then(|p| child_by_field(&nodes, p, "type")))
                    .or_else(|| owner.and_then(|p| nodes[p].parent).and_then(|g| child_by_field(&nodes, g, "type")))
                    .or_else(|| owner.and_then(|p| child_by_field(&nodes, p, "return_type")))
                    .or_else(|| owner.and_then(|p| child_by_field(&nodes, p, "return_type")))
                    .map(|n| source.get(n.range.bytes.clone()).unwrap_or("").to_owned());
                let type_name = declared_type.filter(|s| !s.is_empty()).or_else(|| infer_initializer_type(&nodes, &source, index));
                let qname = match kind {
                    SymbolKind::Package => { package = Some(raw_name.clone()); Some(raw_name.clone()) }
                    SymbolKind::Import => {
                        imports.insert(name.clone(), raw_name.clone());
                        Some(raw_name.clone())
                    }
                    SymbolKind::Class => Some(package.as_ref().map(|p| format!("{p}.{name}")).unwrap_or_else(|| name.clone())),
                    _ => None,
                };
                let signature = if kind == SymbolKind::Method {
                    node.parent.map(|p| method_signature(&nodes, &source, p))
                } else { None };
                let id = symbols.len();
                symbols.push(Symbol { id, name, qualified_name: qname, kind, scope_id: if matches!(kind, SymbolKind::Class | SymbolKind::Method | SymbolKind::Import | SymbolKind::Package) { parent_scope } else { scope_id }, declaration: node.range.clone(), type_name, signature });
                declaration_nodes.insert(index, id);
            }
        }

        let mut references = Vec::new();
        for (index, node) in nodes.iter().enumerate() {
            if node.kind != "identifier" || declaration_nodes.contains_key(&index) { continue; }
            let name = source.get(node.range.bytes.clone()).unwrap_or("").to_owned();
            if name.is_empty() { continue; }
            let scope_id = node_scopes[index];
            let candidates = resolve_candidates(&symbols, &scopes, scope_id, &name, node.range.start.line);
            let (symbol_id, ambiguous) = match candidates.as_slice() {
                [symbol] => (Some(symbol.id), false),
                [] => (None, false),
                _ => (None, true),
            };
            references.push(Reference { name, range: node.range.clone(), symbol_id, ambiguous });
        }

        Ok(Self { source, package, imports, scopes, symbols, references, diagnostics })
    }

    pub fn resolve(&self, name: &str, at: &SyntaxRange) -> Resolution {
        let scope_id = self.scopes.iter().filter(|s| s.range.bytes.start <= at.bytes.start && at.bytes.end <= s.range.bytes.end)
            .min_by_key(|s| s.range.bytes.end - s.range.bytes.start).map(|s| s.id).unwrap_or(0);
        let candidates = resolve_candidates(&self.symbols, &self.scopes, scope_id, name, at.start.line);
        match candidates.as_slice() {
            [symbol] => Resolution::Resolved(symbol.clone()),
            [] => self.imports.get(name).map(|qualified| Resolution::Resolved(Symbol {
                id: usize::MAX, name: name.to_owned(), qualified_name: Some(qualified.clone()),
                kind: SymbolKind::Import, scope_id: 0, declaration: at.clone(),
                type_name: Some(qualified.clone()), signature: None,
            })).unwrap_or(Resolution::Unknown),
            _ => Resolution::Ambiguous(candidates),
        }
    }

    pub fn visible_symbols(&self, at: &SyntaxRange) -> Vec<Symbol> {
        let scope_id = self.scopes.iter().filter(|s| s.range.bytes.start <= at.bytes.start && at.bytes.end <= s.range.bytes.end)
            .min_by_key(|s| s.range.bytes.end - s.range.bytes.start).map(|s| s.id).unwrap_or(0);
        let mut visible = HashMap::<String, Symbol>::new();
        let mut current = Some(scope_id);
        while let Some(id) = current {
            for symbol in self.symbols.iter().filter(|s| s.scope_id == id && (!matches!(s.kind, SymbolKind::Parameter | SymbolKind::LocalVariable) || s.declaration.start.line <= at.start.line)) {
                visible.entry(symbol.name.clone()).or_insert_with(|| symbol.clone());
            }
            current = self.scopes.get(id).and_then(|s| s.parent);
        }
        let mut values = visible.into_values().collect::<Vec<_>>();
        values.sort_by(|a,b| a.name.cmp(&b.name));
        values
    }

    pub fn definition_at(&self, byte: usize) -> Option<&Symbol> {
        self.references.iter().filter(|r| r.range.bytes.start <= byte && byte <= r.range.bytes.end)
            .find_map(|r| r.symbol_id.and_then(|id| self.symbols.get(id)))
    }

    pub fn inferred_type(&self, name: &str, at: &SyntaxRange) -> TypeInfo {
        match self.resolve(name, at) {
            Resolution::Resolved(symbol) => TypeInfo { name: symbol.type_name, ambiguous: false },
            Resolution::Ambiguous(_) => TypeInfo { name: None, ambiguous: true },
            Resolution::Unknown => TypeInfo::default(),
        }
    }

    /// Return possible overloads by arity. Dynamic dispatch is never claimed as resolved.
    pub fn overload_candidates(&self, name: &str, argument_count: usize) -> Vec<Symbol> {
        self.symbols.iter().filter(|s| s.kind == SymbolKind::Method && s.name == name)
            .filter(|s| s.signature.as_deref().map_or(true, |sig| {
                let count = sig.split(',').filter(|part| !part.trim().is_empty()).count();
                count == argument_count
            })).cloned().collect()
    }
}

fn child_by_field<'a>(nodes: &'a [SyntaxNode], parent: usize, field: &str) -> Option<&'a SyntaxNode> {
    nodes.iter().find(|node| node.parent == Some(parent) && node.field.as_deref() == Some(field))
}

fn infer_initializer_type(nodes: &[SyntaxNode], source: &str, declaration_node: usize) -> Option<String> {
    let parent = nodes[declaration_node].parent?;
    let value = child_by_field(nodes, parent, "value")
        .or_else(|| nodes[parent].parent.and_then(|owner| child_by_field(nodes, owner, "value")))?;
    let text = source.get(value.range.bytes.clone())?.trim();
    if text.starts_with("new ") {
        return text[4..].split(|c: char| !c.is_alphanumeric() && c != '.' && c != '_').next().map(str::to_owned);
    }
    match value.kind.as_str() {
        "string_literal" => Some("String".into()),
        "number_literal" => Some(if text.contains('.') { "BigDecimal" } else { "Integer" }.into()),
        "boolean_literal" => Some("Boolean".into()),
        "list_literal" => Some("List".into()),
        "map_literal" => Some("Map".into()),
        _ => None,
    }
}

fn method_signature(nodes: &[SyntaxNode], source: &str, method_node: usize) -> String {
    let Some(params) = child_by_field(nodes, method_node, "parameters") else { return "()".into(); };
    let params = nodes.iter().filter(|n| n.parent == Some(nodes.iter().position(|x| std::ptr::eq(x, params)).unwrap_or(usize::MAX)) && n.kind == "formal_parameter")
        .map(|p| {
            let name = child_by_field(nodes, nodes.iter().position(|n| std::ptr::eq(n,p)).unwrap_or(usize::MAX), "name")
                .and_then(|n| source.get(n.range.bytes.clone())).unwrap_or("?");
            let ty = child_by_field(nodes, nodes.iter().position(|n| std::ptr::eq(n,p)).unwrap_or(usize::MAX), "type")
                .and_then(|n| source.get(n.range.bytes.clone())).unwrap_or("?");
            format!("{ty} {name}")
        }).collect::<Vec<_>>();
    format!("({})", params.join(", "))
}

fn resolve_candidates(symbols: &[Symbol], scopes: &[Scope], mut scope_id: usize, name: &str, line: u32) -> Vec<Symbol> {
    loop {
        let candidates = symbols.iter().filter(|s| s.scope_id == scope_id && s.name == name && (!matches!(s.kind, SymbolKind::Parameter | SymbolKind::LocalVariable) || s.declaration.start.line <= line))
            .cloned().collect::<Vec<_>>();
        if !candidates.is_empty() { return candidates; }
        let Some(parent) = scopes.get(scope_id).and_then(|s| s.parent) else { break; };
        scope_id = parent;
    }
    symbols.iter().filter(|s| matches!(s.kind, SymbolKind::Class | SymbolKind::Import) && s.name == name)
        .cloned().collect()
}

/// In-memory index of open Groovy documents. Updating a URI replaces its prior
/// semantic snapshot; removing it invalidates all symbols from that document.
#[derive(Default)]
pub struct WorkspaceIndex {
    documents: HashMap<String, SemanticDocument>,
}

impl WorkspaceIndex {
    pub fn update(&mut self, uri: impl Into<String>, source: impl Into<String>) -> Result<(), String> {
        let uri = uri.into();
        let document = SemanticDocument::parse(source)?;
        self.documents.insert(uri, document);
        Ok(())
    }

    pub fn remove(&mut self, uri: &str) -> Option<SemanticDocument> {
        self.documents.remove(uri)
    }

    pub fn document(&self, uri: &str) -> Option<&SemanticDocument> {
        self.documents.get(uri)
    }

    pub fn find_symbols(&self, name: &str) -> Vec<(&str, &Symbol)> {
        self.documents.iter().flat_map(|(uri, document)| {
            document.symbols.iter().filter(move |symbol| symbol.name == name).map(move |symbol| (uri.as_str(), symbol))
        }).collect()
    }

    pub fn document_count(&self) -> usize { self.documents.len() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_method_parameters_and_local_variables() {
        let doc = SemanticDocument::parse("class Example { String greet(String who) { def suffix = '!'\n return who + suffix\n } }").unwrap();
        assert!(doc.symbols.iter().any(|s| s.name == "who" && s.kind == SymbolKind::Parameter));
        assert!(doc.symbols.iter().any(|s| s.name == "suffix" && s.kind == SymbolKind::LocalVariable));
        assert!(doc.references.iter().any(|r| r.name == "who" && r.symbol_id.is_some()));
    }

    #[test]
    fn tracks_classes_imports_and_fields() {
        let doc = SemanticDocument::parse("package demo\nimport java.util.List\nclass Example { List names; class Inner {} }").unwrap();
        assert_eq!(doc.package.as_deref(), Some("demo"));
        assert_eq!(doc.imports.get("List").map(String::as_str), Some("java.util.List"));
        assert!(doc.symbols.iter().any(|s| s.name == "Example" && s.kind == SymbolKind::Class));
        assert!(doc.symbols.iter().any(|s| s.name == "names" && s.kind == SymbolKind::Property));
        assert!(doc.symbols.iter().any(|s| s.name == "Inner" && s.kind == SymbolKind::Class));
    }

    #[test]
    fn closure_scope_and_shadowing_are_separate() {
        let doc = SemanticDocument::parse("def value = 'outer'\n[1].each { value -> println value }").unwrap();
        let values = doc.symbols.iter().filter(|s| s.name == "value").collect::<Vec<_>>();
        assert_eq!(values.len(), 2);
        assert_ne!(values[0].scope_id, values[1].scope_id);
    }

    #[test]
    fn method_return_types_and_overload_candidates_are_preserved() {
        let doc = SemanticDocument::parse("class Example { String load(String name) { name } String load(Integer id) { id.toString() } }").unwrap();
        let methods = doc.symbols.iter().filter(|s| s.name == "load").collect::<Vec<_>>();
        assert_eq!(methods.len(), 2);
        assert!(methods.iter().all(|s| s.type_name.as_deref() == Some("String")));
        assert_eq!(doc.overload_candidates("load", 1).len(), 2);
        assert!(doc.overload_candidates("load", 2).is_empty());
    }

    #[test]
    fn workspace_index_replaces_and_invalidates_documents() {
        let mut index = WorkspaceIndex::default();
        index.update("file:///a.groovy", "class Alpha {}").unwrap();
        index.update("file:///b.groovy", "class Beta {}").unwrap();
        assert_eq!(index.document_count(), 2);
        assert_eq!(index.find_symbols("Alpha").len(), 1);
        index.update("file:///a.groovy", "class Gamma {}").unwrap();
        assert!(index.find_symbols("Alpha").is_empty());
        assert_eq!(index.find_symbols("Gamma").len(), 1);
        index.remove("file:///b.groovy");
        assert_eq!(index.document_count(), 1);
    }

    #[test]
    fn unresolved_dynamic_names_stay_unknown() {
        let doc = SemanticDocument::parse("def result = dynamicCall(unknown)").unwrap();
        let unknown = doc.references.iter().find(|r| r.name == "unknown").unwrap();
        assert_eq!(unknown.symbol_id, None);
        assert!(!unknown.ambiguous);
    }
}
