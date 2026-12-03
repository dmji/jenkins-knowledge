//! Static Groovy symbol and lexical-scope analysis.
//!
//! The model is intentionally conservative: it resolves declarations only when
//! lexical scope and available signatures provide a unique answer. Dynamic
//! dispatch and incomplete syntax remain explicitly unresolved.

use std::collections::{HashMap, HashSet};

use groovy_syntax::{GroovyDocument, PositionEncoding, SyntaxNode, SyntaxRange};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SymbolKind {
    Package,
    Import,
    Class,
    Method,
    Constructor,
    Field,
    Property,
    Parameter,
    Local,
}

impl SymbolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::Import => "import",
            Self::Class => "class",
            Self::Method => "method",
            Self::Constructor => "constructor",
            Self::Field => "field",
            Self::Property => "property",
            Self::Parameter => "parameter",
            Self::Local => "local",
        }
    }

    pub fn is_callable(self) -> bool {
        matches!(self, Self::Method | Self::Constructor)
    }

    pub fn is_document_symbol(self) -> bool {
        matches!(
            self,
            Self::Package
                | Self::Class
                | Self::Method
                | Self::Constructor
                | Self::Field
                | Self::Property
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScopeKind {
    CompilationUnit,
    Class,
    Method,
    Closure,
    Block,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReferenceKind {
    Type,
    Variable,
    MethodCall,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub type_name: Option<String>,
    pub required: bool,
    pub varargs: bool,
}

/// Visibility exposed by a source, Java classpath, or Jenkins catalog type provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemberVisibility {
    Public,
    Protected,
    Package,
    Private,
}

/// A member supplied by an external type provider.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalMember {
    pub name: String,
    pub kind: SymbolKind,
    pub declaring_type: String,
    pub type_name: Option<String>,
    pub signature: Option<String>,
    pub parameters: Vec<Parameter>,
    pub visibility: MemberVisibility,
    pub is_static: bool,
}

/// Kind of type supplied by an external provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalTypeKind {
    Class,
    Interface,
    Trait,
    Enum,
    Record,
    Annotation,
}

/// A type supplied by an external provider, independent of the parser backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalType {
    pub qualified_name: String,
    pub kind: ExternalTypeKind,
    pub super_class: Option<String>,
    pub interfaces: Vec<String>,
    pub type_parameters: Vec<String>,
    pub members: Vec<ExternalMember>,
}

/// Supplies type declarations to the Groovy semantic engine.
///
/// Implementations can adapt workspace sources, Java class files, or Jenkins
/// Knowledge records without exposing parser or runtime-specific data structures.
/// Return every matching declaration so callers can preserve ambiguity.
pub trait TypeProvider {
    fn find_type(&self, name: &str) -> Vec<ExternalType>;
}

/// Result of looking up a member on a statically known receiver type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MemberResolution {
    Resolved(Vec<ExternalMember>),
    Unknown,
    Ambiguous(Vec<ExternalMember>),
}

/// Resolve a member through the receiver's superclass and interface graph.
///
/// The nearest declaration wins. Distinct overloads declared at the same
/// inheritance level are retained; duplicate or conflicting declarations
/// remain ambiguous. Cycles and excessively deep graphs are bounded.
pub fn resolve_members(
    provider: &impl TypeProvider,
    receiver_type: &str,
    member_name: &str,
    static_access: Option<bool>,
) -> MemberResolution {
    use std::collections::VecDeque;

    let (root_name, root_arguments) = parse_type_reference(receiver_type);
    if root_name.is_empty() || member_name.is_empty() {
        return MemberResolution::Unknown;
    }

    let roots = provider.find_type(&root_name);
    if roots.is_empty() {
        return MemberResolution::Unknown;
    }
    if roots.len() != 1 {
        return MemberResolution::Ambiguous(Vec::new());
    }

    let root = roots.into_iter().next().unwrap();
    let root_substitutions = type_substitutions(&root, &root_arguments);
    let mut queue = VecDeque::from([(root, root_substitutions, 0usize)]);
    let mut visited = HashSet::new();
    while !queue.is_empty() {
        let level = queue.front().map(|(_, _, depth)| *depth).unwrap_or(0);
        if level > 64 {
            break;
        }
        let level_count = queue.len();
        let mut matches = Vec::new();
        let mut ambiguous_parent = false;

        for _ in 0..level_count {
            let Some((ty, substitutions, _)) = queue.pop_front() else {
                continue;
            };
            let visit_key = format!("{}<{:?}>", ty.qualified_name, substitutions);
            if !visited.insert(visit_key) {
                continue;
            }

            let mut members = ty
                .members
                .iter()
                .filter(|member| {
                    member.name == member_name
                        && static_access.map_or(true, |expected| member.is_static == expected)
                        && member.visibility != MemberVisibility::Private
                })
                .cloned()
                .collect::<Vec<_>>();
            for member in &mut members {
                if member.declaring_type.is_empty() {
                    member.declaring_type = ty.qualified_name.clone();
                }
                member.type_name = member.type_name.as_deref().map(|name| substitute_type(name, &substitutions));
                for parameter in &mut member.parameters {
                    parameter.type_name = parameter.type_name.as_deref().map(|name| substitute_type(name, &substitutions));
                }
            }
            matches.extend(members);

            let parents = ty
                .super_class
                .into_iter()
                .chain(ty.interfaces.into_iter())
                .map(|parent| substitute_type(&parent, &substitutions))
                .collect::<Vec<_>>();
            for parent_reference in parents {
                let (parent_name, parent_arguments) = parse_type_reference(&parent_reference);
                if parent_name.is_empty() {
                    continue;
                }
                let candidates = provider.find_type(&parent_name);
                if candidates.len() > 1 {
                    ambiguous_parent = true;
                } else if let Some(parent) = candidates.into_iter().next() {
                    let parent_substitutions = type_substitutions(&parent, &parent_arguments);
                    queue.push_back((parent, parent_substitutions, level + 1));
                }
            }
        }

        if !matches.is_empty() {
            matches.sort_by(|left, right| {
                left.signature
                    .cmp(&right.signature)
                    .then_with(|| left.declaring_type.cmp(&right.declaring_type))
            });
            let callable_signatures = matches
                .iter()
                .filter(|member| member.kind.is_callable())
                .map(|member| &member.signature)
                .collect::<HashSet<_>>();
            let callable_count = matches.iter().filter(|member| member.kind.is_callable()).count();
            let conflicting_non_callables = matches.iter().filter(|member| !member.kind.is_callable()).count() > 1;
            return if callable_signatures.len() < callable_count || conflicting_non_callables {
                MemberResolution::Ambiguous(matches)
            } else {
                MemberResolution::Resolved(matches)
            };
        }
        if ambiguous_parent {
            return MemberResolution::Ambiguous(Vec::new());
        }
    }
    MemberResolution::Unknown
}

fn parse_type_reference(type_name: &str) -> (String, Vec<String>) {
    let Some(open) = type_name.find('<') else {
        return (type_name.trim().to_owned(), Vec::new());
    };
    let name = type_name[..open].trim().to_owned();
    let mut arguments = Vec::new();
    let mut depth = 0usize;
    let mut start = open + 1;
    let chars = type_name.char_indices().skip_while(|(index, _)| *index <= open);
    for (index, character) in chars {
        match character {
            '<' => depth += 1,
            '>' if depth == 0 => {
                let argument = type_name[start..index].trim();
                if !argument.is_empty() {
                    arguments.push(argument.to_owned());
                }
                break;
            }
            '>' => depth -= 1,
            ',' if depth == 0 => {
                arguments.push(type_name[start..index].trim().to_owned());
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    (name, arguments)
}

fn type_substitutions(ty: &ExternalType, arguments: &[String]) -> HashMap<String, String> {
    ty.type_parameters
        .iter()
        .cloned()
        .zip(arguments.iter().cloned())
        .collect()
}

fn substitute_type(type_name: &str, substitutions: &HashMap<String, String>) -> String {
    let mut result = String::new();
    let mut token = String::new();
    let flush = |result: &mut String, token: &mut String| {
        if token.is_empty() {
            return;
        }
        result.push_str(substitutions.get(token).map(String::as_str).unwrap_or(token));
        token.clear();
    };
    for character in type_name.chars() {
        if character.is_ascii_alphanumeric() || character == '_' || character == '
    let mut depth = 0usize;
    let mut result = String::new();
    for character in type_name.trim().chars() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => result.push(character),
            _ => {}
        }
    }
    result.trim().to_owned()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Symbol {
    pub id: usize,
    pub name: String,
    pub kind: SymbolKind,
    pub type_name: Option<String>,
    pub signature: Option<String>,
    pub qualified_name: Option<String>,
    pub range: SyntaxRange,
    pub full_range: SyntaxRange,
    pub scope_id: usize,
    pub container: Option<String>,
    pub parameters: Vec<Parameter>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scope {
    pub id: usize,
    pub kind: ScopeKind,
    pub range: SyntaxRange,
    pub parent: Option<usize>,
    pub owner_symbol: Option<usize>,
    pub symbols: Vec<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub name: String,
    pub kind: ReferenceKind,
    pub range: SyntaxRange,
    pub scope_id: usize,
    pub resolved_symbol: Option<usize>,
    pub candidates: Vec<usize>,
    pub argument_count: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportBinding {
    pub name: String,
    pub qualified_name: String,
    pub range: SyntaxRange,
}

#[derive(Clone, Debug)]
pub struct SemanticModel {
    pub package_name: Option<String>,
    pub scopes: Vec<Scope>,
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
    pub imports: Vec<ImportBinding>,
    node_scopes: Vec<usize>,
}

impl SemanticModel {
    pub fn analyze(document: &GroovyDocument) -> Self {
        let nodes = document.nodes();
        let root_range = nodes
            .first()
            .map(|node| node.range.clone())
            .unwrap_or(SyntaxRange {
                bytes: 0..0,
                start: groovy_syntax::TextPosition {
                    line: 0,
                    character: 0,
                },
                end: groovy_syntax::TextPosition {
                    line: 0,
                    character: 0,
                },
            });
        let root = Scope {
            id: 0,
            kind: ScopeKind::CompilationUnit,
            range: root_range,
            parent: None,
            owner_symbol: None,
            symbols: Vec::new(),
        };
        let mut builder = Builder {
            source: document.source(),
            nodes: &nodes,
            model: Self {
                package_name: None,
                scopes: vec![root],
                symbols: Vec::new(),
                references: Vec::new(),
                imports: Vec::new(),
                node_scopes: vec![0; nodes.len()],
            },
        };
        if !nodes.is_empty() {
            builder.visit(0, 0, None);
            builder.resolve_assignments();
            builder.collect_references();
            builder.propagate_initializer_types();
            builder.resolve_assignments();
        }
        builder.model
    }

    pub fn visible_symbols_at(&self, byte_offset: usize) -> Vec<&Symbol> {
        let Some(mut scope_id) = self.scope_at(byte_offset) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut visible = Vec::new();
        loop {
            let scope = &self.scopes[scope_id];
            for symbol_id in scope.symbols.iter().rev() {
                let symbol = &self.symbols[*symbol_id];
                if symbol.kind == SymbolKind::Package {
                    continue;
                }
                if matches!(symbol.kind, SymbolKind::Local | SymbolKind::Parameter)
                    && symbol.range.bytes.start > byte_offset
                {
                    continue;
                }
                let key = (symbol.name.clone(), symbol.kind, symbol.signature.clone());
                if seen.insert(key) {
                    visible.push(symbol);
                }
            }
            let Some(parent) = scope.parent else {
                break;
            };
            scope_id = parent;
        }
        visible.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.kind.as_str().cmp(right.kind.as_str()))
                .then_with(|| left.signature.cmp(&right.signature))
        });
        visible
    }

    pub fn reference_at(&self, byte_offset: usize) -> Option<&Reference> {
        self.references.iter().find(|reference| {
            reference.range.bytes.start <= byte_offset && byte_offset <= reference.range.bytes.end
        })
    }

    pub fn declaration_at(&self, byte_offset: usize) -> Option<&Symbol> {
        self.symbols.iter().find(|symbol| {
            symbol.range.bytes.start <= byte_offset && byte_offset <= symbol.range.bytes.end
        })
    }

    pub fn definition_at(&self, byte_offset: usize) -> Option<&Symbol> {
        if let Some(symbol) = self.declaration_at(byte_offset) {
            return Some(symbol);
        }
        let reference = self.reference_at(byte_offset)?;
        reference
            .resolved_symbol
            .and_then(|id| self.symbols.get(id))
    }

    pub fn document_symbols(&self) -> Vec<&Symbol> {
        let mut symbols = self
            .symbols
            .iter()
            .filter(|symbol| symbol.kind.is_document_symbol())
            .collect::<Vec<_>>();
        symbols.sort_by_key(|symbol| symbol.range.bytes.start);
        symbols
    }

    pub fn symbol(&self, id: usize) -> Option<&Symbol> {
        self.symbols.get(id)
    }

    fn scope_at(&self, byte_offset: usize) -> Option<usize> {
        self.scopes
            .iter()
            .filter(|scope| {
                scope.range.bytes.start <= byte_offset && byte_offset <= scope.range.bytes.end
            })
            .min_by_key(|scope| {
                scope
                    .range
                    .bytes
                    .end
                    .saturating_sub(scope.range.bytes.start)
            })
            .map(|scope| scope.id)
    }
}

struct Builder<'a> {
    source: &'a str,
    nodes: &'a [SyntaxNode],
    model: SemanticModel,
}

impl Builder<'_> {
    fn visit(&mut self, node_id: usize, mut scope_id: usize, class_name: Option<String>) {
        self.model.node_scopes[node_id] = scope_id;
        let kind = self.nodes[node_id].kind.clone();

        if kind == "package_declaration" {
            if let Some(name_node) = self.field_child(node_id, "name") {
                let name = self.node_text(name_node);
                self.model.package_name = Some(name.clone());
                self.add_symbol(
                    node_id,
                    name_node,
                    SymbolKind::Package,
                    scope_id,
                    None,
                    None,
                    Some(name),
                    None,
                    Vec::new(),
                );
            }
        }

        if kind == "import_declaration" {
            self.add_import(node_id, scope_id);
        }

        if is_class_declaration(&kind) {
            let name_node = self.field_child(node_id, "name");
            let name = name_node.map(|id| self.node_text(id)).unwrap_or_default();
            if !name.is_empty() {
                let qualified_name = match (&self.model.package_name, &class_name) {
                    (Some(_package), Some(parent)) => Some(format!("{parent}.{name}")),
                    (Some(package), None) => Some(format!("{package}.{name}")),
                    (None, Some(parent)) => Some(format!("{parent}.{name}")),
                    (None, None) => Some(name.clone()),
                };
                let symbol_id = self.add_symbol(
                    node_id,
                    name_node.unwrap(),
                    SymbolKind::Class,
                    scope_id,
                    Some(qualified_name.clone().unwrap_or(name.clone())),
                    None,
                    qualified_name.clone(),
                    class_name.clone(),
                    Vec::new(),
                );
                scope_id = self.add_scope(node_id, ScopeKind::Class, scope_id, Some(symbol_id));
                for child in self.nodes[node_id].children.clone() {
                    self.visit(child, scope_id, qualified_name.clone());
                }
                return;
            }
        }

        if matches!(
            kind.as_str(),
            "method_declaration" | "constructor_declaration"
        ) {
            if let Some(name_node) = self.field_child(node_id, "name") {
                let name = self.node_text(name_node);
                let parameters = self.method_parameters(node_id);
                let return_type = if kind == "constructor_declaration" {
                    class_name.clone()
                } else {
                    self.field_text(node_id, "return_type")
                        .filter(|name| !is_dynamic_type(name))
                };
                let signature = Some(format_signature(
                    &name,
                    return_type.as_deref(),
                    &parameters,
                    kind == "constructor_declaration",
                ));
                let symbol_kind = if kind == "constructor_declaration" {
                    SymbolKind::Constructor
                } else {
                    SymbolKind::Method
                };
                let symbol_id = self.add_symbol(
                    node_id,
                    name_node,
                    symbol_kind,
                    scope_id,
                    return_type,
                    signature,
                    None,
                    class_name.clone(),
                    parameters,
                );
                let method_scope =
                    self.add_scope(node_id, ScopeKind::Method, scope_id, Some(symbol_id));
                for child in self.nodes[node_id].children.clone() {
                    self.visit(child, method_scope, class_name.clone());
                }
                return;
            }
        }

        if kind == "closure" {
            scope_id = self.add_scope(node_id, ScopeKind::Closure, scope_id, None);
        } else if kind == "block" {
            scope_id = self.add_scope(node_id, ScopeKind::Block, scope_id, None);
        }

        if kind == "formal_parameter" || kind == "closure_parameter" {
            self.add_parameter(node_id, scope_id);
        }

        if kind == "local_variable_declaration" {
            let names = self.field_children(node_id, "name");
            let values = self.field_children(node_id, "value");
            for (index, name_node) in names.iter().enumerate() {
                let explicit_type = self
                    .field_text(node_id, "type")
                    .filter(|name| !is_dynamic_type(name));
                let inferred_type = values.get(index).and_then(|value| self.infer_type(*value));
                self.add_symbol(
                    node_id,
                    *name_node,
                    SymbolKind::Local,
                    scope_id,
                    explicit_type.or(inferred_type),
                    None,
                    None,
                    class_name.clone(),
                    Vec::new(),
                );
            }
        }

        if kind == "for_in_statement" {
            scope_id = self.add_scope(node_id, ScopeKind::Block, scope_id, None);
            if let Some(name_node) = self.field_child(node_id, "variable") {
                let type_name = self
                    .field_text(node_id, "type")
                    .filter(|name| !is_dynamic_type(name));
                self.add_symbol(
                    node_id,
                    name_node,
                    SymbolKind::Local,
                    scope_id,
                    type_name,
                    None,
                    None,
                    class_name.clone(),
                    Vec::new(),
                );
            }
        }

        if kind == "variable_declarator" {
            self.add_variable(node_id, scope_id, class_name.as_deref());
        }

        for child in self.nodes[node_id].children.clone() {
            self.visit(child, scope_id, class_name.clone());
        }
    }

    fn add_scope(
        &mut self,
        node_id: usize,
        kind: ScopeKind,
        parent: usize,
        owner_symbol: Option<usize>,
    ) -> usize {
        let id = self.model.scopes.len();
        self.model.scopes.push(Scope {
            id,
            kind,
            range: self.nodes[node_id].range.clone(),
            parent: Some(parent),
            owner_symbol,
            symbols: Vec::new(),
        });
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn add_symbol(
        &mut self,
        declaration_node: usize,
        name_node: usize,
        kind: SymbolKind,
        scope_id: usize,
        type_name: Option<String>,
        signature: Option<String>,
        qualified_name: Option<String>,
        container: Option<String>,
        parameters: Vec<Parameter>,
    ) -> usize {
        let id = self.model.symbols.len();
        self.model.symbols.push(Symbol {
            id,
            name: self.node_text(name_node),
            kind,
            type_name,
            signature,
            qualified_name,
            range: self.nodes[name_node].range.clone(),
            full_range: self.nodes[declaration_node].range.clone(),
            scope_id,
            container,
            parameters,
        });
        self.model.scopes[scope_id].symbols.push(id);
        id
    }

    fn add_parameter(&mut self, node_id: usize, scope_id: usize) {
        let Some(name_node) = self.field_child(node_id, "name") else {
            return;
        };
        let type_name = self
            .field_text(node_id, "type")
            .filter(|name| !is_dynamic_type(name));
        let default = self.field_child(node_id, "default").is_some();
        let varargs = type_name
            .as_deref()
            .is_some_and(|name| name.ends_with("..."));
        self.add_symbol(
            node_id,
            name_node,
            SymbolKind::Parameter,
            scope_id,
            type_name,
            None,
            None,
            None,
            Vec::new(),
        );
        if let Some(parameter) = self.model.symbols.last_mut() {
            if default {
                parameter.signature = Some("optional".into());
            }
            if varargs {
                parameter.signature = Some("varargs".into());
            }
        }
    }

    fn add_variable(&mut self, node_id: usize, scope_id: usize, class_name: Option<&str>) {
        let Some(name_node) = self.field_child(node_id, "name") else {
            return;
        };
        let parent = self.nodes[node_id].parent;
        let parent_kind = parent
            .map(|id| self.nodes[id].kind.clone())
            .unwrap_or_default();
        let kind = match parent_kind.as_str() {
            "field_declaration" => {
                let declaration_id = parent.unwrap_or(node_id);
                let declaration = self
                    .source
                    .get(self.nodes[declaration_id].range.bytes.clone())
                    .unwrap_or_default();
                let name_offset = self.nodes[name_node]
                    .range
                    .bytes
                    .start
                    .saturating_sub(self.nodes[declaration_id].range.bytes.start);
                let prefix = declaration.get(..name_offset).unwrap_or_default();
                if prefix
                    .split_whitespace()
                    .any(|token| matches!(token, "public" | "protected" | "private"))
                {
                    SymbolKind::Field
                } else {
                    SymbolKind::Property
                }
            }
            "local_variable_declaration" | "multi_assignment_declaration" => {
                if parent.is_some_and(|id| self.field_child(id, "name").is_some()) {
                    return;
                }
                SymbolKind::Local
            }
            _ => return,
        };
        let explicit_type = self
            .field_text(node_id, "type")
            .or_else(|| parent.and_then(|id| self.field_text(id, "type")))
            .filter(|name| !is_dynamic_type(name));
        let initializer = self.field_child(node_id, "value");
        let inferred_type = initializer.and_then(|id| self.infer_type(id));
        let type_name = explicit_type.or(inferred_type);
        self.add_symbol(
            node_id,
            name_node,
            kind,
            scope_id,
            type_name,
            None,
            None,
            class_name.map(str::to_owned),
            Vec::new(),
        );
    }

    fn add_import(&mut self, node_id: usize, scope_id: usize) {
        let Some(qualified_name) = self.field_text(node_id, "name") else {
            return;
        };
        let alias = self
            .field_text(node_id, "alias")
            .or_else(|| qualified_name.rsplit('.').next().map(str::to_owned))
            .unwrap_or_default();
        let name_node = self.field_child(node_id, "alias").or_else(|| {
            let qualified_name_node = self.field_child(node_id, "name")?;
            self.nodes[qualified_name_node]
                .children
                .iter()
                .rev()
                .copied()
                .find(|child| self.nodes[*child].kind == "identifier")
        });
        let Some(name_node) = name_node else {
            return;
        };
        self.model.imports.push(ImportBinding {
            name: alias.clone(),
            qualified_name: qualified_name.clone(),
            range: self.nodes[name_node].range.clone(),
        });
        self.add_symbol(
            node_id,
            name_node,
            SymbolKind::Import,
            scope_id,
            Some(qualified_name),
            None,
            None,
            None,
            Vec::new(),
        );
    }

    fn method_parameters(&self, node_id: usize) -> Vec<Parameter> {
        let Some(parameters_id) = self.field_child(node_id, "parameters") else {
            return Vec::new();
        };
        self.nodes[parameters_id]
            .children
            .iter()
            .filter_map(|child| {
                let node = &self.nodes[*child];
                if node.kind != "formal_parameter" {
                    return None;
                }
                let name = self.field_text(*child, "name")?;
                let type_name = self
                    .field_text(*child, "type")
                    .filter(|name| !is_dynamic_type(name));
                Some(Parameter {
                    name,
                    type_name,
                    required: self.field_child(*child, "default").is_none(),
                    varargs: node
                        .children
                        .iter()
                        .any(|id| self.nodes[*id].kind == "varargs_type"),
                })
            })
            .collect()
    }

    fn resolve_assignments(&mut self) {
        let assignments = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.kind == "assignment_expression")
            .filter_map(|(id, _node)| {
                let left = self.child_field(id, "left")?;
                let right = self.child_field(id, "right")?;
                (self.nodes[left].kind == "identifier").then_some((left, right))
            })
            .collect::<Vec<_>>();
        for (left, right) in assignments {
            let name = self.node_text(left);
            let Some(scope_id) = self.model.node_scopes.get(left).copied() else {
                continue;
            };
            let position = self.nodes[left].range.bytes.start;
            let Some(type_name) = self.infer_type(right) else {
                continue;
            };
            if let Some(symbol_id) = self.lookup_symbol(
                &name,
                scope_id,
                position,
                ReferenceKind::Variable,
                None,
                &[],
            ) {
                if self.model.symbols[symbol_id].type_name.is_none() {
                    self.model.symbols[symbol_id].type_name = Some(type_name);
                }
            }
        }
    }

    fn propagate_initializer_types(&mut self) {
        let mut declarations = Vec::new();
        for (node_id, node) in self.nodes.iter().enumerate() {
            if node.kind == "local_variable_declaration" {
                let names = self.field_children(node_id, "name");
                let values = self.field_children(node_id, "value");
                declarations.extend(names.into_iter().zip(values));
            } else if node.kind == "variable_declarator" {
                let Some(parent_id) = node.parent else {
                    continue;
                };
                if !matches!(
                    self.nodes[parent_id].kind.as_str(),
                    "field_declaration" | "local_variable_declaration"
                ) {
                    continue;
                }
                if self.nodes[parent_id].kind == "local_variable_declaration"
                    && self.field_child(parent_id, "name").is_some()
                {
                    continue;
                }
                if let (Some(name), Some(value)) = (
                    self.field_child(node_id, "name"),
                    self.field_child(node_id, "value"),
                ) {
                    declarations.push((name, value));
                }
            }
        }

        for (name_node, value_node) in declarations {
            let name = self.node_text(name_node);
            let scope_id = self.model.node_scopes[name_node];
            let position = self.nodes[name_node].range.bytes.start;
            let Some(symbol_id) = self.lookup_symbol(
                &name,
                scope_id,
                position,
                ReferenceKind::Variable,
                None,
                &[],
            ) else {
                continue;
            };
            if self.model.symbols[symbol_id].type_name.is_none() {
                if let Some(type_name) = self.infer_type(value_node) {
                    self.model.symbols[symbol_id].type_name = Some(type_name);
                }
            }
        }
    }

    fn collect_references(&mut self) {
        for node_id in 0..self.nodes.len() {
            let node = &self.nodes[node_id];
            let Some(kind) = self.reference_kind(node_id) else {
                continue;
            };
            let name = self.node_text(node_id);
            if name.is_empty() || is_keyword(&name) {
                continue;
            }
            let scope_id = self.model.node_scopes[node_id];
            let argument_count = if kind == ReferenceKind::MethodCall {
                self.call_argument_count(node_id)
            } else {
                None
            };
            let argument_types = if kind == ReferenceKind::MethodCall {
                self.call_argument_types(node_id)
            } else {
                Vec::new()
            };
            let candidates = self.lookup_candidates(
                &name,
                scope_id,
                node.range.bytes.start,
                kind,
                argument_count,
                &argument_types,
            );
            let resolved_symbol = (candidates.len() == 1).then(|| candidates[0]);
            self.model.references.push(Reference {
                name,
                kind,
                range: node.range.clone(),
                scope_id,
                resolved_symbol,
                candidates,
                argument_count,
            });
        }
    }

    fn reference_kind(&self, node_id: usize) -> Option<ReferenceKind> {
        let node = &self.nodes[node_id];
        if node.kind == "type_identifier" {
            return Some(ReferenceKind::Type);
        }
        if node.kind != "identifier" {
            return None;
        }
        let parent_id = node.parent?;
        let parent = &self.nodes[parent_id];
        if node.field_name.as_deref() == Some("name")
            || node.field_name.as_deref() == Some("alias")
            || node.field_name.as_deref() == Some("key")
        {
            return None;
        }
        if matches!(
            parent.kind.as_str(),
            "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "record_declaration"
                | "trait_declaration"
                | "method_declaration"
                | "constructor_declaration"
                | "variable_declarator"
                | "formal_parameter"
                | "closure_parameter"
                | "for_in_statement"
                | "package_declaration"
                | "import_declaration"
                | "annotation_type_declaration"
        ) {
            return None;
        }
        if self.has_ancestor_kind(node_id, &["import_declaration", "package_declaration"]) {
            return None;
        }
        if parent.kind == "field_access" && node.field_name.as_deref() == Some("field") {
            let receiver = self
                .field_child(parent_id, "object")
                .map(|object| self.node_text(object));
            if receiver.as_deref() == Some("this") {
                if parent.field_name.as_deref() == Some("function") {
                    return Some(ReferenceKind::MethodCall);
                }
                return Some(ReferenceKind::Variable);
            }
            return None;
        }
        if parent.kind == "method_invocation" && node.field_name.as_deref() == Some("function") {
            return Some(ReferenceKind::MethodCall);
        }
        Some(ReferenceKind::Variable)
    }

    fn lookup_symbol(
        &self,
        name: &str,
        scope_id: usize,
        position: usize,
        kind: ReferenceKind,
        argument_count: Option<usize>,
        argument_types: &[Option<String>],
    ) -> Option<usize> {
        let candidates = self.lookup_candidates(
            name,
            scope_id,
            position,
            kind,
            argument_count,
            argument_types,
        );
        (candidates.len() == 1).then_some(candidates[0])
    }

    fn lookup_candidates(
        &self,
        name: &str,
        mut scope_id: usize,
        position: usize,
        kind: ReferenceKind,
        argument_count: Option<usize>,
        argument_types: &[Option<String>],
    ) -> Vec<usize> {
        loop {
            let scope = &self.model.scopes[scope_id];
            let mut candidates = scope
                .symbols
                .iter()
                .copied()
                .filter(|id| {
                    let symbol = &self.model.symbols[*id];
                    symbol.name == name
                        && match kind {
                            ReferenceKind::Type => {
                                matches!(symbol.kind, SymbolKind::Class | SymbolKind::Import)
                            }
                            ReferenceKind::MethodCall => symbol.kind.is_callable(),
                            ReferenceKind::Variable => matches!(
                                symbol.kind,
                                SymbolKind::Local
                                    | SymbolKind::Parameter
                                    | SymbolKind::Field
                                    | SymbolKind::Property
                            ),
                        }
                        && (!matches!(symbol.kind, SymbolKind::Local | SymbolKind::Parameter)
                            || symbol.range.bytes.start <= position)
                })
                .collect::<Vec<_>>();
            if !candidates.is_empty() {
                if kind == ReferenceKind::MethodCall {
                    if let Some(count) = argument_count {
                        let matching = candidates
                            .iter()
                            .copied()
                            .filter(|id| {
                                accepts_arguments(&self.model.symbols[*id], count, argument_types)
                            })
                            .collect::<Vec<_>>();
                        candidates = matching;
                    }
                }
                if kind == ReferenceKind::Variable {
                    candidates.sort_by_key(|id| {
                        std::cmp::Reverse(self.model.symbols[*id].range.bytes.start)
                    });
                    return candidates.into_iter().take(1).collect();
                }
                return candidates;
            }
            let Some(parent) = scope.parent else {
                break;
            };
            scope_id = parent;
        }
        Vec::new()
    }

    fn call_node(&self, function_node: usize) -> Option<usize> {
        let parent_id = self.nodes[function_node].parent?;
        if self.nodes[parent_id].kind == "method_invocation"
            && self.nodes[function_node].field_name.as_deref() == Some("function")
        {
            return Some(parent_id);
        }
        if self.nodes[parent_id].kind == "field_access"
            && self.nodes[parent_id].field_name.as_deref() == Some("function")
        {
            let invocation_id = self.nodes[parent_id].parent?;
            if self.nodes[invocation_id].kind == "method_invocation" {
                return Some(invocation_id);
            }
        }
        None
    }

    fn call_argument_count(&self, function_node: usize) -> Option<usize> {
        let invocation_id = self.call_node(function_node)?;
        let arguments = self.child_field(invocation_id, "arguments")?;
        Some(
            self.nodes[arguments]
                .children
                .iter()
                .filter(|id| self.nodes[**id].named)
                .count(),
        )
    }

    fn call_argument_types(&self, function_node: usize) -> Vec<Option<String>> {
        let Some(invocation_id) = self.call_node(function_node) else {
            return Vec::new();
        };
        let Some(arguments) = self.child_field(invocation_id, "arguments") else {
            return Vec::new();
        };
        self.nodes[arguments]
            .children
            .iter()
            .filter(|id| self.nodes[**id].named)
            .map(|id| self.infer_type(*id))
            .collect()
    }

    fn infer_type(&self, node_id: usize) -> Option<String> {
        let node = &self.nodes[node_id];
        match node.kind.as_str() {
            "string_literal" => Some("String".into()),
            "boolean_literal" => Some("boolean".into()),
            "number_literal" => {
                let literal = self.node_text(node_id);
                Some(
                    if literal.contains('.') {
                        "BigDecimal"
                    } else if literal.ends_with('l') || literal.ends_with('L') {
                        "Long"
                    } else {
                        "Integer"
                    }
                    .into(),
                )
            }
            "list_literal" => Some("List".into()),
            "map_literal" => Some("Map".into()),
            "closure" => Some("Closure".into()),
            "object_creation_expression" | "array_creation_expression" | "cast_expression" => self
                .field_text(node_id, "type")
                .filter(|name| !is_dynamic_type(name)),
            "method_invocation" => {
                let function = self.field_child(node_id, "function")?;
                let function_name_node = if self.nodes[function].kind == "identifier" {
                    function
                } else if self.nodes[function].kind == "field_access" {
                    let receiver = self
                        .field_child(function, "object")
                        .map(|object| self.node_text(object));
                    if receiver.as_deref() != Some("this") {
                        return None;
                    }
                    self.field_child(function, "field")?
                } else {
                    return None;
                };
                let name = self.node_text(function_name_node);
                if let Some(reference) = self.model.references.iter().find(|reference| {
                    reference.kind == ReferenceKind::MethodCall
                        && reference.range.bytes == self.nodes[function_name_node].range.bytes
                }) {
                    if let Some(symbol_id) = reference.resolved_symbol {
                        return self.model.symbols[symbol_id].type_name.clone();
                    }
                }
                let scope_id = self.model.node_scopes[node_id];
                let argument_count = self.call_argument_count(function_name_node);
                let argument_types = self.call_argument_types(function_name_node);
                let candidates = self.lookup_candidates(
                    &name,
                    scope_id,
                    node.range.bytes.start,
                    ReferenceKind::MethodCall,
                    argument_count,
                    &argument_types,
                );
                if candidates.len() == 1 {
                    self.model.symbols[candidates[0]].type_name.clone()
                } else {
                    None
                }
            }
            "parenthesized_expression" => node
                .children
                .iter()
                .find_map(|child| self.infer_type(*child)),
            "identifier" => {
                let name = self.node_text(node_id);
                let scope_id = self.model.node_scopes.get(node_id).copied()?;
                let position = node.range.bytes.start;
                self.lookup_symbol(
                    &name,
                    scope_id,
                    position,
                    ReferenceKind::Variable,
                    None,
                    &[],
                )
                .and_then(|id| self.model.symbols[id].type_name.clone())
            }
            _ => None,
        }
    }

    fn field_child(&self, node_id: usize, field: &str) -> Option<usize> {
        self.nodes[node_id]
            .children
            .iter()
            .copied()
            .find(|child| self.nodes[*child].field_name.as_deref() == Some(field))
    }

    fn child_field(&self, node_id: usize, field: &str) -> Option<usize> {
        self.field_child(node_id, field)
    }

    fn field_text(&self, node_id: usize, field: &str) -> Option<String> {
        self.field_child(node_id, field)
            .map(|child| self.node_text(child))
    }

    fn field_children(&self, node_id: usize, field: &str) -> Vec<usize> {
        self.nodes[node_id]
            .children
            .iter()
            .copied()
            .filter(|child| self.nodes[*child].field_name.as_deref() == Some(field))
            .collect()
    }

    fn node_text(&self, node_id: usize) -> String {
        self.source
            .get(self.nodes[node_id].range.bytes.clone())
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    fn has_ancestor_kind(&self, node_id: usize, kinds: &[&str]) -> bool {
        let mut parent = self.nodes[node_id].parent;
        while let Some(id) = parent {
            if kinds.contains(&self.nodes[id].kind.as_str()) {
                return true;
            }
            parent = self.nodes[id].parent;
        }
        false
    }
}

fn is_class_declaration(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "trait_declaration"
            | "annotation_type_declaration"
    )
}

fn is_dynamic_type(name: &str) -> bool {
    matches!(name.trim(), "def" | "var" | "dynamic")
}

fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "this"
            | "super"
            | "new"
            | "return"
            | "throw"
            | "true"
            | "false"
            | "null"
            | "instanceof"
            | "in"
            | "as"
            | "def"
            | "class"
            | "interface"
            | "trait"
            | "enum"
            | "package"
            | "import"
            | "void"
            | "static"
            | "final"
    )
}

fn accepts_arguments(symbol: &Symbol, count: usize, argument_types: &[Option<String>]) -> bool {
    let required = symbol
        .parameters
        .iter()
        .filter(|parameter| parameter.required && !parameter.varargs)
        .count();
    let has_varargs = symbol.parameters.iter().any(|parameter| parameter.varargs);
    if count < required || (!has_varargs && count > symbol.parameters.len()) {
        return false;
    }
    symbol
        .parameters
        .iter()
        .take(count)
        .enumerate()
        .all(|(index, parameter)| {
            let Some(argument_type) = argument_types.get(index).and_then(Option::as_deref) else {
                return true;
            };
            let Some(parameter_type) = parameter.type_name.as_deref() else {
                return true;
            };
            types_compatible(argument_type, parameter_type)
        })
}

fn types_compatible(actual: &str, expected: &str) -> bool {
    let actual = normalize_type_name(actual.trim());
    let expected = normalize_type_name(expected.trim());
    actual == expected || expected == "Object" || expected == "def"
}

fn normalize_type_name(name: &str) -> &str {
    match name.rsplit('.').next().unwrap_or(name) {
        "String" => "String",
        "Integer" | "int" => "Integer",
        "Boolean" | "boolean" => "Boolean",
        "Long" | "long" => "Long",
        "Double" | "double" => "Double",
        "Float" | "float" => "Float",
        "Short" | "short" => "Short",
        "Byte" | "byte" => "Byte",
        "Character" | "char" => "Character",
        other => other,
    }
}

fn format_signature(
    name: &str,
    return_type: Option<&str>,
    parameters: &[Parameter],
    constructor: bool,
) -> String {
    let parameters = parameters
        .iter()
        .map(|parameter| {
            let type_name = parameter.type_name.as_deref().unwrap_or("def");
            let suffix = if parameter.varargs {
                "..."
            } else if !parameter.required {
                " = …"
            } else {
                ""
            };
            format!("{type_name} {}{suffix}", parameter.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    if constructor {
        format!("{name}({parameters})")
    } else if let Some(return_type) = return_type {
        format!("{return_type} {name}({parameters})")
    } else {
        format!("{name}({parameters})")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexedSymbol {
    pub uri: String,
    pub symbol: Symbol,
}

#[derive(Default)]
pub struct WorkspaceIndex {
    documents: HashMap<String, SemanticModel>,
    classes_by_name: HashMap<String, Vec<IndexedSymbol>>,
    classes_by_qualified_name: HashMap<String, Vec<IndexedSymbol>>,
    class_entries_by_uri: HashMap<String, Vec<IndexedSymbol>>,
}

impl WorkspaceIndex {
    pub fn from_documents<I>(documents: I) -> Self
    where
        I: IntoIterator<Item = (String, SemanticModel)>,
    {
        let mut index = Self {
            documents: documents.into_iter().collect(),
            classes_by_name: HashMap::new(),
            classes_by_qualified_name: HashMap::new(),
            class_entries_by_uri: HashMap::new(),
        };
        index.rebuild_class_index();
        index
    }

    pub fn update(&mut self, uri: impl Into<String>, model: SemanticModel) {
        let uri = uri.into();
        self.remove_class_entries(&uri);
        self.add_class_entries(&uri, &model);
        self.documents.insert(uri, model);
    }

    pub fn update_source(
        &mut self,
        uri: impl Into<String>,
        source: &str,
        encoding: PositionEncoding,
    ) -> Result<(), String> {
        let document = GroovyDocument::new(source, encoding)?;
        self.update(uri, SemanticModel::analyze(&document));
        Ok(())
    }

    pub fn remove(&mut self, uri: &str) {
        self.documents.remove(uri);
        self.remove_class_entries(uri);
    }

    pub fn model(&self, uri: &str) -> Option<&SemanticModel> {
        self.documents.get(uri)
    }

    pub fn document_count(&self) -> usize {
        self.documents.len()
    }

    pub fn find_classes(&self, name: &str) -> Vec<IndexedSymbol> {
        self.classes_by_name.get(name).cloned().unwrap_or_default()
    }

    pub fn find_qualified_class(&self, name: &str) -> Vec<IndexedSymbol> {
        self.classes_by_qualified_name
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    pub fn all_classes(&self) -> Vec<IndexedSymbol> {
        let mut classes = self
            .classes_by_name
            .values()
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        classes.sort_by(|left, right| {
            left.symbol
                .name
                .cmp(&right.symbol.name)
                .then_with(|| left.uri.cmp(&right.uri))
        });
        classes
    }

    fn add_class_entries(&mut self, uri: &str, model: &SemanticModel) {
        let mut document_entries = Vec::new();
        for symbol in &model.symbols {
            if symbol.kind != SymbolKind::Class {
                continue;
            }
            let indexed = IndexedSymbol {
                uri: uri.to_owned(),
                symbol: symbol.clone(),
            };
            self.classes_by_name
                .entry(symbol.name.clone())
                .or_default()
                .push(indexed.clone());
            if let Some(name) = &symbol.qualified_name {
                self.classes_by_qualified_name
                    .entry(name.clone())
                    .or_default()
                    .push(indexed.clone());
            }
            document_entries.push(indexed);
        }
        self.class_entries_by_uri
            .insert(uri.to_owned(), document_entries);
    }

    fn remove_class_entries(&mut self, uri: &str) {
        let Some(entries) = self.class_entries_by_uri.remove(uri) else {
            return;
        };
        for entry in entries {
            let name = entry.symbol.name;
            let name_is_empty = self.classes_by_name.get_mut(&name).is_some_and(|bucket| {
                bucket.retain(|candidate| candidate.uri != uri);
                bucket.is_empty()
            });
            if name_is_empty {
                self.classes_by_name.remove(&name);
            }
            if let Some(qualified_name) = entry.symbol.qualified_name {
                let qualified_name_is_empty = self
                    .classes_by_qualified_name
                    .get_mut(&qualified_name)
                    .is_some_and(|bucket| {
                        bucket.retain(|candidate| candidate.uri != uri);
                        bucket.is_empty()
                    });
                if qualified_name_is_empty {
                    self.classes_by_qualified_name.remove(&qualified_name);
                }
            }
        }
    }

    fn rebuild_class_index(&mut self) {
        self.classes_by_name.clear();
        self.classes_by_qualified_name.clear();
        self.class_entries_by_uri.clear();
        let documents = self
            .documents
            .iter()
            .map(|(uri, model)| (uri.clone(), model.clone()))
            .collect::<Vec<_>>();
        for (uri, model) in documents {
            self.add_class_entries(&uri, &model);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(source: &str) -> SemanticModel {
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        SemanticModel::analyze(&document)
    }

    fn symbols<'a>(model: &'a SemanticModel, name: &str) -> Vec<&'a Symbol> {
        model
            .symbols
            .iter()
            .filter(|symbol| symbol.name == name)
            .collect()
    }

    struct FixtureTypeProvider(Vec<ExternalType>);

    impl TypeProvider for FixtureTypeProvider {
        fn find_type(&self, name: &str) -> Vec<ExternalType> {
            self.0
                .iter()
                .filter(|ty| ty.qualified_name == name || ty.qualified_name.rsplit('.').next() == Some(name))
                .cloned()
                .collect()
        }
    }

    fn external_method(name: &str, declaring_type: &str, signature: &str, is_static: bool) -> ExternalMember {
        ExternalMember {
            name: name.into(),
            kind: SymbolKind::Method,
            declaring_type: declaring_type.into(),
            type_name: Some("String".into()),
            signature: Some(signature.into()),
            parameters: Vec::new(),
            visibility: MemberVisibility::Public,
            is_static,
        }
    }

    #[test]
    fn external_type_provider_resolves_inherited_members_and_overloads() {
        let provider = FixtureTypeProvider(vec![
            ExternalType {
                qualified_name: "demo.Base".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.Named".into()],
                type_parameters: vec!["T".into()],
                members: vec![
                    external_method("send", "demo.Base", "send(String)", false),
                    external_method("send", "demo.Base", "send(Integer)", false),
                    external_method("create", "demo.Base", "create()", true),
                ],
            },
            ExternalType {
                qualified_name: "demo.Named".into(),
                kind: SymbolKind::Class,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![external_method("name", "demo.Named", "name()", false)],
            },
            ExternalType {
                qualified_name: "demo.Service".into(),
                kind: SymbolKind::Class,
                super_class: Some("demo.Base<String>".into()),
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
        ]);

        assert!(matches!(
            resolve_members(&provider, "demo.Service", "send", Some(false)),
            MemberResolution::Resolved(members) if members.len() == 2
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Service", "name", Some(false)),
            MemberResolution::Resolved(members) if members.len() == 1 && members[0].declaring_type == "demo.Named"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Service", "create", Some(true)),
            MemberResolution::Resolved(members) if members.len() == 1
        ));
        assert_eq!(
            resolve_members(&provider, "demo.Service", "create", Some(false)),
            MemberResolution::Unknown
        );
    }

    #[test]
    fn external_type_provider_preserves_ambiguous_types_and_hides_private_members() {
        let duplicate = ExternalType {
            qualified_name: "demo.Service".into(),
            kind: ExternalTypeKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: Vec::new(),
        };
        let ambiguous = FixtureTypeProvider(vec![duplicate.clone(), duplicate]);
        assert_eq!(
            resolve_members(&ambiguous, "demo.Service", "run", None),
            MemberResolution::Ambiguous(Vec::new())
        );

        let private_provider = FixtureTypeProvider(vec![ExternalType {
            qualified_name: "demo.Private".into(),
            kind: SymbolKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: vec![ExternalMember {
                name: "secret".into(),
                kind: SymbolKind::Field,
                declaring_type: "demo.Private".into(),
                type_name: Some("String".into()),
                signature: None,
                parameters: Vec::new(),
                visibility: MemberVisibility::Private,
                is_static: false,
            }],
        }]);
        assert_eq!(
            resolve_members(&private_provider, "demo.Private", "secret", None),
            MemberResolution::Unknown
        );
    }

    #[test]
    fn resolves_method_parameters_and_fields_to_exact_ranges() {
        let source = "package demo\nclass Service {\n  String endpoint\n  private String secret\n  String send(String value) { return value }\n  String endpointValue() { return this.endpoint }\n}\n";
        let model = model(source);
        let field = symbols(&model, "endpoint").into_iter().next().unwrap();
        let parameter = symbols(&model, "value").into_iter().next().unwrap();
        assert_eq!(field.kind, SymbolKind::Property);
        assert_eq!(symbols(&model, "secret")[0].kind, SymbolKind::Field);
        assert_eq!(symbols(&model, "demo")[0].kind, SymbolKind::Package);
        assert_eq!(field.type_name.as_deref(), Some("String"));
        assert_eq!(parameter.kind, SymbolKind::Parameter);
        assert_eq!(&source[parameter.range.bytes.clone()], "value");
        let reference = model
            .references
            .iter()
            .find(|reference| {
                reference.name == "value"
                    && reference.range.bytes.start > parameter.range.bytes.start
            })
            .unwrap();
        assert_eq!(reference.resolved_symbol, Some(parameter.id));
        assert_eq!(&source[reference.range.bytes.clone()], "value");
        let field_reference = model
            .references
            .iter()
            .find(|reference| reference.name == "endpoint")
            .unwrap();
        assert_eq!(field_reference.resolved_symbol, Some(field.id));
    }

    #[test]
    fn nested_blocks_shadow_locals_without_losing_outer_binding() {
        let source = "def run() {\n  def value = 'outer'\n  if (true) { def value = 1; println value }\n  println value\n}\n";
        let model = model(source);
        let declarations = symbols(&model, "value");
        assert_eq!(declarations.len(), 2);
        let references = model
            .references
            .iter()
            .filter(|reference| reference.name == "value")
            .collect::<Vec<_>>();
        assert_eq!(references.len(), 2);
        assert_ne!(references[0].resolved_symbol, references[1].resolved_symbol);
        let resolved = references
            .iter()
            .filter_map(|reference| reference.resolved_symbol)
            .filter_map(|id| model.symbol(id))
            .filter_map(|symbol| symbol.type_name.as_deref())
            .collect::<HashSet<_>>();
        assert!(resolved.contains("Integer"));
        assert!(resolved.contains("String"));
    }

    #[test]
    fn closure_and_method_parameters_have_distinct_lexical_scopes() {
        let source =
            "def outer(String value) { [1].each { item -> println item; println value } }\n";
        let model = model(source);
        assert!(symbols(&model, "value")
            .iter()
            .any(|symbol| symbol.kind == SymbolKind::Parameter));
        assert!(symbols(&model, "item")
            .iter()
            .any(|symbol| symbol.kind == SymbolKind::Parameter));
        let references = model
            .references
            .iter()
            .filter(|reference| reference.name == "item" || reference.name == "value")
            .collect::<Vec<_>>();
        assert_eq!(references.len(), 2);
        assert!(references
            .iter()
            .all(|reference| reference.resolved_symbol.is_some()));
    }

    #[test]
    fn imports_and_nested_classes_have_qualified_names() {
        let source =
            "package demo\nimport java.util.Date as Clock\nclass Outer { class Inner {} }\n";
        let model = model(source);
        assert_eq!(model.package_name.as_deref(), Some("demo"));
        let import = symbols(&model, "Clock").into_iter().next().unwrap();
        assert_eq!(import.kind, SymbolKind::Import);
        assert_eq!(import.type_name.as_deref(), Some("java.util.Date"));
        let inner = symbols(&model, "Inner").into_iter().next().unwrap();
        assert_eq!(inner.qualified_name.as_deref(), Some("demo.Outer.Inner"));
    }

    #[test]
    fn explicit_and_literal_types_are_propagated_but_dynamic_values_stay_unknown() {
        let source = "def name = 'jenkins'\ndef count = 42\ndef service = new Service()\ndef unknown = dynamicCall()\n";
        let model = model(source);
        assert_eq!(
            symbols(&model, "name")[0].type_name.as_deref(),
            Some("String")
        );
        assert_eq!(
            symbols(&model, "count")[0].type_name.as_deref(),
            Some("Integer")
        );
        assert_eq!(
            symbols(&model, "service")[0].type_name.as_deref(),
            Some("Service")
        );
        assert_eq!(symbols(&model, "unknown")[0].type_name, None);
    }

    #[test]
    fn explicit_method_return_signatures_propagate_to_local_values() {
        let model = model(
            "class Factory { Service create() { new Service() } void run() { def service = create() } }\nclass Service {}\n",
        );
        assert_eq!(
            symbols(&model, "service")[0].type_name.as_deref(),
            Some("Service")
        );
    }

    #[test]
    fn assignment_propagates_a_known_type_to_an_untyped_local() {
        let model = model("def value\nvalue = 'assigned'\n");
        assert_eq!(
            symbols(&model, "value")[0].type_name.as_deref(),
            Some("String")
        );
    }

    #[test]
    fn overload_candidates_use_known_argument_types_without_guessing_dynamic_calls() {
        let source = "class Sender {\n void send(String value) {}\n void send(Integer value) {}\n void run() { send('x'); send(dynamicCall()) }\n}\n";
        let model = model(source);
        let calls = model
            .references
            .iter()
            .filter(|reference| {
                reference.kind == ReferenceKind::MethodCall && reference.name == "send"
            })
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        let string_call = calls
            .iter()
            .find(|call| {
                call.resolved_symbol
                    .and_then(|id| model.symbol(id))
                    .is_some_and(|symbol| {
                        symbol.parameters[0].type_name.as_deref() == Some("String")
                    })
            })
            .unwrap();
        assert!(string_call.resolved_symbol.is_some());
        let dynamic_call = calls
            .iter()
            .find(|call| call.candidates.len() == 2)
            .unwrap();
        assert!(dynamic_call.resolved_symbol.is_none());
    }

    #[test]
    fn measures_analysis_on_a_representative_shared_library_workspace() {
        use std::time::Instant;

        let source =
            include_str!("../../../tests/fixtures/groovy-parser-spike/SharedLibrary.groovy");
        let started = Instant::now();
        let mut documents = Vec::new();
        for index in 0..32 {
            let uri = format!("file:///workspace/src/Library{index}.groovy");
            let source = source.replace("Deployment", &format!("Deployment{index}"));
            let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
            documents.push((uri, SemanticModel::analyze(&document)));
        }
        let workspace = WorkspaceIndex::from_documents(documents);
        let elapsed = started.elapsed();
        eprintln!(
            "Groovy semantic analysis: 32 Shared Library files, {} indexed classes, {:?}",
            workspace.all_classes().len(),
            elapsed
        );
        assert_eq!(workspace.document_count(), 32);
        assert_eq!(workspace.all_classes().len(), 32);
    }

    #[test]
    fn workspace_index_replaces_and_removes_changed_documents() {
        let mut index = WorkspaceIndex::default();
        index
            .update_source(
                "file:///workspace/A.groovy",
                "package demo\nclass A {}\n",
                PositionEncoding::Utf16,
            )
            .unwrap();
        assert_eq!(index.find_qualified_class("demo.A").len(), 1);
        index
            .update_source(
                "file:///workspace/A.groovy",
                "package demo\nclass B {}\n",
                PositionEncoding::Utf16,
            )
            .unwrap();
        assert!(index.find_qualified_class("demo.A").is_empty());
        assert_eq!(index.find_qualified_class("demo.B").len(), 1);
        index.remove("file:///workspace/A.groovy");
        assert_eq!(index.document_count(), 0);
        assert!(index.find_classes("B").is_empty());
    }
}
 {
            token.push(character);
        } else {
            flush(&mut result, &mut token);
            result.push(character);
        }
    }
    flush(&mut result, &mut token);
    result
}

fn erase_generic_arguments(type_name: &str) -> String {
    let mut depth = 0usize;
    let mut result = String::new();
    for character in type_name.trim().chars() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => result.push(character),
            _ => {}
        }
    }
    result.trim().to_owned()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Symbol {
    pub id: usize,
    pub name: String,
    pub kind: SymbolKind,
    pub type_name: Option<String>,
    pub signature: Option<String>,
    pub qualified_name: Option<String>,
    pub range: SyntaxRange,
    pub full_range: SyntaxRange,
    pub scope_id: usize,
    pub container: Option<String>,
    pub parameters: Vec<Parameter>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scope {
    pub id: usize,
    pub kind: ScopeKind,
    pub range: SyntaxRange,
    pub parent: Option<usize>,
    pub owner_symbol: Option<usize>,
    pub symbols: Vec<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub name: String,
    pub kind: ReferenceKind,
    pub range: SyntaxRange,
    pub scope_id: usize,
    pub resolved_symbol: Option<usize>,
    pub candidates: Vec<usize>,
    pub argument_count: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportBinding {
    pub name: String,
    pub qualified_name: String,
    pub range: SyntaxRange,
}

#[derive(Clone, Debug)]
pub struct SemanticModel {
    pub package_name: Option<String>,
    pub scopes: Vec<Scope>,
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
    pub imports: Vec<ImportBinding>,
    node_scopes: Vec<usize>,
}

impl SemanticModel {
    pub fn analyze(document: &GroovyDocument) -> Self {
        let nodes = document.nodes();
        let root_range = nodes
            .first()
            .map(|node| node.range.clone())
            .unwrap_or(SyntaxRange {
                bytes: 0..0,
                start: groovy_syntax::TextPosition {
                    line: 0,
                    character: 0,
                },
                end: groovy_syntax::TextPosition {
                    line: 0,
                    character: 0,
                },
            });
        let root = Scope {
            id: 0,
            kind: ScopeKind::CompilationUnit,
            range: root_range,
            parent: None,
            owner_symbol: None,
            symbols: Vec::new(),
        };
        let mut builder = Builder {
            source: document.source(),
            nodes: &nodes,
            model: Self {
                package_name: None,
                scopes: vec![root],
                symbols: Vec::new(),
                references: Vec::new(),
                imports: Vec::new(),
                node_scopes: vec![0; nodes.len()],
            },
        };
        if !nodes.is_empty() {
            builder.visit(0, 0, None);
            builder.resolve_assignments();
            builder.collect_references();
            builder.propagate_initializer_types();
            builder.resolve_assignments();
        }
        builder.model
    }

    pub fn visible_symbols_at(&self, byte_offset: usize) -> Vec<&Symbol> {
        let Some(mut scope_id) = self.scope_at(byte_offset) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut visible = Vec::new();
        loop {
            let scope = &self.scopes[scope_id];
            for symbol_id in scope.symbols.iter().rev() {
                let symbol = &self.symbols[*symbol_id];
                if symbol.kind == SymbolKind::Package {
                    continue;
                }
                if matches!(symbol.kind, SymbolKind::Local | SymbolKind::Parameter)
                    && symbol.range.bytes.start > byte_offset
                {
                    continue;
                }
                let key = (symbol.name.clone(), symbol.kind, symbol.signature.clone());
                if seen.insert(key) {
                    visible.push(symbol);
                }
            }
            let Some(parent) = scope.parent else {
                break;
            };
            scope_id = parent;
        }
        visible.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.kind.as_str().cmp(right.kind.as_str()))
                .then_with(|| left.signature.cmp(&right.signature))
        });
        visible
    }

    pub fn reference_at(&self, byte_offset: usize) -> Option<&Reference> {
        self.references.iter().find(|reference| {
            reference.range.bytes.start <= byte_offset && byte_offset <= reference.range.bytes.end
        })
    }

    pub fn declaration_at(&self, byte_offset: usize) -> Option<&Symbol> {
        self.symbols.iter().find(|symbol| {
            symbol.range.bytes.start <= byte_offset && byte_offset <= symbol.range.bytes.end
        })
    }

    pub fn definition_at(&self, byte_offset: usize) -> Option<&Symbol> {
        if let Some(symbol) = self.declaration_at(byte_offset) {
            return Some(symbol);
        }
        let reference = self.reference_at(byte_offset)?;
        reference
            .resolved_symbol
            .and_then(|id| self.symbols.get(id))
    }

    pub fn document_symbols(&self) -> Vec<&Symbol> {
        let mut symbols = self
            .symbols
            .iter()
            .filter(|symbol| symbol.kind.is_document_symbol())
            .collect::<Vec<_>>();
        symbols.sort_by_key(|symbol| symbol.range.bytes.start);
        symbols
    }

    pub fn symbol(&self, id: usize) -> Option<&Symbol> {
        self.symbols.get(id)
    }

    fn scope_at(&self, byte_offset: usize) -> Option<usize> {
        self.scopes
            .iter()
            .filter(|scope| {
                scope.range.bytes.start <= byte_offset && byte_offset <= scope.range.bytes.end
            })
            .min_by_key(|scope| {
                scope
                    .range
                    .bytes
                    .end
                    .saturating_sub(scope.range.bytes.start)
            })
            .map(|scope| scope.id)
    }
}

struct Builder<'a> {
    source: &'a str,
    nodes: &'a [SyntaxNode],
    model: SemanticModel,
}

impl Builder<'_> {
    fn visit(&mut self, node_id: usize, mut scope_id: usize, class_name: Option<String>) {
        self.model.node_scopes[node_id] = scope_id;
        let kind = self.nodes[node_id].kind.clone();

        if kind == "package_declaration" {
            if let Some(name_node) = self.field_child(node_id, "name") {
                let name = self.node_text(name_node);
                self.model.package_name = Some(name.clone());
                self.add_symbol(
                    node_id,
                    name_node,
                    SymbolKind::Package,
                    scope_id,
                    None,
                    None,
                    Some(name),
                    None,
                    Vec::new(),
                );
            }
        }

        if kind == "import_declaration" {
            self.add_import(node_id, scope_id);
        }

        if is_class_declaration(&kind) {
            let name_node = self.field_child(node_id, "name");
            let name = name_node.map(|id| self.node_text(id)).unwrap_or_default();
            if !name.is_empty() {
                let qualified_name = match (&self.model.package_name, &class_name) {
                    (Some(_package), Some(parent)) => Some(format!("{parent}.{name}")),
                    (Some(package), None) => Some(format!("{package}.{name}")),
                    (None, Some(parent)) => Some(format!("{parent}.{name}")),
                    (None, None) => Some(name.clone()),
                };
                let symbol_id = self.add_symbol(
                    node_id,
                    name_node.unwrap(),
                    SymbolKind::Class,
                    scope_id,
                    Some(qualified_name.clone().unwrap_or(name.clone())),
                    None,
                    qualified_name.clone(),
                    class_name.clone(),
                    Vec::new(),
                );
                scope_id = self.add_scope(node_id, ScopeKind::Class, scope_id, Some(symbol_id));
                for child in self.nodes[node_id].children.clone() {
                    self.visit(child, scope_id, qualified_name.clone());
                }
                return;
            }
        }

        if matches!(
            kind.as_str(),
            "method_declaration" | "constructor_declaration"
        ) {
            if let Some(name_node) = self.field_child(node_id, "name") {
                let name = self.node_text(name_node);
                let parameters = self.method_parameters(node_id);
                let return_type = if kind == "constructor_declaration" {
                    class_name.clone()
                } else {
                    self.field_text(node_id, "return_type")
                        .filter(|name| !is_dynamic_type(name))
                };
                let signature = Some(format_signature(
                    &name,
                    return_type.as_deref(),
                    &parameters,
                    kind == "constructor_declaration",
                ));
                let symbol_kind = if kind == "constructor_declaration" {
                    SymbolKind::Constructor
                } else {
                    SymbolKind::Method
                };
                let symbol_id = self.add_symbol(
                    node_id,
                    name_node,
                    symbol_kind,
                    scope_id,
                    return_type,
                    signature,
                    None,
                    class_name.clone(),
                    parameters,
                );
                let method_scope =
                    self.add_scope(node_id, ScopeKind::Method, scope_id, Some(symbol_id));
                for child in self.nodes[node_id].children.clone() {
                    self.visit(child, method_scope, class_name.clone());
                }
                return;
            }
        }

        if kind == "closure" {
            scope_id = self.add_scope(node_id, ScopeKind::Closure, scope_id, None);
        } else if kind == "block" {
            scope_id = self.add_scope(node_id, ScopeKind::Block, scope_id, None);
        }

        if kind == "formal_parameter" || kind == "closure_parameter" {
            self.add_parameter(node_id, scope_id);
        }

        if kind == "local_variable_declaration" {
            let names = self.field_children(node_id, "name");
            let values = self.field_children(node_id, "value");
            for (index, name_node) in names.iter().enumerate() {
                let explicit_type = self
                    .field_text(node_id, "type")
                    .filter(|name| !is_dynamic_type(name));
                let inferred_type = values.get(index).and_then(|value| self.infer_type(*value));
                self.add_symbol(
                    node_id,
                    *name_node,
                    SymbolKind::Local,
                    scope_id,
                    explicit_type.or(inferred_type),
                    None,
                    None,
                    class_name.clone(),
                    Vec::new(),
                );
            }
        }

        if kind == "for_in_statement" {
            scope_id = self.add_scope(node_id, ScopeKind::Block, scope_id, None);
            if let Some(name_node) = self.field_child(node_id, "variable") {
                let type_name = self
                    .field_text(node_id, "type")
                    .filter(|name| !is_dynamic_type(name));
                self.add_symbol(
                    node_id,
                    name_node,
                    SymbolKind::Local,
                    scope_id,
                    type_name,
                    None,
                    None,
                    class_name.clone(),
                    Vec::new(),
                );
            }
        }

        if kind == "variable_declarator" {
            self.add_variable(node_id, scope_id, class_name.as_deref());
        }

        for child in self.nodes[node_id].children.clone() {
            self.visit(child, scope_id, class_name.clone());
        }
    }

    fn add_scope(
        &mut self,
        node_id: usize,
        kind: ScopeKind,
        parent: usize,
        owner_symbol: Option<usize>,
    ) -> usize {
        let id = self.model.scopes.len();
        self.model.scopes.push(Scope {
            id,
            kind,
            range: self.nodes[node_id].range.clone(),
            parent: Some(parent),
            owner_symbol,
            symbols: Vec::new(),
        });
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn add_symbol(
        &mut self,
        declaration_node: usize,
        name_node: usize,
        kind: SymbolKind,
        scope_id: usize,
        type_name: Option<String>,
        signature: Option<String>,
        qualified_name: Option<String>,
        container: Option<String>,
        parameters: Vec<Parameter>,
    ) -> usize {
        let id = self.model.symbols.len();
        self.model.symbols.push(Symbol {
            id,
            name: self.node_text(name_node),
            kind,
            type_name,
            signature,
            qualified_name,
            range: self.nodes[name_node].range.clone(),
            full_range: self.nodes[declaration_node].range.clone(),
            scope_id,
            container,
            parameters,
        });
        self.model.scopes[scope_id].symbols.push(id);
        id
    }

    fn add_parameter(&mut self, node_id: usize, scope_id: usize) {
        let Some(name_node) = self.field_child(node_id, "name") else {
            return;
        };
        let type_name = self
            .field_text(node_id, "type")
            .filter(|name| !is_dynamic_type(name));
        let default = self.field_child(node_id, "default").is_some();
        let varargs = type_name
            .as_deref()
            .is_some_and(|name| name.ends_with("..."));
        self.add_symbol(
            node_id,
            name_node,
            SymbolKind::Parameter,
            scope_id,
            type_name,
            None,
            None,
            None,
            Vec::new(),
        );
        if let Some(parameter) = self.model.symbols.last_mut() {
            if default {
                parameter.signature = Some("optional".into());
            }
            if varargs {
                parameter.signature = Some("varargs".into());
            }
        }
    }

    fn add_variable(&mut self, node_id: usize, scope_id: usize, class_name: Option<&str>) {
        let Some(name_node) = self.field_child(node_id, "name") else {
            return;
        };
        let parent = self.nodes[node_id].parent;
        let parent_kind = parent
            .map(|id| self.nodes[id].kind.clone())
            .unwrap_or_default();
        let kind = match parent_kind.as_str() {
            "field_declaration" => {
                let declaration_id = parent.unwrap_or(node_id);
                let declaration = self
                    .source
                    .get(self.nodes[declaration_id].range.bytes.clone())
                    .unwrap_or_default();
                let name_offset = self.nodes[name_node]
                    .range
                    .bytes
                    .start
                    .saturating_sub(self.nodes[declaration_id].range.bytes.start);
                let prefix = declaration.get(..name_offset).unwrap_or_default();
                if prefix
                    .split_whitespace()
                    .any(|token| matches!(token, "public" | "protected" | "private"))
                {
                    SymbolKind::Field
                } else {
                    SymbolKind::Property
                }
            }
            "local_variable_declaration" | "multi_assignment_declaration" => {
                if parent.is_some_and(|id| self.field_child(id, "name").is_some()) {
                    return;
                }
                SymbolKind::Local
            }
            _ => return,
        };
        let explicit_type = self
            .field_text(node_id, "type")
            .or_else(|| parent.and_then(|id| self.field_text(id, "type")))
            .filter(|name| !is_dynamic_type(name));
        let initializer = self.field_child(node_id, "value");
        let inferred_type = initializer.and_then(|id| self.infer_type(id));
        let type_name = explicit_type.or(inferred_type);
        self.add_symbol(
            node_id,
            name_node,
            kind,
            scope_id,
            type_name,
            None,
            None,
            class_name.map(str::to_owned),
            Vec::new(),
        );
    }

    fn add_import(&mut self, node_id: usize, scope_id: usize) {
        let Some(qualified_name) = self.field_text(node_id, "name") else {
            return;
        };
        let alias = self
            .field_text(node_id, "alias")
            .or_else(|| qualified_name.rsplit('.').next().map(str::to_owned))
            .unwrap_or_default();
        let name_node = self.field_child(node_id, "alias").or_else(|| {
            let qualified_name_node = self.field_child(node_id, "name")?;
            self.nodes[qualified_name_node]
                .children
                .iter()
                .rev()
                .copied()
                .find(|child| self.nodes[*child].kind == "identifier")
        });
        let Some(name_node) = name_node else {
            return;
        };
        self.model.imports.push(ImportBinding {
            name: alias.clone(),
            qualified_name: qualified_name.clone(),
            range: self.nodes[name_node].range.clone(),
        });
        self.add_symbol(
            node_id,
            name_node,
            SymbolKind::Import,
            scope_id,
            Some(qualified_name),
            None,
            None,
            None,
            Vec::new(),
        );
    }

    fn method_parameters(&self, node_id: usize) -> Vec<Parameter> {
        let Some(parameters_id) = self.field_child(node_id, "parameters") else {
            return Vec::new();
        };
        self.nodes[parameters_id]
            .children
            .iter()
            .filter_map(|child| {
                let node = &self.nodes[*child];
                if node.kind != "formal_parameter" {
                    return None;
                }
                let name = self.field_text(*child, "name")?;
                let type_name = self
                    .field_text(*child, "type")
                    .filter(|name| !is_dynamic_type(name));
                Some(Parameter {
                    name,
                    type_name,
                    required: self.field_child(*child, "default").is_none(),
                    varargs: node
                        .children
                        .iter()
                        .any(|id| self.nodes[*id].kind == "varargs_type"),
                })
            })
            .collect()
    }

    fn resolve_assignments(&mut self) {
        let assignments = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.kind == "assignment_expression")
            .filter_map(|(id, _node)| {
                let left = self.child_field(id, "left")?;
                let right = self.child_field(id, "right")?;
                (self.nodes[left].kind == "identifier").then_some((left, right))
            })
            .collect::<Vec<_>>();
        for (left, right) in assignments {
            let name = self.node_text(left);
            let Some(scope_id) = self.model.node_scopes.get(left).copied() else {
                continue;
            };
            let position = self.nodes[left].range.bytes.start;
            let Some(type_name) = self.infer_type(right) else {
                continue;
            };
            if let Some(symbol_id) = self.lookup_symbol(
                &name,
                scope_id,
                position,
                ReferenceKind::Variable,
                None,
                &[],
            ) {
                if self.model.symbols[symbol_id].type_name.is_none() {
                    self.model.symbols[symbol_id].type_name = Some(type_name);
                }
            }
        }
    }

    fn propagate_initializer_types(&mut self) {
        let mut declarations = Vec::new();
        for (node_id, node) in self.nodes.iter().enumerate() {
            if node.kind == "local_variable_declaration" {
                let names = self.field_children(node_id, "name");
                let values = self.field_children(node_id, "value");
                declarations.extend(names.into_iter().zip(values));
            } else if node.kind == "variable_declarator" {
                let Some(parent_id) = node.parent else {
                    continue;
                };
                if !matches!(
                    self.nodes[parent_id].kind.as_str(),
                    "field_declaration" | "local_variable_declaration"
                ) {
                    continue;
                }
                if self.nodes[parent_id].kind == "local_variable_declaration"
                    && self.field_child(parent_id, "name").is_some()
                {
                    continue;
                }
                if let (Some(name), Some(value)) = (
                    self.field_child(node_id, "name"),
                    self.field_child(node_id, "value"),
                ) {
                    declarations.push((name, value));
                }
            }
        }

        for (name_node, value_node) in declarations {
            let name = self.node_text(name_node);
            let scope_id = self.model.node_scopes[name_node];
            let position = self.nodes[name_node].range.bytes.start;
            let Some(symbol_id) = self.lookup_symbol(
                &name,
                scope_id,
                position,
                ReferenceKind::Variable,
                None,
                &[],
            ) else {
                continue;
            };
            if self.model.symbols[symbol_id].type_name.is_none() {
                if let Some(type_name) = self.infer_type(value_node) {
                    self.model.symbols[symbol_id].type_name = Some(type_name);
                }
            }
        }
    }

    fn collect_references(&mut self) {
        for node_id in 0..self.nodes.len() {
            let node = &self.nodes[node_id];
            let Some(kind) = self.reference_kind(node_id) else {
                continue;
            };
            let name = self.node_text(node_id);
            if name.is_empty() || is_keyword(&name) {
                continue;
            }
            let scope_id = self.model.node_scopes[node_id];
            let argument_count = if kind == ReferenceKind::MethodCall {
                self.call_argument_count(node_id)
            } else {
                None
            };
            let argument_types = if kind == ReferenceKind::MethodCall {
                self.call_argument_types(node_id)
            } else {
                Vec::new()
            };
            let candidates = self.lookup_candidates(
                &name,
                scope_id,
                node.range.bytes.start,
                kind,
                argument_count,
                &argument_types,
            );
            let resolved_symbol = (candidates.len() == 1).then(|| candidates[0]);
            self.model.references.push(Reference {
                name,
                kind,
                range: node.range.clone(),
                scope_id,
                resolved_symbol,
                candidates,
                argument_count,
            });
        }
    }

    fn reference_kind(&self, node_id: usize) -> Option<ReferenceKind> {
        let node = &self.nodes[node_id];
        if node.kind == "type_identifier" {
            return Some(ReferenceKind::Type);
        }
        if node.kind != "identifier" {
            return None;
        }
        let parent_id = node.parent?;
        let parent = &self.nodes[parent_id];
        if node.field_name.as_deref() == Some("name")
            || node.field_name.as_deref() == Some("alias")
            || node.field_name.as_deref() == Some("key")
        {
            return None;
        }
        if matches!(
            parent.kind.as_str(),
            "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "record_declaration"
                | "trait_declaration"
                | "method_declaration"
                | "constructor_declaration"
                | "variable_declarator"
                | "formal_parameter"
                | "closure_parameter"
                | "for_in_statement"
                | "package_declaration"
                | "import_declaration"
                | "annotation_type_declaration"
        ) {
            return None;
        }
        if self.has_ancestor_kind(node_id, &["import_declaration", "package_declaration"]) {
            return None;
        }
        if parent.kind == "field_access" && node.field_name.as_deref() == Some("field") {
            let receiver = self
                .field_child(parent_id, "object")
                .map(|object| self.node_text(object));
            if receiver.as_deref() == Some("this") {
                if parent.field_name.as_deref() == Some("function") {
                    return Some(ReferenceKind::MethodCall);
                }
                return Some(ReferenceKind::Variable);
            }
            return None;
        }
        if parent.kind == "method_invocation" && node.field_name.as_deref() == Some("function") {
            return Some(ReferenceKind::MethodCall);
        }
        Some(ReferenceKind::Variable)
    }

    fn lookup_symbol(
        &self,
        name: &str,
        scope_id: usize,
        position: usize,
        kind: ReferenceKind,
        argument_count: Option<usize>,
        argument_types: &[Option<String>],
    ) -> Option<usize> {
        let candidates = self.lookup_candidates(
            name,
            scope_id,
            position,
            kind,
            argument_count,
            argument_types,
        );
        (candidates.len() == 1).then_some(candidates[0])
    }

    fn lookup_candidates(
        &self,
        name: &str,
        mut scope_id: usize,
        position: usize,
        kind: ReferenceKind,
        argument_count: Option<usize>,
        argument_types: &[Option<String>],
    ) -> Vec<usize> {
        loop {
            let scope = &self.model.scopes[scope_id];
            let mut candidates = scope
                .symbols
                .iter()
                .copied()
                .filter(|id| {
                    let symbol = &self.model.symbols[*id];
                    symbol.name == name
                        && match kind {
                            ReferenceKind::Type => {
                                matches!(symbol.kind, SymbolKind::Class | SymbolKind::Import)
                            }
                            ReferenceKind::MethodCall => symbol.kind.is_callable(),
                            ReferenceKind::Variable => matches!(
                                symbol.kind,
                                SymbolKind::Local
                                    | SymbolKind::Parameter
                                    | SymbolKind::Field
                                    | SymbolKind::Property
                            ),
                        }
                        && (!matches!(symbol.kind, SymbolKind::Local | SymbolKind::Parameter)
                            || symbol.range.bytes.start <= position)
                })
                .collect::<Vec<_>>();
            if !candidates.is_empty() {
                if kind == ReferenceKind::MethodCall {
                    if let Some(count) = argument_count {
                        let matching = candidates
                            .iter()
                            .copied()
                            .filter(|id| {
                                accepts_arguments(&self.model.symbols[*id], count, argument_types)
                            })
                            .collect::<Vec<_>>();
                        candidates = matching;
                    }
                }
                if kind == ReferenceKind::Variable {
                    candidates.sort_by_key(|id| {
                        std::cmp::Reverse(self.model.symbols[*id].range.bytes.start)
                    });
                    return candidates.into_iter().take(1).collect();
                }
                return candidates;
            }
            let Some(parent) = scope.parent else {
                break;
            };
            scope_id = parent;
        }
        Vec::new()
    }

    fn call_node(&self, function_node: usize) -> Option<usize> {
        let parent_id = self.nodes[function_node].parent?;
        if self.nodes[parent_id].kind == "method_invocation"
            && self.nodes[function_node].field_name.as_deref() == Some("function")
        {
            return Some(parent_id);
        }
        if self.nodes[parent_id].kind == "field_access"
            && self.nodes[parent_id].field_name.as_deref() == Some("function")
        {
            let invocation_id = self.nodes[parent_id].parent?;
            if self.nodes[invocation_id].kind == "method_invocation" {
                return Some(invocation_id);
            }
        }
        None
    }

    fn call_argument_count(&self, function_node: usize) -> Option<usize> {
        let invocation_id = self.call_node(function_node)?;
        let arguments = self.child_field(invocation_id, "arguments")?;
        Some(
            self.nodes[arguments]
                .children
                .iter()
                .filter(|id| self.nodes[**id].named)
                .count(),
        )
    }

    fn call_argument_types(&self, function_node: usize) -> Vec<Option<String>> {
        let Some(invocation_id) = self.call_node(function_node) else {
            return Vec::new();
        };
        let Some(arguments) = self.child_field(invocation_id, "arguments") else {
            return Vec::new();
        };
        self.nodes[arguments]
            .children
            .iter()
            .filter(|id| self.nodes[**id].named)
            .map(|id| self.infer_type(*id))
            .collect()
    }

    fn infer_type(&self, node_id: usize) -> Option<String> {
        let node = &self.nodes[node_id];
        match node.kind.as_str() {
            "string_literal" => Some("String".into()),
            "boolean_literal" => Some("boolean".into()),
            "number_literal" => {
                let literal = self.node_text(node_id);
                Some(
                    if literal.contains('.') {
                        "BigDecimal"
                    } else if literal.ends_with('l') || literal.ends_with('L') {
                        "Long"
                    } else {
                        "Integer"
                    }
                    .into(),
                )
            }
            "list_literal" => Some("List".into()),
            "map_literal" => Some("Map".into()),
            "closure" => Some("Closure".into()),
            "object_creation_expression" | "array_creation_expression" | "cast_expression" => self
                .field_text(node_id, "type")
                .filter(|name| !is_dynamic_type(name)),
            "method_invocation" => {
                let function = self.field_child(node_id, "function")?;
                let function_name_node = if self.nodes[function].kind == "identifier" {
                    function
                } else if self.nodes[function].kind == "field_access" {
                    let receiver = self
                        .field_child(function, "object")
                        .map(|object| self.node_text(object));
                    if receiver.as_deref() != Some("this") {
                        return None;
                    }
                    self.field_child(function, "field")?
                } else {
                    return None;
                };
                let name = self.node_text(function_name_node);
                if let Some(reference) = self.model.references.iter().find(|reference| {
                    reference.kind == ReferenceKind::MethodCall
                        && reference.range.bytes == self.nodes[function_name_node].range.bytes
                }) {
                    if let Some(symbol_id) = reference.resolved_symbol {
                        return self.model.symbols[symbol_id].type_name.clone();
                    }
                }
                let scope_id = self.model.node_scopes[node_id];
                let argument_count = self.call_argument_count(function_name_node);
                let argument_types = self.call_argument_types(function_name_node);
                let candidates = self.lookup_candidates(
                    &name,
                    scope_id,
                    node.range.bytes.start,
                    ReferenceKind::MethodCall,
                    argument_count,
                    &argument_types,
                );
                if candidates.len() == 1 {
                    self.model.symbols[candidates[0]].type_name.clone()
                } else {
                    None
                }
            }
            "parenthesized_expression" => node
                .children
                .iter()
                .find_map(|child| self.infer_type(*child)),
            "identifier" => {
                let name = self.node_text(node_id);
                let scope_id = self.model.node_scopes.get(node_id).copied()?;
                let position = node.range.bytes.start;
                self.lookup_symbol(
                    &name,
                    scope_id,
                    position,
                    ReferenceKind::Variable,
                    None,
                    &[],
                )
                .and_then(|id| self.model.symbols[id].type_name.clone())
            }
            _ => None,
        }
    }

    fn field_child(&self, node_id: usize, field: &str) -> Option<usize> {
        self.nodes[node_id]
            .children
            .iter()
            .copied()
            .find(|child| self.nodes[*child].field_name.as_deref() == Some(field))
    }

    fn child_field(&self, node_id: usize, field: &str) -> Option<usize> {
        self.field_child(node_id, field)
    }

    fn field_text(&self, node_id: usize, field: &str) -> Option<String> {
        self.field_child(node_id, field)
            .map(|child| self.node_text(child))
    }

    fn field_children(&self, node_id: usize, field: &str) -> Vec<usize> {
        self.nodes[node_id]
            .children
            .iter()
            .copied()
            .filter(|child| self.nodes[*child].field_name.as_deref() == Some(field))
            .collect()
    }

    fn node_text(&self, node_id: usize) -> String {
        self.source
            .get(self.nodes[node_id].range.bytes.clone())
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    fn has_ancestor_kind(&self, node_id: usize, kinds: &[&str]) -> bool {
        let mut parent = self.nodes[node_id].parent;
        while let Some(id) = parent {
            if kinds.contains(&self.nodes[id].kind.as_str()) {
                return true;
            }
            parent = self.nodes[id].parent;
        }
        false
    }
}

fn is_class_declaration(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "trait_declaration"
            | "annotation_type_declaration"
    )
}

fn is_dynamic_type(name: &str) -> bool {
    matches!(name.trim(), "def" | "var" | "dynamic")
}

fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "this"
            | "super"
            | "new"
            | "return"
            | "throw"
            | "true"
            | "false"
            | "null"
            | "instanceof"
            | "in"
            | "as"
            | "def"
            | "class"
            | "interface"
            | "trait"
            | "enum"
            | "package"
            | "import"
            | "void"
            | "static"
            | "final"
    )
}

fn accepts_arguments(symbol: &Symbol, count: usize, argument_types: &[Option<String>]) -> bool {
    let required = symbol
        .parameters
        .iter()
        .filter(|parameter| parameter.required && !parameter.varargs)
        .count();
    let has_varargs = symbol.parameters.iter().any(|parameter| parameter.varargs);
    if count < required || (!has_varargs && count > symbol.parameters.len()) {
        return false;
    }
    symbol
        .parameters
        .iter()
        .take(count)
        .enumerate()
        .all(|(index, parameter)| {
            let Some(argument_type) = argument_types.get(index).and_then(Option::as_deref) else {
                return true;
            };
            let Some(parameter_type) = parameter.type_name.as_deref() else {
                return true;
            };
            types_compatible(argument_type, parameter_type)
        })
}

fn types_compatible(actual: &str, expected: &str) -> bool {
    let actual = normalize_type_name(actual.trim());
    let expected = normalize_type_name(expected.trim());
    actual == expected || expected == "Object" || expected == "def"
}

fn normalize_type_name(name: &str) -> &str {
    match name.rsplit('.').next().unwrap_or(name) {
        "String" => "String",
        "Integer" | "int" => "Integer",
        "Boolean" | "boolean" => "Boolean",
        "Long" | "long" => "Long",
        "Double" | "double" => "Double",
        "Float" | "float" => "Float",
        "Short" | "short" => "Short",
        "Byte" | "byte" => "Byte",
        "Character" | "char" => "Character",
        other => other,
    }
}

fn format_signature(
    name: &str,
    return_type: Option<&str>,
    parameters: &[Parameter],
    constructor: bool,
) -> String {
    let parameters = parameters
        .iter()
        .map(|parameter| {
            let type_name = parameter.type_name.as_deref().unwrap_or("def");
            let suffix = if parameter.varargs {
                "..."
            } else if !parameter.required {
                " = …"
            } else {
                ""
            };
            format!("{type_name} {}{suffix}", parameter.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    if constructor {
        format!("{name}({parameters})")
    } else if let Some(return_type) = return_type {
        format!("{return_type} {name}({parameters})")
    } else {
        format!("{name}({parameters})")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexedSymbol {
    pub uri: String,
    pub symbol: Symbol,
}

#[derive(Default)]
pub struct WorkspaceIndex {
    documents: HashMap<String, SemanticModel>,
    classes_by_name: HashMap<String, Vec<IndexedSymbol>>,
    classes_by_qualified_name: HashMap<String, Vec<IndexedSymbol>>,
    class_entries_by_uri: HashMap<String, Vec<IndexedSymbol>>,
}

impl WorkspaceIndex {
    pub fn from_documents<I>(documents: I) -> Self
    where
        I: IntoIterator<Item = (String, SemanticModel)>,
    {
        let mut index = Self {
            documents: documents.into_iter().collect(),
            classes_by_name: HashMap::new(),
            classes_by_qualified_name: HashMap::new(),
            class_entries_by_uri: HashMap::new(),
        };
        index.rebuild_class_index();
        index
    }

    pub fn update(&mut self, uri: impl Into<String>, model: SemanticModel) {
        let uri = uri.into();
        self.remove_class_entries(&uri);
        self.add_class_entries(&uri, &model);
        self.documents.insert(uri, model);
    }

    pub fn update_source(
        &mut self,
        uri: impl Into<String>,
        source: &str,
        encoding: PositionEncoding,
    ) -> Result<(), String> {
        let document = GroovyDocument::new(source, encoding)?;
        self.update(uri, SemanticModel::analyze(&document));
        Ok(())
    }

    pub fn remove(&mut self, uri: &str) {
        self.documents.remove(uri);
        self.remove_class_entries(uri);
    }

    pub fn model(&self, uri: &str) -> Option<&SemanticModel> {
        self.documents.get(uri)
    }

    pub fn document_count(&self) -> usize {
        self.documents.len()
    }

    pub fn find_classes(&self, name: &str) -> Vec<IndexedSymbol> {
        self.classes_by_name.get(name).cloned().unwrap_or_default()
    }

    pub fn find_qualified_class(&self, name: &str) -> Vec<IndexedSymbol> {
        self.classes_by_qualified_name
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    pub fn all_classes(&self) -> Vec<IndexedSymbol> {
        let mut classes = self
            .classes_by_name
            .values()
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        classes.sort_by(|left, right| {
            left.symbol
                .name
                .cmp(&right.symbol.name)
                .then_with(|| left.uri.cmp(&right.uri))
        });
        classes
    }

    fn add_class_entries(&mut self, uri: &str, model: &SemanticModel) {
        let mut document_entries = Vec::new();
        for symbol in &model.symbols {
            if symbol.kind != SymbolKind::Class {
                continue;
            }
            let indexed = IndexedSymbol {
                uri: uri.to_owned(),
                symbol: symbol.clone(),
            };
            self.classes_by_name
                .entry(symbol.name.clone())
                .or_default()
                .push(indexed.clone());
            if let Some(name) = &symbol.qualified_name {
                self.classes_by_qualified_name
                    .entry(name.clone())
                    .or_default()
                    .push(indexed.clone());
            }
            document_entries.push(indexed);
        }
        self.class_entries_by_uri
            .insert(uri.to_owned(), document_entries);
    }

    fn remove_class_entries(&mut self, uri: &str) {
        let Some(entries) = self.class_entries_by_uri.remove(uri) else {
            return;
        };
        for entry in entries {
            let name = entry.symbol.name;
            let name_is_empty = self.classes_by_name.get_mut(&name).is_some_and(|bucket| {
                bucket.retain(|candidate| candidate.uri != uri);
                bucket.is_empty()
            });
            if name_is_empty {
                self.classes_by_name.remove(&name);
            }
            if let Some(qualified_name) = entry.symbol.qualified_name {
                let qualified_name_is_empty = self
                    .classes_by_qualified_name
                    .get_mut(&qualified_name)
                    .is_some_and(|bucket| {
                        bucket.retain(|candidate| candidate.uri != uri);
                        bucket.is_empty()
                    });
                if qualified_name_is_empty {
                    self.classes_by_qualified_name.remove(&qualified_name);
                }
            }
        }
    }

    fn rebuild_class_index(&mut self) {
        self.classes_by_name.clear();
        self.classes_by_qualified_name.clear();
        self.class_entries_by_uri.clear();
        let documents = self
            .documents
            .iter()
            .map(|(uri, model)| (uri.clone(), model.clone()))
            .collect::<Vec<_>>();
        for (uri, model) in documents {
            self.add_class_entries(&uri, &model);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(source: &str) -> SemanticModel {
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        SemanticModel::analyze(&document)
    }

    fn symbols<'a>(model: &'a SemanticModel, name: &str) -> Vec<&'a Symbol> {
        model
            .symbols
            .iter()
            .filter(|symbol| symbol.name == name)
            .collect()
    }

    struct FixtureTypeProvider(Vec<ExternalType>);

    impl TypeProvider for FixtureTypeProvider {
        fn find_type(&self, name: &str) -> Vec<ExternalType> {
            self.0
                .iter()
                .filter(|ty| ty.qualified_name == name || ty.qualified_name.rsplit('.').next() == Some(name))
                .cloned()
                .collect()
        }
    }

    fn external_method(name: &str, declaring_type: &str, signature: &str, is_static: bool) -> ExternalMember {
        ExternalMember {
            name: name.into(),
            kind: SymbolKind::Method,
            declaring_type: declaring_type.into(),
            type_name: Some("String".into()),
            signature: Some(signature.into()),
            parameters: Vec::new(),
            visibility: MemberVisibility::Public,
            is_static,
        }
    }

    #[test]
    fn external_type_provider_resolves_inherited_members_and_overloads() {
        let provider = FixtureTypeProvider(vec![
            ExternalType {
                qualified_name: "demo.Base".into(),
                kind: SymbolKind::Class,
                super_class: None,
                interfaces: vec!["demo.Named".into()],
                type_parameters: vec!["T".into()],
                members: vec![
                    external_method("send", "demo.Base", "send(String)", false),
                    external_method("send", "demo.Base", "send(Integer)", false),
                    external_method("create", "demo.Base", "create()", true),
                ],
            },
            ExternalType {
                qualified_name: "demo.Named".into(),
                kind: SymbolKind::Class,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![external_method("name", "demo.Named", "name()", false)],
            },
            ExternalType {
                qualified_name: "demo.Service".into(),
                kind: SymbolKind::Class,
                super_class: Some("demo.Base<String>".into()),
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
        ]);

        assert!(matches!(
            resolve_members(&provider, "demo.Service", "send", Some(false)),
            MemberResolution::Resolved(members) if members.len() == 2
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Service", "name", Some(false)),
            MemberResolution::Resolved(members) if members.len() == 1 && members[0].declaring_type == "demo.Named"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Service", "create", Some(true)),
            MemberResolution::Resolved(members) if members.len() == 1
        ));
        assert_eq!(
            resolve_members(&provider, "demo.Service", "create", Some(false)),
            MemberResolution::Unknown
        );
    }

    #[test]
    fn external_type_provider_preserves_ambiguous_types_and_hides_private_members() {
        let duplicate = ExternalType {
            qualified_name: "demo.Service".into(),
            kind: SymbolKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: Vec::new(),
        };
        let ambiguous = FixtureTypeProvider(vec![duplicate.clone(), duplicate]);
        assert_eq!(
            resolve_members(&ambiguous, "demo.Service", "run", None),
            MemberResolution::Ambiguous(Vec::new())
        );

        let private_provider = FixtureTypeProvider(vec![ExternalType {
            qualified_name: "demo.Private".into(),
            kind: SymbolKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: vec![ExternalMember {
                name: "secret".into(),
                kind: SymbolKind::Field,
                declaring_type: "demo.Private".into(),
                type_name: Some("String".into()),
                signature: None,
                parameters: Vec::new(),
                visibility: MemberVisibility::Private,
                is_static: false,
            }],
        }]);
        assert_eq!(
            resolve_members(&private_provider, "demo.Private", "secret", None),
            MemberResolution::Unknown
        );
    }

    #[test]
    fn resolves_method_parameters_and_fields_to_exact_ranges() {
        let source = "package demo\nclass Service {\n  String endpoint\n  private String secret\n  String send(String value) { return value }\n  String endpointValue() { return this.endpoint }\n}\n";
        let model = model(source);
        let field = symbols(&model, "endpoint").into_iter().next().unwrap();
        let parameter = symbols(&model, "value").into_iter().next().unwrap();
        assert_eq!(field.kind, SymbolKind::Property);
        assert_eq!(symbols(&model, "secret")[0].kind, SymbolKind::Field);
        assert_eq!(symbols(&model, "demo")[0].kind, SymbolKind::Package);
        assert_eq!(field.type_name.as_deref(), Some("String"));
        assert_eq!(parameter.kind, SymbolKind::Parameter);
        assert_eq!(&source[parameter.range.bytes.clone()], "value");
        let reference = model
            .references
            .iter()
            .find(|reference| {
                reference.name == "value"
                    && reference.range.bytes.start > parameter.range.bytes.start
            })
            .unwrap();
        assert_eq!(reference.resolved_symbol, Some(parameter.id));
        assert_eq!(&source[reference.range.bytes.clone()], "value");
        let field_reference = model
            .references
            .iter()
            .find(|reference| reference.name == "endpoint")
            .unwrap();
        assert_eq!(field_reference.resolved_symbol, Some(field.id));
    }

    #[test]
    fn nested_blocks_shadow_locals_without_losing_outer_binding() {
        let source = "def run() {\n  def value = 'outer'\n  if (true) { def value = 1; println value }\n  println value\n}\n";
        let model = model(source);
        let declarations = symbols(&model, "value");
        assert_eq!(declarations.len(), 2);
        let references = model
            .references
            .iter()
            .filter(|reference| reference.name == "value")
            .collect::<Vec<_>>();
        assert_eq!(references.len(), 2);
        assert_ne!(references[0].resolved_symbol, references[1].resolved_symbol);
        let resolved = references
            .iter()
            .filter_map(|reference| reference.resolved_symbol)
            .filter_map(|id| model.symbol(id))
            .filter_map(|symbol| symbol.type_name.as_deref())
            .collect::<HashSet<_>>();
        assert!(resolved.contains("Integer"));
        assert!(resolved.contains("String"));
    }

    #[test]
    fn closure_and_method_parameters_have_distinct_lexical_scopes() {
        let source =
            "def outer(String value) { [1].each { item -> println item; println value } }\n";
        let model = model(source);
        assert!(symbols(&model, "value")
            .iter()
            .any(|symbol| symbol.kind == SymbolKind::Parameter));
        assert!(symbols(&model, "item")
            .iter()
            .any(|symbol| symbol.kind == SymbolKind::Parameter));
        let references = model
            .references
            .iter()
            .filter(|reference| reference.name == "item" || reference.name == "value")
            .collect::<Vec<_>>();
        assert_eq!(references.len(), 2);
        assert!(references
            .iter()
            .all(|reference| reference.resolved_symbol.is_some()));
    }

    #[test]
    fn imports_and_nested_classes_have_qualified_names() {
        let source =
            "package demo\nimport java.util.Date as Clock\nclass Outer { class Inner {} }\n";
        let model = model(source);
        assert_eq!(model.package_name.as_deref(), Some("demo"));
        let import = symbols(&model, "Clock").into_iter().next().unwrap();
        assert_eq!(import.kind, SymbolKind::Import);
        assert_eq!(import.type_name.as_deref(), Some("java.util.Date"));
        let inner = symbols(&model, "Inner").into_iter().next().unwrap();
        assert_eq!(inner.qualified_name.as_deref(), Some("demo.Outer.Inner"));
    }

    #[test]
    fn explicit_and_literal_types_are_propagated_but_dynamic_values_stay_unknown() {
        let source = "def name = 'jenkins'\ndef count = 42\ndef service = new Service()\ndef unknown = dynamicCall()\n";
        let model = model(source);
        assert_eq!(
            symbols(&model, "name")[0].type_name.as_deref(),
            Some("String")
        );
        assert_eq!(
            symbols(&model, "count")[0].type_name.as_deref(),
            Some("Integer")
        );
        assert_eq!(
            symbols(&model, "service")[0].type_name.as_deref(),
            Some("Service")
        );
        assert_eq!(symbols(&model, "unknown")[0].type_name, None);
    }

    #[test]
    fn explicit_method_return_signatures_propagate_to_local_values() {
        let model = model(
            "class Factory { Service create() { new Service() } void run() { def service = create() } }\nclass Service {}\n",
        );
        assert_eq!(
            symbols(&model, "service")[0].type_name.as_deref(),
            Some("Service")
        );
    }

    #[test]
    fn assignment_propagates_a_known_type_to_an_untyped_local() {
        let model = model("def value\nvalue = 'assigned'\n");
        assert_eq!(
            symbols(&model, "value")[0].type_name.as_deref(),
            Some("String")
        );
    }

    #[test]
    fn overload_candidates_use_known_argument_types_without_guessing_dynamic_calls() {
        let source = "class Sender {\n void send(String value) {}\n void send(Integer value) {}\n void run() { send('x'); send(dynamicCall()) }\n}\n";
        let model = model(source);
        let calls = model
            .references
            .iter()
            .filter(|reference| {
                reference.kind == ReferenceKind::MethodCall && reference.name == "send"
            })
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        let string_call = calls
            .iter()
            .find(|call| {
                call.resolved_symbol
                    .and_then(|id| model.symbol(id))
                    .is_some_and(|symbol| {
                        symbol.parameters[0].type_name.as_deref() == Some("String")
                    })
            })
            .unwrap();
        assert!(string_call.resolved_symbol.is_some());
        let dynamic_call = calls
            .iter()
            .find(|call| call.candidates.len() == 2)
            .unwrap();
        assert!(dynamic_call.resolved_symbol.is_none());
    }

    #[test]
    fn measures_analysis_on_a_representative_shared_library_workspace() {
        use std::time::Instant;

        let source =
            include_str!("../../../tests/fixtures/groovy-parser-spike/SharedLibrary.groovy");
        let started = Instant::now();
        let mut documents = Vec::new();
        for index in 0..32 {
            let uri = format!("file:///workspace/src/Library{index}.groovy");
            let source = source.replace("Deployment", &format!("Deployment{index}"));
            let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
            documents.push((uri, SemanticModel::analyze(&document)));
        }
        let workspace = WorkspaceIndex::from_documents(documents);
        let elapsed = started.elapsed();
        eprintln!(
            "Groovy semantic analysis: 32 Shared Library files, {} indexed classes, {:?}",
            workspace.all_classes().len(),
            elapsed
        );
        assert_eq!(workspace.document_count(), 32);
        assert_eq!(workspace.all_classes().len(), 32);
    }

    #[test]
    fn workspace_index_replaces_and_removes_changed_documents() {
        let mut index = WorkspaceIndex::default();
        index
            .update_source(
                "file:///workspace/A.groovy",
                "package demo\nclass A {}\n",
                PositionEncoding::Utf16,
            )
            .unwrap();
        assert_eq!(index.find_qualified_class("demo.A").len(), 1);
        index
            .update_source(
                "file:///workspace/A.groovy",
                "package demo\nclass B {}\n",
                PositionEncoding::Utf16,
            )
            .unwrap();
        assert!(index.find_qualified_class("demo.A").is_empty());
        assert_eq!(index.find_qualified_class("demo.B").len(), 1);
        index.remove("file:///workspace/A.groovy");
        assert_eq!(index.document_count(), 0);
        assert!(index.find_classes("B").is_empty());
    }
}
