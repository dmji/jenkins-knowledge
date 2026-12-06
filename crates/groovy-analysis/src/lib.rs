//! Static Groovy symbol and lexical-scope analysis.
//!
//! The model is intentionally conservative: it resolves declarations only when
//! lexical scope and available signatures provide a unique answer. Dynamic
//! dispatch and incomplete syntax remain explicitly unresolved.

use std::collections::{HashMap, HashSet};

use groovy_syntax::{GroovyDocument, PositionEncoding, SyntaxNode, SyntaxRange};

pub mod gdk;
pub mod java_classpath;
pub mod knowledge_package;
pub use gdk::{ExtensionMethod, GdkIndex, GroovyVersion};
pub use java_classpath::{index_classpath, ClasspathDiagnostic, JavaClasspathIndex};
pub use knowledge_package::KnowledgePackageIndex;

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

/// Visibility exposed by an external type provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemberVisibility {
    Public,
    Protected,
    Package,
    Private,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalTypeKind {
    Class,
    Interface,
    Trait,
    Enum,
    Record,
    Annotation,
}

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalType {
    pub qualified_name: String,
    pub kind: ExternalTypeKind,
    pub super_class: Option<String>,
    pub interfaces: Vec<String>,
    pub type_parameters: Vec<String>,
    pub members: Vec<ExternalMember>,
}

pub trait TypeProvider {
    fn find_type(&self, name: &str) -> Vec<ExternalType>;

    fn resolve_unqualified(
        &self,
        _name: &str,
        _kind: ReferenceKind,
        _argument_count: Option<usize>,
        _argument_types: &[Option<String>],
    ) -> MemberResolution {
        MemberResolution::Unknown
    }

    fn classify_members(&self, members: Vec<ExternalMember>) -> MemberResolution {
        MemberResolution::Resolved(members)
    }

    /// Instance extension methods supplied by the selected Groovy/GDK semantic source.
    fn extension_methods(&self, _receiver_type: &str) -> Vec<ExternalMember> {
        Vec::new()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MemberResolution {
    Resolved(Vec<ExternalMember>),
    Unknown,
    Ambiguous(Vec<ExternalMember>),
}

pub fn resolve_members(
    provider: &dyn TypeProvider,
    receiver_type: &str,
    member_name: &str,
    static_access: Option<bool>,
) -> MemberResolution {
    use std::collections::{HashSet, VecDeque};

    let (root_name, root_args) = parse_type_reference(receiver_type);
    if root_name.is_empty() || member_name.is_empty() {
        return MemberResolution::Unknown;
    }
    let roots = provider.find_type(&root_name);
    if roots.is_empty() {
        return extension_method_resolution(provider, receiver_type, member_name, static_access);
    }
    if roots.len() != 1 {
        return MemberResolution::Ambiguous(Vec::new());
    }

    // At a given inheritance depth, concrete superclass members take
    // precedence over trait defaults, which take precedence over interfaces.
    let root = roots.into_iter().next().unwrap();
    let mut queue = VecDeque::from([(
        root.clone(),
        type_substitutions(&root, &root_args),
        0usize,
        0u8,
    )]);
    let mut visited = HashSet::new();
    let mut inherited_callables = Vec::new();
    let mut callable_signatures = HashSet::new();
    let mut ambiguous_callables = false;
    let mut ambiguous_parent = false;

    while !queue.is_empty() {
        let depth = queue.front().map(|(_, _, depth, _)| *depth).unwrap_or(0);
        if depth > 64 {
            break;
        }
        let count = queue
            .iter()
            .take_while(|(_, _, candidate_depth, _)| *candidate_depth == depth)
            .count();
        let mut level = Vec::with_capacity(count);
        for _ in 0..count {
            let Some((ty, substitutions, _, precedence)) = queue.pop_front() else {
                continue;
            };
            if visited.insert(format!("{}<{:?}>", ty.qualified_name, substitutions)) {
                level.push((ty, substitutions, precedence));
            }
        }

        for precedence in 0..=2 {
            let mut found = Vec::new();
            for (ty, substitutions, candidate_precedence) in &level {
                if *candidate_precedence != precedence {
                    continue;
                }
                found.extend(
                    ty.members
                        .iter()
                        .filter(|member| {
                            member.name == member_name
                                && member.visibility != MemberVisibility::Private
                                && static_access
                                    .is_none_or(|is_static| member.is_static == is_static)
                        })
                        .cloned()
                        .map(|mut member| {
                            member.type_name = member
                                .type_name
                                .as_deref()
                                .map(|name| substitute_type(name, substitutions));
                            member.parameters = member
                                .parameters
                                .into_iter()
                                .map(|mut parameter| {
                                    parameter.type_name = parameter
                                        .type_name
                                        .as_deref()
                                        .map(|name| substitute_type(name, substitutions));
                                    parameter
                                })
                                .collect();
                            member
                        }),
                );

                if let Some(parent) = &ty.super_class {
                    let (name, arguments) = parse_type_reference(parent);
                    let parents = provider.find_type(&name);
                    if parents.len() > 1 {
                        ambiguous_parent = true;
                    } else if let Some(parent) = parents.into_iter().next() {
                        queue.push_back((
                            parent.clone(),
                            type_substitutions(&parent, &arguments),
                            depth + 1,
                            0,
                        ));
                    }
                }
                for parent in &ty.interfaces {
                    let (name, arguments) = parse_type_reference(parent);
                    let parents = provider.find_type(&name);
                    if parents.len() > 1 {
                        ambiguous_parent = true;
                        continue;
                    }
                    if let Some(parent) = parents.into_iter().next() {
                        let precedence = if parent.kind == ExternalTypeKind::Trait {
                            1
                        } else {
                            2
                        };
                        queue.push_back((
                            parent.clone(),
                            type_substitutions(&parent, &arguments),
                            depth + 1,
                            precedence,
                        ));
                    }
                }
            }

            if found.is_empty() {
                continue;
            }

            let noncallable = found
                .iter()
                .filter(|member| !member.kind.is_callable())
                .collect::<Vec<_>>();
            if !noncallable.is_empty() {
                let owners = found
                    .iter()
                    .map(|member| member.declaring_type.as_str())
                    .collect::<HashSet<_>>();
                if owners.len() > 1 {
                    return MemberResolution::Ambiguous(found);
                }
                found.extend(inherited_callables);
                return MemberResolution::Resolved(found);
            }

            let mut level_signatures = HashSet::new();
            for member in found {
                let signature = member
                    .signature
                    .clone()
                    .unwrap_or_else(|| member.name.clone());
                if callable_signatures.contains(&signature)
                    && !level_signatures.contains(&signature)
                {
                    continue;
                }
                if !level_signatures.insert(signature.clone()) {
                    ambiguous_callables = true;
                    continue;
                }
                if !callable_signatures.insert(signature) {
                    continue;
                }
                inherited_callables.push(member);
            }
        }
    }

    if ambiguous_callables {
        return MemberResolution::Ambiguous(inherited_callables);
    }
    if inherited_callables.is_empty() {
        if ambiguous_parent {
            return MemberResolution::Ambiguous(Vec::new());
        }
        return extension_method_resolution(provider, receiver_type, member_name, static_access);
    }
    provider.classify_members(inherited_callables)
}

fn extension_method_resolution(
    provider: &dyn TypeProvider,
    receiver_type: &str,
    member_name: &str,
    static_access: Option<bool>,
) -> MemberResolution {
    if static_access == Some(true) {
        return MemberResolution::Unknown;
    }
    let members = provider
        .extension_methods(receiver_type)
        .into_iter()
        .filter(|member| member.name == member_name && member.kind == SymbolKind::Method)
        .collect::<Vec<_>>();
    if members.is_empty() {
        MemberResolution::Unknown
    } else {
        provider.classify_members(members)
    }
}

fn parse_type_reference(input: &str) -> (String, Vec<String>) {
    let Some(open) = input.find('<') else {
        return (input.trim().into(), Vec::new());
    };
    let name = input[..open].trim().to_owned();
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = open + 1;
    for (i, ch) in input.char_indices().skip_while(|(i, _)| *i <= open) {
        match ch {
            '<' => depth += 1,
            '>' if depth == 0 => {
                let a = input[start..i].trim();
                if !a.is_empty() {
                    args.push(a.into());
                }
                break;
            }
            '>' => depth -= 1,
            ',' if depth == 0 => {
                args.push(input[start..i].trim().into());
                start = i + 1;
            }
            _ => {}
        }
    }
    (name, args)
}

fn type_substitutions(ty: &ExternalType, args: &[String]) -> HashMap<String, String> {
    ty.type_parameters
        .iter()
        .cloned()
        .zip(args.iter().cloned())
        .collect()
}

fn substitute_type(input: &str, map: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut token = String::new();
    let flush = |out: &mut String, token: &mut String| {
        if !token.is_empty() {
            out.push_str(map.get(token).map(String::as_str).unwrap_or(token));
            token.clear();
        }
    };
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '
    provider: &dyn TypeProvider,
    receiver_type: &str,
    static_access: Option<bool>,
) -> Vec<ExternalMember> {
    use std::collections::VecDeque;
    let (root_name, root_args) = parse_type_reference(receiver_type);
    let roots = provider.find_type(&root_name);
    if roots.is_empty() {
        return if static_access == Some(true) {
            Vec::new()
        } else {
            provider.extension_methods(receiver_type)
        };
    }
    if roots.len() != 1 {
        return Vec::new();
    }
    let root = roots.into_iter().next().unwrap();
    let mut queue = VecDeque::from([(root.clone(), type_substitutions(&root, &root_args))]);
    let mut visited = HashSet::new();
    let mut names = HashSet::new();
    while let Some((ty, substitutions)) = queue.pop_front() {
        if !visited.insert(format!("{}<{:?}>", ty.qualified_name, substitutions)) {
            continue;
        }
        names.extend(
            ty.members
                .iter()
                .filter(|member| {
                    member.visibility != MemberVisibility::Private
                        && static_access.is_none_or(|expected| member.is_static == expected)
                })
                .map(|member| member.name.clone()),
        );
        for parent_ref in ty
            .super_class
            .into_iter()
            .chain(ty.interfaces)
            .map(|name| substitute_type(&name, &substitutions))
        {
            let (name, args) = parse_type_reference(&parent_ref);
            let parents = provider.find_type(&name);
            if parents.len() == 1 {
                let parent = parents.into_iter().next().unwrap();
                queue.push_back((parent.clone(), type_substitutions(&parent, &args)));
            }
        }
        if visited.len() >= 256 {
            break;
        }
    }

    let mut members = names
        .into_iter()
        .flat_map(
            |name| match resolve_members(provider, receiver_type, &name, static_access) {
                MemberResolution::Resolved(members) | MemberResolution::Ambiguous(members) => {
                    members
                }
                MemberResolution::Unknown => Vec::new(),
            },
        )
        .collect::<Vec<_>>();
    members.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.signature.cmp(&right.signature))
    });
    if static_access != Some(true) {
        let declared_names = members
            .iter()
            .map(|member| member.name.clone())
            .collect::<HashSet<_>>();
        members.extend(
            provider
                .extension_methods(receiver_type)
                .into_iter()
                .filter(|member| !declared_names.contains(&member.name)),
        );
    }
    members.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.signature.cmp(&right.signature))
            .then_with(|| left.declaring_type.cmp(&right.declaring_type))
    });
    members.dedup_by(|left, right| {
        left.name == right.name
            && left.kind == right.kind
            && left.signature == right.signature
            && left.declaring_type == right.declaring_type
    });
    members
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
    pub visibility: MemberVisibility,
    pub is_static: bool,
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
    pub receiver_type: Option<String>,
    pub external_resolution: Option<MemberResolution>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportBinding {
    pub name: String,
    pub qualified_name: String,
    pub range: SyntaxRange,
    pub target_range: SyntaxRange,
    pub is_static: bool,
    pub is_wildcard: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassInfo {
    pub symbol_id: usize,
    pub kind: ExternalTypeKind,
    pub super_class: Option<String>,
    pub interfaces: Vec<String>,
    pub type_parameters: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct SemanticModel {
    pub package_name: Option<String>,
    pub scopes: Vec<Scope>,
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
    pub imports: Vec<ImportBinding>,
    pub type_declarations: Vec<ClassInfo>,
    node_scopes: Vec<usize>,
}

impl SemanticModel {
    pub fn analyze(document: &GroovyDocument) -> Self {
        Self::analyze_internal(document, None)
    }

    pub fn analyze_with_provider(document: &GroovyDocument, provider: &dyn TypeProvider) -> Self {
        Self::analyze_internal(document, Some(provider))
    }

    /// Resolve members available at a member-access completion position.
    pub fn external_members_at(
        document: &GroovyDocument,
        provider: &dyn TypeProvider,
        byte_offset: usize,
    ) -> Vec<ExternalMember> {
        let nodes = document.nodes();
        let model = Self::analyze_internal(document, Some(provider));
        let builder = Builder {
            source: document.source(),
            nodes: &nodes,
            type_provider: Some(provider),
            model,
        };
        builder.external_members_at(byte_offset)
    }

    fn analyze_internal(
        document: &GroovyDocument,
        type_provider: Option<&dyn TypeProvider>,
    ) -> Self {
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
            type_provider,
            model: Self {
                package_name: None,
                scopes: vec![root],
                symbols: Vec::new(),
                references: Vec::new(),
                imports: Vec::new(),
                type_declarations: Vec::new(),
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

    pub fn external_definition_at(&self, byte_offset: usize) -> Option<&ExternalMember> {
        let reference = self.reference_at(byte_offset)?;
        match reference.external_resolution.as_ref()? {
            MemberResolution::Resolved(members) if members.len() == 1 => members.first(),
            MemberResolution::Resolved(_)
            | MemberResolution::Ambiguous(_)
            | MemberResolution::Unknown => None,
        }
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
    type_provider: Option<&'a dyn TypeProvider>,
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
                let type_declaration = self.class_info(node_id, symbol_id, &kind);
                self.model.type_declarations.push(type_declaration);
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
    fn class_info(&self, node_id: usize, symbol_id: usize, declaration_kind: &str) -> ClassInfo {
        let kind = match declaration_kind {
            "interface_declaration" => ExternalTypeKind::Interface,
            "trait_declaration" => ExternalTypeKind::Trait,
            "enum_declaration" => ExternalTypeKind::Enum,
            "record_declaration" => ExternalTypeKind::Record,
            "annotation_type_declaration" => ExternalTypeKind::Annotation,
            _ => ExternalTypeKind::Class,
        };
        let mut super_class = None;
        let mut interfaces = Vec::new();
        let mut type_parameters = Vec::new();
        for child in &self.nodes[node_id].children {
            match self.nodes[*child].kind.as_str() {
                "superclass" => {
                    super_class = self.nodes[*child]
                        .children
                        .iter()
                        .find(|id| is_type_node(&self.nodes[**id].kind))
                        .map(|id| self.node_text(*id));
                }
                "super_interfaces" | "extends_interfaces" => {
                    interfaces.extend(
                        self.nodes[*child]
                            .children
                            .iter()
                            .filter(|id| is_type_node(&self.nodes[**id].kind))
                            .map(|id| self.node_text(*id)),
                    );
                }
                "type_parameters" => {
                    type_parameters.extend(
                        self.nodes[*child]
                            .children
                            .iter()
                            .filter(|id| self.nodes[**id].kind == "type_parameter")
                            .filter_map(|id| {
                                self.field_child(*id, "name")
                                    .map(|name| self.node_text(name))
                            }),
                    );
                }
                _ => {}
            }
        }
        ClassInfo {
            symbol_id,
            kind,
            super_class,
            interfaces,
            type_parameters,
        }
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
        let modifiers = self
            .source
            .get(
                self.nodes[declaration_node].range.bytes.start
                    ..self.nodes[name_node].range.bytes.start,
            )
            .unwrap_or_default()
            .split(|character: char| !character.is_ascii_alphanumeric())
            .filter(|modifier| !modifier.is_empty())
            .collect::<HashSet<_>>();
        let visibility = if modifiers.contains("private") {
            MemberVisibility::Private
        } else if modifiers.contains("protected") {
            MemberVisibility::Protected
        } else {
            MemberVisibility::Public
        };
        let is_static = modifiers.contains("static");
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
            visibility,
            is_static,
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
        let declaration_node = if parent_kind == "field_declaration" {
            parent.unwrap_or(node_id)
        } else {
            node_id
        };
        self.add_symbol(
            declaration_node,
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
        let Some(qualified_name_node) = self.field_child(node_id, "name") else {
            return;
        };
        let Some(target_name_node) = self.nodes[qualified_name_node]
            .children
            .iter()
            .rev()
            .copied()
            .find(|child| self.nodes[*child].kind == "identifier")
        else {
            return;
        };
        let alias = self
            .field_text(node_id, "alias")
            .or_else(|| qualified_name.rsplit('.').next().map(str::to_owned))
            .unwrap_or_default();
        let name_node = self
            .field_child(node_id, "alias")
            .unwrap_or(target_name_node);
        let declaration_text = self
            .source
            .get(self.nodes[node_id].range.bytes.clone())
            .unwrap_or_default();
        let is_static = declaration_text.contains("import static");
        self.model.imports.push(ImportBinding {
            name: alias.clone(),
            qualified_name: qualified_name.clone(),
            range: self.nodes[name_node].range.clone(),
            target_range: self.nodes[target_name_node].range.clone(),
            is_static,
            is_wildcard: is_static && declaration_text.contains(".*"),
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
            let constructor = if kind == ReferenceKind::Type {
                self.resolve_constructor(node_id, &name)
            } else {
                None
            };
            let receiver_node = self.member_receiver(node_id);
            let (receiver_type, external_resolution) = if let Some((type_name, resolution)) =
                constructor
            {
                (Some(type_name), Some(resolution))
            } else {
                let receiver_type = receiver_node.and_then(|receiver| self.infer_type(receiver));
                let resolution = match (self.type_provider, receiver_node, receiver_type.as_deref())
                {
                    (Some(provider), Some(receiver), Some(receiver_type)) => {
                        let static_access = Some(self.is_type_expression(receiver));
                        let resolution = if kind == ReferenceKind::Variable {
                            resolve_property_access(
                                provider,
                                receiver_type,
                                &name,
                                static_access,
                                self.is_write_access(node_id),
                            )
                        } else {
                            resolve_members(provider, receiver_type, &name, static_access)
                        };
                        Some(if kind == ReferenceKind::MethodCall {
                            filter_external_call(resolution, argument_count, &argument_types)
                        } else {
                            resolution
                        })
                    }
                    (Some(provider), None, _) => {
                        let imported = self.resolve_static_import(
                            provider,
                            &name,
                            kind,
                            argument_count,
                            &argument_types,
                        );
                        Some(if matches!(imported, MemberResolution::Unknown) {
                            provider.resolve_unqualified(
                                &name,
                                kind,
                                argument_count,
                                &argument_types,
                            )
                        } else {
                            imported
                        })
                    }
                    _ => None,
                };
                (receiver_type, resolution)
            };
            let explicit_this = receiver_node
                .map(|receiver| self.node_text(receiver) == "this")
                .unwrap_or(false);
            let candidates = if receiver_node.is_some() && !explicit_this {
                Vec::new()
            } else {
                self.lookup_candidates(
                    &name,
                    scope_id,
                    node.range.bytes.start,
                    kind,
                    argument_count,
                    &argument_types,
                )
            };
            let resolved_symbol = (candidates.len() == 1).then(|| candidates[0]);
            let external_resolution = if candidates.is_empty() {
                external_resolution
            } else {
                None
            };
            self.model.references.push(Reference {
                name,
                kind,
                range: node.range.clone(),
                scope_id,
                resolved_symbol,
                candidates,
                argument_count,
                receiver_type,
                external_resolution,
            });
        }
    }

    fn resolve_static_import(
        &self,
        provider: &dyn TypeProvider,
        name: &str,
        kind: ReferenceKind,
        argument_count: Option<usize>,
        argument_types: &[Option<String>],
    ) -> MemberResolution {
        let eligible_kind = |member: &ExternalMember| match kind {
            ReferenceKind::MethodCall => member.kind == SymbolKind::Method,
            ReferenceKind::Variable => {
                matches!(member.kind, SymbolKind::Field | SymbolKind::Property)
            }
            ReferenceKind::Type => false,
        };
        let collect = |wildcard: bool| {
            self.model
                .imports
                .iter()
                .filter(|binding| binding.is_static && binding.is_wildcard == wildcard)
                .filter(|binding| wildcard || binding.name == name)
                .flat_map(|binding| {
                    let (owner, imported_name) = if wildcard {
                        (binding.qualified_name.as_str(), "")
                    } else {
                        let Some((owner, member)) = binding.qualified_name.rsplit_once('.') else {
                            return Vec::new();
                        };
                        (owner, member)
                    };
                    provider
                        .find_type(owner)
                        .into_iter()
                        .flat_map(|ty| {
                            ty.members
                                .into_iter()
                                .filter(|member| {
                                    member.is_static
                                        && member.visibility != MemberVisibility::Private
                                        && eligible_kind(member)
                                        && (if wildcard {
                                            member.name == name
                                        } else {
                                            member.name == imported_name
                                        })
                                })
                                .collect::<Vec<_>>()
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let has_explicit = self
            .model
            .imports
            .iter()
            .any(|binding| binding.is_static && !binding.is_wildcard && binding.name == name);
        let explicit = collect(false);
        let used_wildcard = !has_explicit;
        let mut members = if used_wildcard {
            collect(true)
        } else {
            explicit
        };
        if members.is_empty() {
            return MemberResolution::Unknown;
        }
        members.sort_by(|left, right| {
            left.declaring_type
                .cmp(&right.declaring_type)
                .then_with(|| left.signature.cmp(&right.signature))
        });
        members.dedup_by(|left, right| {
            left.declaring_type == right.declaring_type
                && left.name == right.name
                && left.signature == right.signature
        });
        let wildcard_owners = members
            .iter()
            .map(|member| member.declaring_type.as_str())
            .collect::<HashSet<_>>();
        let resolution = if used_wildcard && wildcard_owners.len() > 1 {
            MemberResolution::Ambiguous(members)
        } else {
            provider.classify_members(members)
        };
        if kind == ReferenceKind::MethodCall {
            filter_external_call(resolution, argument_count, argument_types)
        } else {
            resolution
        }
    }

    fn external_members_at(&self, byte_offset: usize) -> Vec<ExternalMember> {
        let Some(node_id) = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                node.kind == "field_access"
                    && node.range.bytes.start <= byte_offset
                    && byte_offset <= node.range.bytes.end
            })
            .min_by_key(|(_, node)| node.range.bytes.end - node.range.bytes.start)
            .map(|(id, _)| id)
        else {
            return Vec::new();
        };
        let Some(receiver) = self.field_child(node_id, "object") else {
            return Vec::new();
        };
        let Some(receiver_type) = self.infer_type(receiver) else {
            return Vec::new();
        };
        let prefix = self
            .field_child(node_id, "field")
            .map(|field| self.node_text(field))
            .unwrap_or_default();
        let provider = self.type_provider.unwrap();
        members_of_type(
            provider,
            &receiver_type,
            Some(self.is_type_expression(receiver)),
        )
        .into_iter()
        .filter(|member| member.name.starts_with(&prefix))
        .collect()
    }

    fn is_write_access(&self, node_id: usize) -> bool {
        let Some(field_access) = self.nodes[node_id].parent else {
            return false;
        };
        let Some(assignment) = self.nodes[field_access].parent else {
            return false;
        };
        self.nodes[assignment].kind == "assignment_expression"
            && self.nodes[field_access].field_name.as_deref() == Some("left")
    }

    fn resolve_constructor(
        &self,
        node_id: usize,
        type_name: &str,
    ) -> Option<(String, MemberResolution)> {
        let parent = self.nodes[node_id].parent?;
        if self.nodes[parent].kind != "object_creation_expression"
            || self.nodes[node_id].field_name.as_deref() != Some("type")
        {
            return None;
        }
        let provider = self.type_provider?;
        let types = provider.find_type(type_name);
        if types.len() != 1 {
            return Some((
                type_name.to_owned(),
                MemberResolution::Ambiguous(Vec::new()),
            ));
        }
        let ty = types.into_iter().next().unwrap();
        let simple_name = ty
            .qualified_name
            .rsplit('.')
            .next()
            .unwrap_or(&ty.qualified_name);
        let constructors = ty
            .members
            .into_iter()
            .filter(|member| member.kind == SymbolKind::Constructor && member.name == simple_name)
            .collect::<Vec<_>>();
        let arguments = self.field_child(parent, "arguments");
        let argument_count = arguments
            .map(|arguments| {
                self.nodes[arguments]
                    .children
                    .iter()
                    .filter(|child| self.nodes[**child].named)
                    .count()
            })
            .unwrap_or(0);
        let argument_types = arguments
            .map(|arguments| {
                self.nodes[arguments]
                    .children
                    .iter()
                    .filter(|child| self.nodes[**child].named)
                    .map(|child| self.infer_type(*child))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let resolution = filter_external_call(
            provider.classify_members(constructors),
            Some(argument_count),
            &argument_types,
        );
        Some((ty.qualified_name, resolution))
    }

    fn member_receiver(&self, node_id: usize) -> Option<usize> {
        let node = &self.nodes[node_id];
        if node.kind != "identifier" || node.field_name.as_deref() != Some("field") {
            return None;
        }
        let parent = node.parent?;
        (self.nodes[parent].kind == "field_access")
            .then(|| self.field_child(parent, "object"))
            .flatten()
    }

    fn is_type_expression(&self, node_id: usize) -> bool {
        if self.nodes[node_id].kind != "identifier" {
            return false;
        }
        let name = self.node_text(node_id);
        let scope_id = self.model.node_scopes[node_id];
        let position = self.nodes[node_id].range.bytes.start;
        if !self
            .lookup_candidates(&name, scope_id, position, ReferenceKind::Type, None, &[])
            .is_empty()
        {
            return true;
        }
        self.type_provider
            .is_some_and(|provider| provider.find_type(&name).len() == 1)
    }

    fn enclosing_class_type(&self, node_id: usize) -> Option<String> {
        let mut scope_id = *self.model.node_scopes.get(node_id)?;
        loop {
            let scope = self.model.scopes.get(scope_id)?;
            if scope.kind == ScopeKind::Class {
                let symbol_id = scope.owner_symbol?;
                return self.model.symbols.get(symbol_id)?.qualified_name.clone();
            }
            scope_id = scope.parent?;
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
            let receiver = self.field_child(parent_id, "object");
            let is_this = receiver.map(|object| self.node_text(object)).as_deref() == Some("this");
            if is_this || self.type_provider.is_some() {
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
        if candidates.len() == 1 {
            Some(candidates[0])
        } else {
            None
        }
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
            _ if self.node_text(node_id) == "this" => self.enclosing_class_type(node_id),
            _ if self.node_text(node_id) == "super" => {
                let class_name = self.enclosing_class_type(node_id)?;
                let provider = self.type_provider?;
                let types = provider.find_type(&class_name);
                (types.len() == 1)
                    .then(|| types[0].super_class.clone())
                    .flatten()
            }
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
            "field_access" => {
                let receiver = self.field_child(node_id, "object")?;
                let field = self.field_child(node_id, "field")?;
                let name = self.node_text(field);
                if self.node_text(receiver) == "this" {
                    let scope_id = self.model.node_scopes[node_id];
                    if let Some(type_name) = self
                        .lookup_symbol(
                            &name,
                            scope_id,
                            node.range.bytes.start,
                            ReferenceKind::Variable,
                            None,
                            &[],
                        )
                        .and_then(|id| self.model.symbols[id].type_name.clone())
                    {
                        return Some(type_name);
                    }
                    let receiver_type = self.enclosing_class_type(node_id)?;
                    let provider = self.type_provider?;
                    return member_result_type(resolve_property_access(
                        provider,
                        &receiver_type,
                        &name,
                        Some(false),
                        false,
                    ));
                }
                let receiver_type = self.infer_type(receiver)?;
                let provider = self.type_provider?;
                let static_access = Some(self.is_type_expression(receiver));
                member_result_type(resolve_property_access(
                    provider,
                    &receiver_type,
                    &name,
                    static_access,
                    false,
                ))
            }
            "method_invocation" => {
                let function = self.field_child(node_id, "function")?;
                let (function_name_node, external_receiver) =
                    if self.nodes[function].kind == "field_access" {
                        let receiver = self.field_child(function, "object")?;
                        let function_name = self.field_child(function, "field")?;
                        if self.node_text(receiver) == "this" && self.type_provider.is_none() {
                            (function_name, None)
                        } else {
                            (function_name, Some(receiver))
                        }
                    } else if self.nodes[function].kind == "identifier" {
                        (function, None)
                    } else {
                        return None;
                    };
                if let Some(receiver) = external_receiver {
                    let receiver_type = self.infer_type(receiver)?;
                    let provider = self.type_provider?;
                    let name = self.node_text(function_name_node);
                    let resolution = resolve_members(
                        provider,
                        &receiver_type,
                        &name,
                        Some(self.is_type_expression(receiver)),
                    );
                    return member_result_type(filter_external_call(
                        resolution,
                        self.call_argument_count(function_name_node),
                        &self.call_argument_types(function_name_node),
                    ));
                }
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
                if name == "this" {
                    return self.enclosing_class_type(node_id);
                }
                let scope_id = self.model.node_scopes.get(node_id).copied()?;
                let position = node.range.bytes.start;
                if let Some(type_name) = self
                    .lookup_symbol(
                        &name,
                        scope_id,
                        position,
                        ReferenceKind::Variable,
                        None,
                        &[],
                    )
                    .and_then(|id| self.model.symbols[id].type_name.clone())
                {
                    return Some(type_name);
                }
                self.type_provider.and_then(|provider| {
                    let types = provider.find_type(&name);
                    (types.len() == 1).then(|| types[0].qualified_name.clone())
                })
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

fn resolve_property_access(
    provider: &dyn TypeProvider,
    receiver_type: &str,
    property_name: &str,
    static_access: Option<bool>,
    write: bool,
) -> MemberResolution {
    let suffix = capitalize(property_name);
    let accessor_names = if write {
        vec![format!("set{suffix}"), property_name.to_owned()]
    } else {
        vec![
            format!("get{suffix}"),
            format!("is{suffix}"),
            property_name.to_owned(),
        ]
    };
    for name in accessor_names {
        let resolution = resolve_members(provider, receiver_type, &name, static_access);
        if resolution != MemberResolution::Unknown {
            return resolution;
        }
    }
    MemberResolution::Unknown
}

fn filter_external_call(
    resolution: MemberResolution,
    argument_count: Option<usize>,
    argument_types: &[Option<String>],
) -> MemberResolution {
    let Some(argument_count) = argument_count else {
        return resolution;
    };
    let ambiguous = matches!(&resolution, MemberResolution::Ambiguous(_));
    match resolution {
        MemberResolution::Resolved(members) | MemberResolution::Ambiguous(members) => {
            let candidates = members
                .into_iter()
                .filter(|member| {
                    member.kind.is_callable()
                        && accepts_external_arguments(member, argument_count, argument_types)
                })
                .collect::<Vec<_>>();
            if candidates.is_empty() {
                MemberResolution::Unknown
            } else if ambiguous {
                MemberResolution::Ambiguous(candidates)
            } else {
                MemberResolution::Resolved(candidates)
            }
        }
        MemberResolution::Unknown => MemberResolution::Unknown,
    }
}

fn accepts_external_arguments(
    member: &ExternalMember,
    count: usize,
    argument_types: &[Option<String>],
) -> bool {
    let required = member
        .parameters
        .iter()
        .filter(|parameter| parameter.required && !parameter.varargs)
        .count();
    let has_varargs = member.parameters.iter().any(|parameter| parameter.varargs);
    if count < required || (!has_varargs && count > member.parameters.len()) {
        return false;
    }
    member
        .parameters
        .iter()
        .take(count)
        .enumerate()
        .all(|(index, parameter)| {
            let Some(actual) = argument_types.get(index).and_then(Option::as_deref) else {
                return true;
            };
            let Some(expected) = parameter.type_name.as_deref() else {
                return true;
            };
            types_compatible(actual, expected)
        })
}

fn member_result_type(resolution: MemberResolution) -> Option<String> {
    let members = match resolution {
        MemberResolution::Resolved(members) => members,
        MemberResolution::Unknown | MemberResolution::Ambiguous(_) => return None,
    };
    let value = members
        .iter()
        .find(|member| matches!(member.kind, SymbolKind::Field | SymbolKind::Property))
        .or_else(|| (members.len() == 1).then(|| &members[0]))?;
    value.type_name.clone()
}

fn capitalize(value: &str) -> String {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return String::new();
    };
    first.to_uppercase().collect::<String>() + characters.as_str()
}

fn is_type_node(kind: &str) -> bool {
    matches!(
        kind,
        "type_identifier"
            | "generic_type"
            | "scoped_type_identifier"
            | "array_type"
            | "primitive_type"
            | "nullable_type"
    )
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
    java_classpath: JavaClasspathIndex,
    knowledge_package: Option<KnowledgePackageIndex>,
    gdk_index: GdkIndex,
    documents: HashMap<String, SemanticModel>,
    sources: HashMap<String, (String, PositionEncoding)>,
    classes_by_name: HashMap<String, Vec<IndexedSymbol>>,
    classes_by_qualified_name: HashMap<String, Vec<IndexedSymbol>>,
    class_entries_by_uri: HashMap<String, Vec<IndexedSymbol>>,
}

impl WorkspaceIndex {
    pub fn set_java_classpath(&mut self, index: JavaClasspathIndex) {
        self.java_classpath = index;
    }

    pub fn java_classpath(&self) -> &JavaClasspathIndex {
        &self.java_classpath
    }

    pub fn set_knowledge_package(&mut self, index: KnowledgePackageIndex) {
        self.knowledge_package = Some(index);
    }

    pub fn knowledge_package(&self) -> Option<&KnowledgePackageIndex> {
        self.knowledge_package.as_ref()
    }

    pub fn clear_knowledge_package(&mut self) {
        self.knowledge_package = None;
    }

    pub fn set_groovy_version(&mut self, version: GroovyVersion) {
        self.gdk_index.set_version(version);
    }

    pub fn materialize_gdk_definition_stub(
        &self,
        root: &std::path::Path,
        member: &ExternalMember,
    ) -> Result<Option<(std::path::PathBuf, u32)>, String> {
        self.gdk_index.materialize_definition_stub(root, member)
    }

    pub fn add_extension_method(&mut self, method: ExtensionMethod) {
        self.gdk_index.add_extension_method(method);
    }

    pub fn external_members_at(&self, source: &str, byte_offset: usize) -> Vec<ExternalMember> {
        let Ok(document) = GroovyDocument::new(source, PositionEncoding::Utf16) else {
            return Vec::new();
        };
        SemanticModel::external_members_at(&document, self, byte_offset)
    }

    pub fn from_documents<I>(documents: I) -> Self
    where
        I: IntoIterator<Item = (String, SemanticModel)>,
    {
        let mut index = Self {
            java_classpath: JavaClasspathIndex::default(),
            knowledge_package: None,
            gdk_index: GdkIndex::default(),
            documents: documents.into_iter().collect(),
            sources: HashMap::new(),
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
        let uri = uri.into();
        let previous_types = self.class_names_for_uri(&uri);
        let syntax_model = SemanticModel::analyze(&document);
        let updated_types = Self::class_names(&syntax_model);
        let changed_types = previous_types
            .union(&updated_types)
            .cloned()
            .collect::<HashSet<_>>();
        self.update(uri.clone(), syntax_model);
        let model = SemanticModel::analyze_with_provider(&document, self);
        self.update(uri.clone(), model);
        self.sources
            .insert(uri.clone(), (source.to_owned(), encoding));
        self.reanalyze_dependents(&changed_types, &uri);
        Ok(())
    }

    pub fn remove(&mut self, uri: &str) {
        let changed_types = self.class_names_for_uri(uri);
        self.documents.remove(uri);
        self.sources.remove(uri);
        self.remove_class_entries(uri);
        self.reanalyze_dependents(&changed_types, uri);
    }

    fn class_names(model: &SemanticModel) -> HashSet<String> {
        model
            .symbols
            .iter()
            .filter(|symbol| symbol.kind == SymbolKind::Class)
            .flat_map(|symbol| {
                std::iter::once(symbol.name.clone()).chain(symbol.qualified_name.iter().cloned())
            })
            .collect()
    }

    fn class_names_for_uri(&self, uri: &str) -> HashSet<String> {
        self.documents
            .get(uri)
            .map(Self::class_names)
            .unwrap_or_default()
    }

    fn reanalyze_dependents(&mut self, changed_types: &HashSet<String>, changed_uri: &str) {
        if changed_types.is_empty() {
            return;
        }
        let affected = self
            .documents
            .iter()
            .filter_map(|(uri, model)| {
                if uri == changed_uri {
                    return None;
                }
                let references_changed_type = model.references.iter().any(|reference| {
                    Self::matches_changed_type(&reference.name, changed_types)
                        || reference
                            .receiver_type
                            .as_deref()
                            .is_some_and(|name| Self::matches_changed_type(name, changed_types))
                });
                let imports_changed_type = model.imports.iter().any(|import| {
                    Self::matches_changed_type(&import.qualified_name, changed_types)
                });
                let declarations_changed_type = model.type_declarations.iter().any(|declaration| {
                    declaration
                        .super_class
                        .as_deref()
                        .is_some_and(|name| Self::matches_changed_type(name, changed_types))
                        || declaration
                            .interfaces
                            .iter()
                            .any(|name| Self::matches_changed_type(name, changed_types))
                });
                (references_changed_type || imports_changed_type || declarations_changed_type)
                    .then(|| {
                        self.sources
                            .get(uri)
                            .map(|(source, encoding)| (uri.clone(), source.clone(), *encoding))
                    })
                    .flatten()
            })
            .collect::<Vec<_>>();
        for (uri, source, encoding) in affected {
            if let Ok(document) = GroovyDocument::new(&source, encoding) {
                let model = SemanticModel::analyze_with_provider(&document, self);
                self.update(uri, model);
            }
        }
    }

    fn matches_changed_type(name: &str, changed_types: &HashSet<String>) -> bool {
        changed_types.contains(name)
            || name
                .rsplit('.')
                .next()
                .is_some_and(|simple| changed_types.contains(simple))
            || changed_types
                .iter()
                .any(|changed| changed.ends_with(&format!(".{name}")))
    }

    pub fn model(&self, uri: &str) -> Option<&SemanticModel> {
        self.documents.get(uri)
    }

    pub fn documents(&self) -> impl Iterator<Item = (&str, &SemanticModel)> {
        self.documents
            .iter()
            .map(|(uri, model)| (uri.as_str(), model))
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

fn property_accessor_members(owner: &str, property: &Symbol) -> Vec<ExternalMember> {
    if property.kind != SymbolKind::Property || property.visibility == MemberVisibility::Private {
        return Vec::new();
    }
    let mut characters = property.name.chars();
    let capitalized = characters
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + characters.as_str())
        .unwrap_or_default();
    if capitalized.is_empty() {
        return Vec::new();
    }
    let mut accessors = Vec::new();
    let mut getter_names = vec![format!("get{capitalized}")];
    if matches!(property.type_name.as_deref(), Some("boolean" | "Boolean")) {
        getter_names.push(format!("is{capitalized}"));
    }
    for name in getter_names {
        let signature = format!("{name}()");
        accessors.push(ExternalMember {
            name,
            kind: SymbolKind::Method,
            declaring_type: owner.to_owned(),
            type_name: property.type_name.clone(),
            signature: Some(signature),
            parameters: Vec::new(),
            visibility: property.visibility,
            is_static: property.is_static,
        });
    }
    let name = format!("set{capitalized}");
    let type_name = property.type_name.clone();
    let parameter_type = type_name.clone();
    let signature_type = type_name.as_deref().unwrap_or("def");
    accessors.push(ExternalMember {
        name: name.clone(),
        kind: SymbolKind::Method,
        declaring_type: owner.to_owned(),
        type_name: Some("void".into()),
        signature: Some(format!("{name}({signature_type})")),
        parameters: vec![Parameter {
            name: "value".into(),
            type_name: parameter_type,
            required: true,
            varargs: false,
        }],
        visibility: property.visibility,
        is_static: property.is_static,
    });
    accessors
}

impl TypeProvider for WorkspaceIndex {
    fn extension_methods(&self, receiver_type: &str) -> Vec<ExternalMember> {
        use std::collections::VecDeque;
        let (root, args) = parse_type_reference(receiver_type);
        let mut queue = VecDeque::from([(root, args)]);
        let mut visited = HashSet::new();
        let mut receiver_types = Vec::new();
        while let Some((name, type_args)) = queue.pop_front() {
            if name.is_empty() || !visited.insert(format!("{name}<{type_args:?}>")) {
                continue;
            }
            receiver_types.push(if type_args.is_empty() {
                name.clone()
            } else {
                format!("{name}<{}>", type_args.join(","))
            });
            for ty in self.find_type(&name) {
                let substitutions = type_substitutions(&ty, &type_args);
                for parent in ty.super_class.into_iter().chain(ty.interfaces) {
                    let parent = substitute_type(&parent, &substitutions);
                    queue.push_back(parse_type_reference(&parent));
                }
            }
            if visited.len() >= 64 {
                break;
            }
        }
        self.gdk_index.extension_methods(&receiver_types)
    }

    fn find_type(&self, name: &str) -> Vec<ExternalType> {
        let entries = if name.contains('.') {
            self.find_qualified_class(name)
        } else {
            self.find_classes(name)
        };
        let mut types = entries
            .into_iter()
            .filter_map(|entry| {
                let model = self.documents.get(&entry.uri)?;
                let declaration = model
                    .type_declarations
                    .iter()
                    .find(|declaration| declaration.symbol_id == entry.symbol.id)?;
                let qualified_name = entry
                    .symbol
                    .qualified_name
                    .clone()
                    .unwrap_or_else(|| entry.symbol.name.clone());
                let symbols = model
                    .symbols
                    .iter()
                    .filter(|symbol| {
                        symbol.container.as_deref() == Some(qualified_name.as_str())
                            && matches!(
                                symbol.kind,
                                SymbolKind::Field
                                    | SymbolKind::Property
                                    | SymbolKind::Method
                                    | SymbolKind::Constructor
                            )
                    })
                    .collect::<Vec<_>>();
                let mut members = symbols
                    .iter()
                    .map(|symbol| ExternalMember {
                        name: symbol.name.clone(),
                        kind: symbol.kind,
                        declaring_type: qualified_name.clone(),
                        type_name: symbol.type_name.clone(),
                        signature: symbol.signature.clone(),
                        parameters: symbol.parameters.clone(),
                        visibility: symbol.visibility,
                        is_static: symbol.is_static,
                    })
                    .collect::<Vec<_>>();
                for symbol in symbols {
                    for accessor in property_accessor_members(&qualified_name, symbol) {
                        if !members.iter().any(|member| {
                            member.name == accessor.name && member.signature == accessor.signature
                        }) {
                            members.push(accessor);
                        }
                    }
                }
                Some(ExternalType {
                    qualified_name,
                    kind: declaration.kind,
                    super_class: declaration.super_class.clone(),
                    interfaces: declaration.interfaces.clone(),
                    type_parameters: declaration.type_parameters.clone(),
                    members,
                })
            })
            .collect::<Vec<_>>();
        types.extend(self.java_classpath.find_type(name));
        if let Some(knowledge) = &self.knowledge_package {
            types.extend(knowledge.find_type(name));
        }
        types
    }

    fn resolve_unqualified(
        &self,
        name: &str,
        kind: ReferenceKind,
        argument_count: Option<usize>,
        argument_types: &[Option<String>],
    ) -> MemberResolution {
        self.knowledge_package
            .as_ref()
            .map_or(MemberResolution::Unknown, |knowledge| {
                knowledge.resolve_unqualified(name, kind, argument_count, argument_types)
            })
    }

    fn classify_members(&self, members: Vec<ExternalMember>) -> MemberResolution {
        if self.knowledge_package.as_ref().is_some_and(|knowledge| {
            members.iter().any(|member| {
                knowledge
                    .metadata_for_member(member)
                    .is_some_and(|symbol| !knowledge.symbol_is_verified(symbol))
            })
        }) {
            MemberResolution::Ambiguous(members)
        } else {
            MemberResolution::Resolved(members)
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
                .filter(|t| {
                    t.qualified_name == name || t.qualified_name.rsplit('.').next() == Some(name)
                })
                .cloned()
                .collect()
        }
    }
    fn ext_method(name: &str, owner: &str, sig: &str, ty: &str, statik: bool) -> ExternalMember {
        ExternalMember {
            name: name.into(),
            kind: SymbolKind::Method,
            declaring_type: owner.into(),
            type_name: Some(ty.into()),
            signature: Some(sig.into()),
            parameters: Vec::new(),
            visibility: MemberVisibility::Public,
            is_static: statik,
        }
    }
    #[test]
    fn external_type_provider_resolves_inheritance_overloads_generics_and_static_members() {
        let provider = FixtureTypeProvider(vec![
            ExternalType {
                qualified_name: "demo.Base".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.Named".into()],
                type_parameters: vec!["T".into()],
                members: vec![
                    ext_method("send", "demo.Base", "send(String)", "T", false),
                    ext_method("send", "demo.Base", "send(Integer)", "Integer", false),
                    ext_method("create", "demo.Base", "create()", "T", true),
                ],
            },
            ExternalType {
                qualified_name: "demo.Named".into(),
                kind: ExternalTypeKind::Interface,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![ext_method("name", "demo.Named", "name()", "String", false)],
            },
            ExternalType {
                qualified_name: "demo.Service".into(),
                kind: ExternalTypeKind::Class,
                super_class: Some("demo.Base<String>".into()),
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
            ExternalType {
                qualified_name: "demo.Specialized".into(),
                kind: ExternalTypeKind::Class,
                super_class: Some("demo.Base<String>".into()),
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![ext_method(
                    "send",
                    "demo.Specialized",
                    "send(Boolean)",
                    "Boolean",
                    false,
                )],
            },
        ]);
        assert!(
            matches!(resolve_members(&provider,"demo.Service","send",Some(false)),MemberResolution::Resolved(ms) if ms.len()==2&&ms[0].type_name.as_deref()==Some("Integer")&&ms[1].type_name.as_deref()==Some("String"))
        );
        assert!(
            matches!(resolve_members(&provider,"demo.Service","name",Some(false)),MemberResolution::Resolved(ms) if ms.len()==1&&ms[0].declaring_type=="demo.Named")
        );
        assert!(
            matches!(resolve_members(&provider,"demo.Service","create",Some(true)),MemberResolution::Resolved(ms) if ms.len()==1&&ms[0].type_name.as_deref()==Some("String"))
        );
        assert_eq!(
            resolve_members(&provider, "demo.Service", "create", Some(false)),
            MemberResolution::Unknown
        );
        assert!(matches!(
            resolve_members(&provider, "demo.Specialized", "send", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 3
                    && members.iter().any(|member| member.type_name.as_deref() == Some("Boolean"))
                    && members.iter().any(|member| member.type_name.as_deref() == Some("Integer"))
                    && members.iter().any(|member| member.type_name.as_deref() == Some("String"))
        ));
        let completions = members_of_type(&provider, "demo.Service", Some(false));
        assert!(completions.iter().any(|member| member.name == "send"));
        assert!(completions.iter().any(|member| member.name == "name"));
    }
    #[test]
    fn workspace_index_exposes_source_types_and_inherited_members() {
        let base = model(
            "package demo\nclass Base<T> { T value; T getValue() { value }; static String version }",
        );
        let child = model("package demo\nclass Child extends Base<String> {}");
        let index = WorkspaceIndex::from_documents([
            ("file:///Base.groovy".into(), base),
            ("file:///Child.groovy".into(), child),
        ]);

        let child_type = index.find_type("demo.Child");
        assert_eq!(child_type.len(), 1);
        assert_eq!(child_type[0].super_class.as_deref(), Some("Base<String>"));
        assert_eq!(child_type[0].type_parameters.len(), 0);

        assert!(matches!(
            resolve_members(&index, "demo.Child", "getValue", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].type_name.as_deref() == Some("String")
        ));
        assert!(matches!(
            resolve_members(&index, "demo.Child", "version", Some(true)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].type_name.as_deref() == Some("String")
        ));
    }

    #[test]
    fn typed_receiver_chains_resolve_properties_methods_and_definitions() {
        let client = model("package demo\nclass Client { String call(String value) { value } }");
        let service = model("package demo\nclass Service { Client client }");
        let index = WorkspaceIndex::from_documents([
            ("file:///Client.groovy".into(), client),
            ("file:///Service.groovy".into(), service),
        ]);
        let document = GroovyDocument::new(
            "package demo\nclass Consumer { Service service; def run() { def result = service.client.call('x'); return result } }",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let consumer = SemanticModel::analyze_with_provider(&document, &index);

        let client_reference = consumer
            .references
            .iter()
            .find(|reference| reference.name == "client")
            .unwrap();
        assert_eq!(client_reference.receiver_type.as_deref(), Some("Service"));
        assert!(matches!(
            client_reference.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(members))
                if members.len() == 1 && members[0].type_name.as_deref() == Some("Client")
        ));

        let call_reference = consumer
            .references
            .iter()
            .find(|reference| reference.name == "call")
            .unwrap();
        assert_eq!(call_reference.receiver_type.as_deref(), Some("Client"));
        assert!(matches!(
            call_reference.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(members))
                if members.len() == 1 && members[0].type_name.as_deref() == Some("String")
        ));
        assert_eq!(
            consumer
                .external_definition_at(call_reference.range.bytes.start)
                .map(|member| member.name.as_str()),
            Some("call")
        );
        assert_eq!(
            symbols(&consumer, "result")[0].type_name.as_deref(),
            Some("String")
        );
    }

    #[test]
    fn explicit_this_and_super_resolve_inherited_members() {
        let base = model("package demo\nclass Base { String call(String value) { value } }");
        let child = model("package demo\nclass Child extends Base {}");
        let source =
            "package demo\nclass Consumer extends Child { def run() { this.call('x'); super.call('y') } }";
        let consumer = model(source);
        let index = WorkspaceIndex::from_documents([
            ("file:///Base.groovy".into(), base),
            ("file:///Child.groovy".into(), child),
            ("file:///Consumer.groovy".into(), consumer),
        ]);
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        let consumer = SemanticModel::analyze_with_provider(&document, &index);
        let calls = consumer
            .references
            .iter()
            .filter(|reference| reference.name == "call")
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|reference| matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members)) if members.len() == 1
        )));
        assert!(calls.iter().all(|reference| {
            matches!(
                reference.receiver_type.as_deref(),
                Some("demo.Consumer" | "Child" | "demo.Child")
            )
        }));
    }

    #[test]
    fn property_reads_writes_and_constructor_calls_resolve_to_accessors() {
        let client = model(
            "package demo\nclass Client { public String name; Client(String name) { this.name = name }; String getName() { name }; void setName(String name) { this.name = name } }",
        );
        let index = WorkspaceIndex::from_documents([("file:///Client.groovy".into(), client)]);
        let document = GroovyDocument::new(
            "package demo\nclass Consumer { def run() { def bean = new Client('x'); bean.name = 'y'; def value = bean.name; new Client('y'); value } }",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let consumer = SemanticModel::analyze_with_provider(&document, &index);

        let resolved_accessors = consumer
            .references
            .iter()
            .filter(|reference| reference.name == "name")
            .filter_map(|reference| {
                consumer
                    .external_definition_at(reference.range.bytes.start)
                    .map(|member| member.name.as_str())
            })
            .collect::<Vec<_>>();
        assert!(resolved_accessors.contains(&"getName"));
        assert!(resolved_accessors.contains(&"setName"));

        let constructor = consumer
            .references
            .iter()
            .find(|reference| {
                reference.name == "Client"
                    && matches!(
                        reference.external_resolution,
                        Some(MemberResolution::Resolved(_))
                    )
            })
            .unwrap();
        assert_eq!(
            consumer
                .external_definition_at(constructor.range.bytes.start)
                .map(|member| member.kind),
            Some(SymbolKind::Constructor)
        );
    }

    #[test]
    fn external_type_provider_preserves_ambiguity_and_hides_private_members() {
        let ty = ExternalType {
            qualified_name: "demo.Service".into(),
            kind: ExternalTypeKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: Vec::new(),
        };
        assert_eq!(
            resolve_members(
                &FixtureTypeProvider(vec![ty.clone(), ty]),
                "demo.Service",
                "run",
                None
            ),
            MemberResolution::Ambiguous(Vec::new())
        );
        let provider = FixtureTypeProvider(vec![ExternalType {
            qualified_name: "demo.Private".into(),
            kind: ExternalTypeKind::Class,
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
            resolve_members(&provider, "demo.Private", "secret", None),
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
    fn static_import_alias_resolves_a_static_field_from_the_type_provider() {
        let provider = FixtureTypeProvider(vec![ExternalType {
            qualified_name: "demo.Util".into(),
            kind: ExternalTypeKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: vec![ExternalMember {
                name: "answer".into(),
                kind: SymbolKind::Field,
                declaring_type: "demo.Util".into(),
                type_name: Some("Integer".into()),
                signature: None,
                parameters: Vec::new(),
                visibility: MemberVisibility::Public,
                is_static: true,
            }],
        }]);
        let document = GroovyDocument::new(
            "import static demo.Util.answer as response\nclass Demo { def run() { println response } }\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &provider);
        assert!(model.imports.iter().any(|binding| {
            binding.is_static
                && !binding.is_wildcard
                && binding.name == "response"
                && binding.qualified_name == "demo.Util.answer"
        }));
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "response")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members))
                if members.len() == 1 && members[0].declaring_type == "demo.Util"
        ));
    }

    #[test]
    fn static_star_import_resolves_matching_static_members() {
        let provider = FixtureTypeProvider(vec![ExternalType {
            qualified_name: "demo.Util".into(),
            kind: ExternalTypeKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: vec![ExternalMember {
                name: "answer".into(),
                kind: SymbolKind::Field,
                declaring_type: "demo.Util".into(),
                type_name: Some("Integer".into()),
                signature: None,
                parameters: Vec::new(),
                visibility: MemberVisibility::Public,
                is_static: true,
            }],
        }]);
        let document = GroovyDocument::new(
            "import static demo.Util.*\nclass Demo { def run() { println answer } }\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &provider);
        assert!(model
            .imports
            .iter()
            .any(|binding| binding.is_static && binding.is_wildcard));
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "answer")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members)) if members.len() == 1
        ));
    }

    #[test]
    fn colliding_static_star_imports_remain_ambiguous() {
        let member = |owner: &str| ExternalMember {
            name: "answer".into(),
            kind: SymbolKind::Field,
            declaring_type: owner.into(),
            type_name: Some("Integer".into()),
            signature: None,
            parameters: Vec::new(),
            visibility: MemberVisibility::Public,
            is_static: true,
        };
        let provider = FixtureTypeProvider(vec![
            ExternalType {
                qualified_name: "demo.First".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![member("demo.First")],
            },
            ExternalType {
                qualified_name: "demo.Second".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![member("demo.Second")],
            },
        ]);
        let document = GroovyDocument::new(
            "import static demo.First.*\nimport static demo.Second.*\nclass Demo { def run() { println answer } }\n",
            PositionEncoding::Utf16,
        ).unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &provider);
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "answer")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Ambiguous(members)) if members.len() == 2
        ));
    }

    #[test]
    fn gdk_extensions_resolve_for_compatible_receivers_and_completion() {
        let index = WorkspaceIndex::default();
        let document = GroovyDocument::new(
            "def values = []\ndef collected = values.collect { it }\ndef name = 'abc'\ndef reversed = name.reverse()\ndef invalid = name.getText()\n",
            PositionEncoding::Utf16,
        ).unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &index);
        let collect = model
            .references
            .iter()
            .find(|reference| reference.name == "collect")
            .unwrap();
        assert!(matches!(
            &collect.external_resolution,
            Some(MemberResolution::Resolved(members))
                if members
                    .iter()
                    .any(|member| member.declaring_type.ends_with("DefaultGroovyMethods"))
        ));
        let reverse = model
            .references
            .iter()
            .find(|reference| reference.name == "reverse")
            .unwrap();
        assert!(matches!(
            &reverse.external_resolution,
            Some(MemberResolution::Resolved(members)) if members.len() == 1
        ));
        let unsupported = model
            .references
            .iter()
            .find(|reference| reference.name == "getText")
            .unwrap();
        assert!(matches!(
            &unsupported.external_resolution,
            Some(MemberResolution::Unknown)
        ));
        let string_members = members_of_type(&index, "String", Some(false));
        assert!(string_members.iter().any(|member| member.name == "reverse"));
        assert!(!string_members.iter().any(|member| member.name == "findAll"));
    }

    #[test]
    fn gdk_version_can_be_overridden_on_the_workspace_index() {
        let mut index = WorkspaceIndex::default();
        index.set_groovy_version(GroovyVersion::new(2, 3, 11));
        let list_members = members_of_type(&index, "List", Some(false));
        assert!(!list_members.iter().any(|member| member.name == "takeRight"));
        index.set_groovy_version(GroovyVersion::new(2, 4, 21));
        let list_members = members_of_type(&index, "List", Some(false));
        assert!(list_members.iter().any(|member| member.name == "takeRight"));
    }

    #[test]
    fn gdk_file_overloads_resolve_by_argument_count() {
        let index = WorkspaceIndex::default();
        let document = GroovyDocument::new(
            "File file = new File('example.txt')\nfile.getText()\nfile.getText('UTF-8')\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &index);
        let calls = model
            .references
            .iter()
            .filter(|reference| reference.name == "getText")
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().any(|reference| {
            matches!(
                &reference.external_resolution,
                Some(MemberResolution::Resolved(members))
                    if members.len() == 1 && members[0].parameters.is_empty()
            )
        }));
        assert!(calls.iter().any(|reference| {
            matches!(
                &reference.external_resolution,
                Some(MemberResolution::Resolved(members))
                    if members.len() == 1 && members[0].parameters.len() == 1
            )
        }));
    }

    #[test]
    fn gdk_generic_receiver_types_are_substituted_during_semantic_resolution() {
        let index = WorkspaceIndex::default();
        let document = GroovyDocument::new(
            "List<String> names = []\ndef matches = names.findAll { it.startsWith('a') }\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &index);
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "findAll")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members))
                if members.iter().any(|member| member.type_name.as_deref() == Some("java.util.List<String>"))
        ));
    }

    #[test]
    fn workspace_accepts_additional_extension_method_sources() {
        let mut index = WorkspaceIndex::default();
        let member = ext_method(
            "jenkinsHelper",
            "example.JenkinsExtensions",
            "jenkinsHelper()",
            "java.lang.String",
            false,
        );
        index.add_extension_method(ExtensionMethod {
            receiver_type: "java.lang.String".into(),
            member,
            since: GroovyVersion::new(2, 4, 0),
            until: None,
            provenance: "example.JenkinsExtensions".into(),
        });
        let document = GroovyDocument::new(
            "def value = 'x'\ndef result = value.jenkinsHelper()\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &index);
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "jenkinsHelper")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members))
                if members.len() == 1 && members[0].declaring_type == "example.JenkinsExtensions"
        ));
    }

    #[test]
    fn trait_inheritance_precedence_conflicts_and_generic_substitution_are_deterministic() {
        let trait_method = |name: &str, owner: &str, signature: &str, ty: &str| {
            ext_method(name, owner, signature, ty, false)
        };
        let provider = FixtureTypeProvider(vec![
            ExternalType {
                qualified_name: "demo.TraitA".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method("foo", "demo.TraitA", "foo()", "String")],
            },
            ExternalType {
                qualified_name: "demo.TraitB".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method("foo", "demo.TraitB", "foo()", "Integer")],
            },
            ExternalType {
                qualified_name: "demo.ParentTrait".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method(
                    "parent",
                    "demo.ParentTrait",
                    "parent()",
                    "String",
                )],
            },
            ExternalType {
                qualified_name: "demo.ChildTrait".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: vec!["demo.ParentTrait".into()],
                type_parameters: Vec::new(),
                members: vec![trait_method(
                    "child",
                    "demo.ChildTrait",
                    "child()",
                    "String",
                )],
            },
            ExternalType {
                qualified_name: "demo.WorkTrait".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method("work", "demo.WorkTrait", "work()", "Integer")],
            },
            ExternalType {
                qualified_name: "demo.JavaContract".into(),
                kind: ExternalTypeKind::Interface,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method(
                    "work",
                    "demo.JavaContract",
                    "work()",
                    "Boolean",
                )],
            },
            ExternalType {
                qualified_name: "demo.Base".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method("work", "demo.Base", "work()", "String")],
            },
            ExternalType {
                qualified_name: "demo.Implementor".into(),
                kind: ExternalTypeKind::Class,
                super_class: Some("demo.Base".into()),
                interfaces: vec![
                    "demo.WorkTrait".into(),
                    "demo.JavaContract".into(),
                    "demo.TraitA".into(),
                    "demo.TraitB".into(),
                    "demo.ChildTrait".into(),
                ],
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
            ExternalType {
                qualified_name: "demo.TraitOnly".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.WorkTrait".into(), "demo.JavaContract".into()],
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
            ExternalType {
                qualified_name: "demo.Override".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.TraitA".into(), "demo.TraitB".into()],
                type_parameters: Vec::new(),
                members: vec![trait_method("foo", "demo.Override", "foo()", "Boolean")],
            },
            ExternalType {
                qualified_name: "demo.GenericTrait".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: vec!["T".into()],
                members: vec![trait_method("value", "demo.GenericTrait", "value()", "T")],
            },
            ExternalType {
                qualified_name: "demo.StringBox".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.GenericTrait<String>".into()],
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
        ]);

        assert!(matches!(
            resolve_members(&provider, "demo.Implementor", "foo", Some(false)),
            MemberResolution::Ambiguous(members) if members.len() == 1
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Implementor", "parent", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "demo.ParentTrait"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Implementor", "work", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "demo.Base"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.TraitOnly", "work", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "demo.WorkTrait"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Override", "foo", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "demo.Override"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.StringBox", "value", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].type_name.as_deref() == Some("String")
        ));
    }

    #[test]
    fn groovy_trait_properties_expose_inherited_accessors() {
        let mut index = WorkspaceIndex::default();
        let uri = "file:///workspace/Traits.groovy";
        index
            .update_source(
                uri,
                "trait Named { String name; boolean active }\nclass Person implements Named {}\n",
                PositionEncoding::Utf16,
            )
            .unwrap();
        assert!(matches!(
            resolve_members(&index, "Person", "name", Some(false)),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.kind == SymbolKind::Property && member.declaring_type == "Named")
        ));
        assert!(matches!(
            resolve_members(&index, "Person", "getName", Some(false)),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.declaring_type == "Named")
        ));
        assert!(matches!(
            resolve_members(&index, "Person", "setName", Some(false)),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.parameters.len() == 1)
        ));
        assert!(matches!(
            resolve_members(&index, "Person", "isActive", Some(false)),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.declaring_type == "Named")
        ));

        let mut conflicts = WorkspaceIndex::default();
        conflicts.update_source(
            "file:///workspace/TraitProperties.groovy",
            "trait First { String label }\ntrait Second { String label }\nclass Conflict implements First, Second {}\nclass Override implements First, Second { String label }\n",
            PositionEncoding::Utf16,
        ).unwrap();
        assert!(matches!(
            resolve_members(&conflicts, "Conflict", "label", Some(false)),
            MemberResolution::Ambiguous(_)
        ));
        assert!(matches!(
            resolve_members(&conflicts, "Override", "label", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "Override"
        ));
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
    #[test]
    fn workspace_index_reanalyzes_dependents_when_a_type_changes_or_is_removed() {
        let mut index = WorkspaceIndex::default();
        index
            .update_source(
                "file:///workspace/Service.groovy",
                "class Service { void deploy() {} }",
                PositionEncoding::Utf16,
            )
            .unwrap();
        index
            .update_source(
                "file:///workspace/Consumer.groovy",
                "class Consumer { void run() { Service service = new Service(); service.deploy() } }",
                PositionEncoding::Utf16,
            )
            .unwrap();

        let resolved = index
            .model("file:///workspace/Consumer.groovy")
            .unwrap()
            .references
            .iter()
            .find(|reference| reference.name == "deploy")
            .unwrap();
        assert!(matches!(
            resolved.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(_))
        ));

        index
            .update_source(
                "file:///workspace/Service.groovy",
                "class Service { void shutdown() {} }",
                PositionEncoding::Utf16,
            )
            .unwrap();
        let updated = index
            .model("file:///workspace/Consumer.groovy")
            .unwrap()
            .references
            .iter()
            .find(|reference| reference.name == "deploy")
            .unwrap();
        assert!(!matches!(
            updated.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(_))
        ));

        index.remove("file:///workspace/Service.groovy");
        let removed = index
            .model("file:///workspace/Consumer.groovy")
            .unwrap()
            .references
            .iter()
            .find(|reference| reference.name == "deploy")
            .unwrap();
        assert!(!matches!(
            removed.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(_))
        ));
    }
}
 {
            token.push(ch)
        } else {
            flush(&mut out, &mut token);
            out.push(ch)
        }
    }
    flush(&mut out, &mut token);
    out
}

pub fn members_of_type(
    provider: &dyn TypeProvider,
    receiver_type: &str,
    static_access: Option<bool>,
) -> Vec<ExternalMember> {
    use std::collections::VecDeque;
    let (root_name, root_args) = parse_type_reference(receiver_type);
    let roots = provider.find_type(&root_name);
    if roots.is_empty() {
        return if static_access == Some(true) {
            Vec::new()
        } else {
            provider.extension_methods(receiver_type)
        };
    }
    if roots.len() != 1 {
        return Vec::new();
    }
    let root = roots.into_iter().next().unwrap();
    let mut queue = VecDeque::from([(root.clone(), type_substitutions(&root, &root_args))]);
    let mut visited = HashSet::new();
    let mut names = HashSet::new();
    while let Some((ty, substitutions)) = queue.pop_front() {
        if !visited.insert(format!("{}<{:?}>", ty.qualified_name, substitutions)) {
            continue;
        }
        names.extend(
            ty.members
                .iter()
                .filter(|member| {
                    member.visibility != MemberVisibility::Private
                        && static_access.is_none_or(|expected| member.is_static == expected)
                })
                .map(|member| member.name.clone()),
        );
        for parent_ref in ty
            .super_class
            .into_iter()
            .chain(ty.interfaces)
            .map(|name| substitute_type(&name, &substitutions))
        {
            let (name, args) = parse_type_reference(&parent_ref);
            let parents = provider.find_type(&name);
            if parents.len() == 1 {
                let parent = parents.into_iter().next().unwrap();
                queue.push_back((parent.clone(), type_substitutions(&parent, &args)));
            }
        }
        if visited.len() >= 256 {
            break;
        }
    }

    let mut members = names
        .into_iter()
        .flat_map(
            |name| match resolve_members(provider, receiver_type, &name, static_access) {
                MemberResolution::Resolved(members) | MemberResolution::Ambiguous(members) => {
                    members
                }
                MemberResolution::Unknown => Vec::new(),
            },
        )
        .collect::<Vec<_>>();
    members.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.signature.cmp(&right.signature))
    });
    if static_access != Some(true) {
        let declared_names = members
            .iter()
            .map(|member| member.name.clone())
            .collect::<HashSet<_>>();
        members.extend(
            provider
                .extension_methods(receiver_type)
                .into_iter()
                .filter(|member| !declared_names.contains(&member.name)),
        );
    }
    members.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.signature.cmp(&right.signature))
            .then_with(|| left.declaring_type.cmp(&right.declaring_type))
    });
    members.dedup_by(|left, right| {
        left.name == right.name
            && left.kind == right.kind
            && left.signature == right.signature
            && left.declaring_type == right.declaring_type
    });
    members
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
    pub visibility: MemberVisibility,
    pub is_static: bool,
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
    pub receiver_type: Option<String>,
    pub external_resolution: Option<MemberResolution>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportBinding {
    pub name: String,
    pub qualified_name: String,
    pub range: SyntaxRange,
    pub target_range: SyntaxRange,
    pub is_static: bool,
    pub is_wildcard: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassInfo {
    pub symbol_id: usize,
    pub kind: ExternalTypeKind,
    pub super_class: Option<String>,
    pub interfaces: Vec<String>,
    pub type_parameters: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct SemanticModel {
    pub package_name: Option<String>,
    pub scopes: Vec<Scope>,
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
    pub imports: Vec<ImportBinding>,
    pub type_declarations: Vec<ClassInfo>,
    node_scopes: Vec<usize>,
}

impl SemanticModel {
    pub fn analyze(document: &GroovyDocument) -> Self {
        Self::analyze_internal(document, None)
    }

    pub fn analyze_with_provider(document: &GroovyDocument, provider: &dyn TypeProvider) -> Self {
        Self::analyze_internal(document, Some(provider))
    }

    /// Resolve members available at a member-access completion position.
    pub fn external_members_at(
        document: &GroovyDocument,
        provider: &dyn TypeProvider,
        byte_offset: usize,
    ) -> Vec<ExternalMember> {
        let nodes = document.nodes();
        let model = Self::analyze_internal(document, Some(provider));
        let builder = Builder {
            source: document.source(),
            nodes: &nodes,
            type_provider: Some(provider),
            model,
        };
        builder.external_members_at(byte_offset)
    }

    fn analyze_internal(
        document: &GroovyDocument,
        type_provider: Option<&dyn TypeProvider>,
    ) -> Self {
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
            type_provider,
            model: Self {
                package_name: None,
                scopes: vec![root],
                symbols: Vec::new(),
                references: Vec::new(),
                imports: Vec::new(),
                type_declarations: Vec::new(),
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

    pub fn external_definition_at(&self, byte_offset: usize) -> Option<&ExternalMember> {
        let reference = self.reference_at(byte_offset)?;
        match reference.external_resolution.as_ref()? {
            MemberResolution::Resolved(members) if members.len() == 1 => members.first(),
            MemberResolution::Resolved(_)
            | MemberResolution::Ambiguous(_)
            | MemberResolution::Unknown => None,
        }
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
    type_provider: Option<&'a dyn TypeProvider>,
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
                let type_declaration = self.class_info(node_id, symbol_id, &kind);
                self.model.type_declarations.push(type_declaration);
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
    fn class_info(&self, node_id: usize, symbol_id: usize, declaration_kind: &str) -> ClassInfo {
        let kind = match declaration_kind {
            "interface_declaration" => ExternalTypeKind::Interface,
            "trait_declaration" => ExternalTypeKind::Trait,
            "enum_declaration" => ExternalTypeKind::Enum,
            "record_declaration" => ExternalTypeKind::Record,
            "annotation_type_declaration" => ExternalTypeKind::Annotation,
            _ => ExternalTypeKind::Class,
        };
        let mut super_class = None;
        let mut interfaces = Vec::new();
        let mut type_parameters = Vec::new();
        for child in &self.nodes[node_id].children {
            match self.nodes[*child].kind.as_str() {
                "superclass" => {
                    super_class = self.nodes[*child]
                        .children
                        .iter()
                        .find(|id| is_type_node(&self.nodes[**id].kind))
                        .map(|id| self.node_text(*id));
                }
                "super_interfaces" | "extends_interfaces" => {
                    interfaces.extend(
                        self.nodes[*child]
                            .children
                            .iter()
                            .filter(|id| is_type_node(&self.nodes[**id].kind))
                            .map(|id| self.node_text(*id)),
                    );
                }
                "type_parameters" => {
                    type_parameters.extend(
                        self.nodes[*child]
                            .children
                            .iter()
                            .filter(|id| self.nodes[**id].kind == "type_parameter")
                            .filter_map(|id| {
                                self.field_child(*id, "name")
                                    .map(|name| self.node_text(name))
                            }),
                    );
                }
                _ => {}
            }
        }
        ClassInfo {
            symbol_id,
            kind,
            super_class,
            interfaces,
            type_parameters,
        }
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
        let modifiers = self
            .source
            .get(
                self.nodes[declaration_node].range.bytes.start
                    ..self.nodes[name_node].range.bytes.start,
            )
            .unwrap_or_default()
            .split(|character: char| !character.is_ascii_alphanumeric())
            .filter(|modifier| !modifier.is_empty())
            .collect::<HashSet<_>>();
        let visibility = if modifiers.contains("private") {
            MemberVisibility::Private
        } else if modifiers.contains("protected") {
            MemberVisibility::Protected
        } else {
            MemberVisibility::Public
        };
        let is_static = modifiers.contains("static");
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
            visibility,
            is_static,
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
        let declaration_node = if parent_kind == "field_declaration" {
            parent.unwrap_or(node_id)
        } else {
            node_id
        };
        self.add_symbol(
            declaration_node,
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
        let Some(qualified_name_node) = self.field_child(node_id, "name") else {
            return;
        };
        let Some(target_name_node) = self.nodes[qualified_name_node]
            .children
            .iter()
            .rev()
            .copied()
            .find(|child| self.nodes[*child].kind == "identifier")
        else {
            return;
        };
        let alias = self
            .field_text(node_id, "alias")
            .or_else(|| qualified_name.rsplit('.').next().map(str::to_owned))
            .unwrap_or_default();
        let name_node = self
            .field_child(node_id, "alias")
            .unwrap_or(target_name_node);
        let declaration_text = self
            .source
            .get(self.nodes[node_id].range.bytes.clone())
            .unwrap_or_default();
        let is_static = declaration_text.contains("import static");
        self.model.imports.push(ImportBinding {
            name: alias.clone(),
            qualified_name: qualified_name.clone(),
            range: self.nodes[name_node].range.clone(),
            target_range: self.nodes[target_name_node].range.clone(),
            is_static,
            is_wildcard: is_static && declaration_text.contains(".*"),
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
            let constructor = if kind == ReferenceKind::Type {
                self.resolve_constructor(node_id, &name)
            } else {
                None
            };
            let receiver_node = self.member_receiver(node_id);
            let (receiver_type, external_resolution) = if let Some((type_name, resolution)) =
                constructor
            {
                (Some(type_name), Some(resolution))
            } else {
                let receiver_type = receiver_node.and_then(|receiver| self.infer_type(receiver));
                let resolution = match (self.type_provider, receiver_node, receiver_type.as_deref())
                {
                    (Some(provider), Some(receiver), Some(receiver_type)) => {
                        let static_access = Some(self.is_type_expression(receiver));
                        let resolution = if kind == ReferenceKind::Variable {
                            resolve_property_access(
                                provider,
                                receiver_type,
                                &name,
                                static_access,
                                self.is_write_access(node_id),
                            )
                        } else {
                            resolve_members(provider, receiver_type, &name, static_access)
                        };
                        Some(if kind == ReferenceKind::MethodCall {
                            filter_external_call(resolution, argument_count, &argument_types)
                        } else {
                            resolution
                        })
                    }
                    (Some(provider), None, _) => {
                        let imported = self.resolve_static_import(
                            provider,
                            &name,
                            kind,
                            argument_count,
                            &argument_types,
                        );
                        Some(if matches!(imported, MemberResolution::Unknown) {
                            provider.resolve_unqualified(
                                &name,
                                kind,
                                argument_count,
                                &argument_types,
                            )
                        } else {
                            imported
                        })
                    }
                    _ => None,
                };
                (receiver_type, resolution)
            };
            let explicit_this = receiver_node
                .map(|receiver| self.node_text(receiver) == "this")
                .unwrap_or(false);
            let candidates = if receiver_node.is_some() && !explicit_this {
                Vec::new()
            } else {
                self.lookup_candidates(
                    &name,
                    scope_id,
                    node.range.bytes.start,
                    kind,
                    argument_count,
                    &argument_types,
                )
            };
            let resolved_symbol = (candidates.len() == 1).then(|| candidates[0]);
            let external_resolution = if candidates.is_empty() {
                external_resolution
            } else {
                None
            };
            self.model.references.push(Reference {
                name,
                kind,
                range: node.range.clone(),
                scope_id,
                resolved_symbol,
                candidates,
                argument_count,
                receiver_type,
                external_resolution,
            });
        }
    }

    fn resolve_static_import(
        &self,
        provider: &dyn TypeProvider,
        name: &str,
        kind: ReferenceKind,
        argument_count: Option<usize>,
        argument_types: &[Option<String>],
    ) -> MemberResolution {
        let eligible_kind = |member: &ExternalMember| match kind {
            ReferenceKind::MethodCall => member.kind == SymbolKind::Method,
            ReferenceKind::Variable => {
                matches!(member.kind, SymbolKind::Field | SymbolKind::Property)
            }
            ReferenceKind::Type => false,
        };
        let collect = |wildcard: bool| {
            self.model
                .imports
                .iter()
                .filter(|binding| binding.is_static && binding.is_wildcard == wildcard)
                .filter(|binding| wildcard || binding.name == name)
                .flat_map(|binding| {
                    let (owner, imported_name) = if wildcard {
                        (binding.qualified_name.as_str(), "")
                    } else {
                        let Some((owner, member)) = binding.qualified_name.rsplit_once('.') else {
                            return Vec::new();
                        };
                        (owner, member)
                    };
                    provider
                        .find_type(owner)
                        .into_iter()
                        .flat_map(|ty| {
                            ty.members
                                .into_iter()
                                .filter(|member| {
                                    member.is_static
                                        && member.visibility != MemberVisibility::Private
                                        && eligible_kind(member)
                                        && (if wildcard {
                                            member.name == name
                                        } else {
                                            member.name == imported_name
                                        })
                                })
                                .collect::<Vec<_>>()
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let has_explicit = self
            .model
            .imports
            .iter()
            .any(|binding| binding.is_static && !binding.is_wildcard && binding.name == name);
        let explicit = collect(false);
        let used_wildcard = !has_explicit;
        let mut members = if used_wildcard {
            collect(true)
        } else {
            explicit
        };
        if members.is_empty() {
            return MemberResolution::Unknown;
        }
        members.sort_by(|left, right| {
            left.declaring_type
                .cmp(&right.declaring_type)
                .then_with(|| left.signature.cmp(&right.signature))
        });
        members.dedup_by(|left, right| {
            left.declaring_type == right.declaring_type
                && left.name == right.name
                && left.signature == right.signature
        });
        let wildcard_owners = members
            .iter()
            .map(|member| member.declaring_type.as_str())
            .collect::<HashSet<_>>();
        let resolution = if used_wildcard && wildcard_owners.len() > 1 {
            MemberResolution::Ambiguous(members)
        } else {
            provider.classify_members(members)
        };
        if kind == ReferenceKind::MethodCall {
            filter_external_call(resolution, argument_count, argument_types)
        } else {
            resolution
        }
    }

    fn external_members_at(&self, byte_offset: usize) -> Vec<ExternalMember> {
        let Some(node_id) = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                node.kind == "field_access"
                    && node.range.bytes.start <= byte_offset
                    && byte_offset <= node.range.bytes.end
            })
            .min_by_key(|(_, node)| node.range.bytes.end - node.range.bytes.start)
            .map(|(id, _)| id)
        else {
            return Vec::new();
        };
        let Some(receiver) = self.field_child(node_id, "object") else {
            return Vec::new();
        };
        let Some(receiver_type) = self.infer_type(receiver) else {
            return Vec::new();
        };
        let prefix = self
            .field_child(node_id, "field")
            .map(|field| self.node_text(field))
            .unwrap_or_default();
        let provider = self.type_provider.unwrap();
        members_of_type(
            provider,
            &receiver_type,
            Some(self.is_type_expression(receiver)),
        )
        .into_iter()
        .filter(|member| member.name.starts_with(&prefix))
        .collect()
    }

    fn is_write_access(&self, node_id: usize) -> bool {
        let Some(field_access) = self.nodes[node_id].parent else {
            return false;
        };
        let Some(assignment) = self.nodes[field_access].parent else {
            return false;
        };
        self.nodes[assignment].kind == "assignment_expression"
            && self.nodes[field_access].field_name.as_deref() == Some("left")
    }

    fn resolve_constructor(
        &self,
        node_id: usize,
        type_name: &str,
    ) -> Option<(String, MemberResolution)> {
        let parent = self.nodes[node_id].parent?;
        if self.nodes[parent].kind != "object_creation_expression"
            || self.nodes[node_id].field_name.as_deref() != Some("type")
        {
            return None;
        }
        let provider = self.type_provider?;
        let types = provider.find_type(type_name);
        if types.len() != 1 {
            return Some((
                type_name.to_owned(),
                MemberResolution::Ambiguous(Vec::new()),
            ));
        }
        let ty = types.into_iter().next().unwrap();
        let simple_name = ty
            .qualified_name
            .rsplit('.')
            .next()
            .unwrap_or(&ty.qualified_name);
        let constructors = ty
            .members
            .into_iter()
            .filter(|member| member.kind == SymbolKind::Constructor && member.name == simple_name)
            .collect::<Vec<_>>();
        let arguments = self.field_child(parent, "arguments");
        let argument_count = arguments
            .map(|arguments| {
                self.nodes[arguments]
                    .children
                    .iter()
                    .filter(|child| self.nodes[**child].named)
                    .count()
            })
            .unwrap_or(0);
        let argument_types = arguments
            .map(|arguments| {
                self.nodes[arguments]
                    .children
                    .iter()
                    .filter(|child| self.nodes[**child].named)
                    .map(|child| self.infer_type(*child))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let resolution = filter_external_call(
            provider.classify_members(constructors),
            Some(argument_count),
            &argument_types,
        );
        Some((ty.qualified_name, resolution))
    }

    fn member_receiver(&self, node_id: usize) -> Option<usize> {
        let node = &self.nodes[node_id];
        if node.kind != "identifier" || node.field_name.as_deref() != Some("field") {
            return None;
        }
        let parent = node.parent?;
        (self.nodes[parent].kind == "field_access")
            .then(|| self.field_child(parent, "object"))
            .flatten()
    }

    fn is_type_expression(&self, node_id: usize) -> bool {
        if self.nodes[node_id].kind != "identifier" {
            return false;
        }
        let name = self.node_text(node_id);
        let scope_id = self.model.node_scopes[node_id];
        let position = self.nodes[node_id].range.bytes.start;
        if !self
            .lookup_candidates(&name, scope_id, position, ReferenceKind::Type, None, &[])
            .is_empty()
        {
            return true;
        }
        self.type_provider
            .is_some_and(|provider| provider.find_type(&name).len() == 1)
    }

    fn enclosing_class_type(&self, node_id: usize) -> Option<String> {
        let mut scope_id = *self.model.node_scopes.get(node_id)?;
        loop {
            let scope = self.model.scopes.get(scope_id)?;
            if scope.kind == ScopeKind::Class {
                let symbol_id = scope.owner_symbol?;
                return self.model.symbols.get(symbol_id)?.qualified_name.clone();
            }
            scope_id = scope.parent?;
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
            let receiver = self.field_child(parent_id, "object");
            let is_this = receiver.map(|object| self.node_text(object)).as_deref() == Some("this");
            if is_this || self.type_provider.is_some() {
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
        if candidates.len() == 1 {
            Some(candidates[0])
        } else {
            None
        }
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
            _ if self.node_text(node_id) == "this" => self.enclosing_class_type(node_id),
            _ if self.node_text(node_id) == "super" => {
                let class_name = self.enclosing_class_type(node_id)?;
                let provider = self.type_provider?;
                let types = provider.find_type(&class_name);
                (types.len() == 1)
                    .then(|| types[0].super_class.clone())
                    .flatten()
            }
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
            "field_access" => {
                let receiver = self.field_child(node_id, "object")?;
                let field = self.field_child(node_id, "field")?;
                let name = self.node_text(field);
                if self.node_text(receiver) == "this" {
                    let scope_id = self.model.node_scopes[node_id];
                    if let Some(type_name) = self
                        .lookup_symbol(
                            &name,
                            scope_id,
                            node.range.bytes.start,
                            ReferenceKind::Variable,
                            None,
                            &[],
                        )
                        .and_then(|id| self.model.symbols[id].type_name.clone())
                    {
                        return Some(type_name);
                    }
                    let receiver_type = self.enclosing_class_type(node_id)?;
                    let provider = self.type_provider?;
                    return member_result_type(resolve_property_access(
                        provider,
                        &receiver_type,
                        &name,
                        Some(false),
                        false,
                    ));
                }
                let receiver_type = self.infer_type(receiver)?;
                let provider = self.type_provider?;
                let static_access = Some(self.is_type_expression(receiver));
                member_result_type(resolve_property_access(
                    provider,
                    &receiver_type,
                    &name,
                    static_access,
                    false,
                ))
            }
            "method_invocation" => {
                let function = self.field_child(node_id, "function")?;
                let (function_name_node, external_receiver) =
                    if self.nodes[function].kind == "field_access" {
                        let receiver = self.field_child(function, "object")?;
                        let function_name = self.field_child(function, "field")?;
                        if self.node_text(receiver) == "this" && self.type_provider.is_none() {
                            (function_name, None)
                        } else {
                            (function_name, Some(receiver))
                        }
                    } else if self.nodes[function].kind == "identifier" {
                        (function, None)
                    } else {
                        return None;
                    };
                if let Some(receiver) = external_receiver {
                    let receiver_type = self.infer_type(receiver)?;
                    let provider = self.type_provider?;
                    let name = self.node_text(function_name_node);
                    let resolution = resolve_members(
                        provider,
                        &receiver_type,
                        &name,
                        Some(self.is_type_expression(receiver)),
                    );
                    return member_result_type(filter_external_call(
                        resolution,
                        self.call_argument_count(function_name_node),
                        &self.call_argument_types(function_name_node),
                    ));
                }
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
                if name == "this" {
                    return self.enclosing_class_type(node_id);
                }
                let scope_id = self.model.node_scopes.get(node_id).copied()?;
                let position = node.range.bytes.start;
                if let Some(type_name) = self
                    .lookup_symbol(
                        &name,
                        scope_id,
                        position,
                        ReferenceKind::Variable,
                        None,
                        &[],
                    )
                    .and_then(|id| self.model.symbols[id].type_name.clone())
                {
                    return Some(type_name);
                }
                self.type_provider.and_then(|provider| {
                    let types = provider.find_type(&name);
                    (types.len() == 1).then(|| types[0].qualified_name.clone())
                })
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

fn resolve_property_access(
    provider: &dyn TypeProvider,
    receiver_type: &str,
    property_name: &str,
    static_access: Option<bool>,
    write: bool,
) -> MemberResolution {
    let suffix = capitalize(property_name);
    let accessor_names = if write {
        vec![format!("set{suffix}"), property_name.to_owned()]
    } else {
        vec![
            format!("get{suffix}"),
            format!("is{suffix}"),
            property_name.to_owned(),
        ]
    };
    for name in accessor_names {
        let resolution = resolve_members(provider, receiver_type, &name, static_access);
        if resolution != MemberResolution::Unknown {
            return resolution;
        }
    }
    MemberResolution::Unknown
}

fn filter_external_call(
    resolution: MemberResolution,
    argument_count: Option<usize>,
    argument_types: &[Option<String>],
) -> MemberResolution {
    let Some(argument_count) = argument_count else {
        return resolution;
    };
    let ambiguous = matches!(&resolution, MemberResolution::Ambiguous(_));
    match resolution {
        MemberResolution::Resolved(members) | MemberResolution::Ambiguous(members) => {
            let candidates = members
                .into_iter()
                .filter(|member| {
                    member.kind.is_callable()
                        && accepts_external_arguments(member, argument_count, argument_types)
                })
                .collect::<Vec<_>>();
            if candidates.is_empty() {
                MemberResolution::Unknown
            } else if ambiguous {
                MemberResolution::Ambiguous(candidates)
            } else {
                MemberResolution::Resolved(candidates)
            }
        }
        MemberResolution::Unknown => MemberResolution::Unknown,
    }
}

fn accepts_external_arguments(
    member: &ExternalMember,
    count: usize,
    argument_types: &[Option<String>],
) -> bool {
    let required = member
        .parameters
        .iter()
        .filter(|parameter| parameter.required && !parameter.varargs)
        .count();
    let has_varargs = member.parameters.iter().any(|parameter| parameter.varargs);
    if count < required || (!has_varargs && count > member.parameters.len()) {
        return false;
    }
    member
        .parameters
        .iter()
        .take(count)
        .enumerate()
        .all(|(index, parameter)| {
            let Some(actual) = argument_types.get(index).and_then(Option::as_deref) else {
                return true;
            };
            let Some(expected) = parameter.type_name.as_deref() else {
                return true;
            };
            types_compatible(actual, expected)
        })
}

fn member_result_type(resolution: MemberResolution) -> Option<String> {
    let members = match resolution {
        MemberResolution::Resolved(members) => members,
        MemberResolution::Unknown | MemberResolution::Ambiguous(_) => return None,
    };
    let value = members
        .iter()
        .find(|member| matches!(member.kind, SymbolKind::Field | SymbolKind::Property))
        .or_else(|| (members.len() == 1).then(|| &members[0]))?;
    value.type_name.clone()
}

fn capitalize(value: &str) -> String {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return String::new();
    };
    first.to_uppercase().collect::<String>() + characters.as_str()
}

fn is_type_node(kind: &str) -> bool {
    matches!(
        kind,
        "type_identifier"
            | "generic_type"
            | "scoped_type_identifier"
            | "array_type"
            | "primitive_type"
            | "nullable_type"
    )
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
    java_classpath: JavaClasspathIndex,
    knowledge_package: Option<KnowledgePackageIndex>,
    gdk_index: GdkIndex,
    documents: HashMap<String, SemanticModel>,
    sources: HashMap<String, (String, PositionEncoding)>,
    classes_by_name: HashMap<String, Vec<IndexedSymbol>>,
    classes_by_qualified_name: HashMap<String, Vec<IndexedSymbol>>,
    class_entries_by_uri: HashMap<String, Vec<IndexedSymbol>>,
}

impl WorkspaceIndex {
    pub fn set_java_classpath(&mut self, index: JavaClasspathIndex) {
        self.java_classpath = index;
    }

    pub fn java_classpath(&self) -> &JavaClasspathIndex {
        &self.java_classpath
    }

    pub fn set_knowledge_package(&mut self, index: KnowledgePackageIndex) {
        self.knowledge_package = Some(index);
    }

    pub fn knowledge_package(&self) -> Option<&KnowledgePackageIndex> {
        self.knowledge_package.as_ref()
    }

    pub fn clear_knowledge_package(&mut self) {
        self.knowledge_package = None;
    }

    pub fn set_groovy_version(&mut self, version: GroovyVersion) {
        self.gdk_index.set_version(version);
    }

    pub fn materialize_gdk_definition_stub(
        &self,
        root: &std::path::Path,
        member: &ExternalMember,
    ) -> Result<Option<(std::path::PathBuf, u32)>, String> {
        self.gdk_index.materialize_definition_stub(root, member)
    }

    pub fn add_extension_method(&mut self, method: ExtensionMethod) {
        self.gdk_index.add_extension_method(method);
    }

    pub fn external_members_at(&self, source: &str, byte_offset: usize) -> Vec<ExternalMember> {
        let Ok(document) = GroovyDocument::new(source, PositionEncoding::Utf16) else {
            return Vec::new();
        };
        SemanticModel::external_members_at(&document, self, byte_offset)
    }

    pub fn from_documents<I>(documents: I) -> Self
    where
        I: IntoIterator<Item = (String, SemanticModel)>,
    {
        let mut index = Self {
            java_classpath: JavaClasspathIndex::default(),
            knowledge_package: None,
            gdk_index: GdkIndex::default(),
            documents: documents.into_iter().collect(),
            sources: HashMap::new(),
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
        let uri = uri.into();
        let previous_types = self.class_names_for_uri(&uri);
        let syntax_model = SemanticModel::analyze(&document);
        let updated_types = Self::class_names(&syntax_model);
        let changed_types = previous_types
            .union(&updated_types)
            .cloned()
            .collect::<HashSet<_>>();
        self.update(uri.clone(), syntax_model);
        let model = SemanticModel::analyze_with_provider(&document, self);
        self.update(uri.clone(), model);
        self.sources
            .insert(uri.clone(), (source.to_owned(), encoding));
        self.reanalyze_dependents(&changed_types, &uri);
        Ok(())
    }

    pub fn remove(&mut self, uri: &str) {
        let changed_types = self.class_names_for_uri(uri);
        self.documents.remove(uri);
        self.sources.remove(uri);
        self.remove_class_entries(uri);
        self.reanalyze_dependents(&changed_types, uri);
    }

    fn class_names(model: &SemanticModel) -> HashSet<String> {
        model
            .symbols
            .iter()
            .filter(|symbol| symbol.kind == SymbolKind::Class)
            .flat_map(|symbol| {
                std::iter::once(symbol.name.clone()).chain(symbol.qualified_name.iter().cloned())
            })
            .collect()
    }

    fn class_names_for_uri(&self, uri: &str) -> HashSet<String> {
        self.documents
            .get(uri)
            .map(Self::class_names)
            .unwrap_or_default()
    }

    fn reanalyze_dependents(&mut self, changed_types: &HashSet<String>, changed_uri: &str) {
        if changed_types.is_empty() {
            return;
        }
        let affected = self
            .documents
            .iter()
            .filter_map(|(uri, model)| {
                if uri == changed_uri {
                    return None;
                }
                let references_changed_type = model.references.iter().any(|reference| {
                    Self::matches_changed_type(&reference.name, changed_types)
                        || reference
                            .receiver_type
                            .as_deref()
                            .is_some_and(|name| Self::matches_changed_type(name, changed_types))
                });
                let imports_changed_type = model.imports.iter().any(|import| {
                    Self::matches_changed_type(&import.qualified_name, changed_types)
                });
                let declarations_changed_type = model.type_declarations.iter().any(|declaration| {
                    declaration
                        .super_class
                        .as_deref()
                        .is_some_and(|name| Self::matches_changed_type(name, changed_types))
                        || declaration
                            .interfaces
                            .iter()
                            .any(|name| Self::matches_changed_type(name, changed_types))
                });
                (references_changed_type || imports_changed_type || declarations_changed_type)
                    .then(|| {
                        self.sources
                            .get(uri)
                            .map(|(source, encoding)| (uri.clone(), source.clone(), *encoding))
                    })
                    .flatten()
            })
            .collect::<Vec<_>>();
        for (uri, source, encoding) in affected {
            if let Ok(document) = GroovyDocument::new(&source, encoding) {
                let model = SemanticModel::analyze_with_provider(&document, self);
                self.update(uri, model);
            }
        }
    }

    fn matches_changed_type(name: &str, changed_types: &HashSet<String>) -> bool {
        changed_types.contains(name)
            || name
                .rsplit('.')
                .next()
                .is_some_and(|simple| changed_types.contains(simple))
            || changed_types
                .iter()
                .any(|changed| changed.ends_with(&format!(".{name}")))
    }

    pub fn model(&self, uri: &str) -> Option<&SemanticModel> {
        self.documents.get(uri)
    }

    pub fn documents(&self) -> impl Iterator<Item = (&str, &SemanticModel)> {
        self.documents
            .iter()
            .map(|(uri, model)| (uri.as_str(), model))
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

fn property_accessor_members(owner: &str, property: &Symbol) -> Vec<ExternalMember> {
    if property.kind != SymbolKind::Property || property.visibility == MemberVisibility::Private {
        return Vec::new();
    }
    let mut characters = property.name.chars();
    let capitalized = characters
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + characters.as_str())
        .unwrap_or_default();
    if capitalized.is_empty() {
        return Vec::new();
    }
    let mut accessors = Vec::new();
    let mut getter_names = vec![format!("get{capitalized}")];
    if matches!(property.type_name.as_deref(), Some("boolean" | "Boolean")) {
        getter_names.push(format!("is{capitalized}"));
    }
    for name in getter_names {
        let signature = format!("{name}()");
        accessors.push(ExternalMember {
            name,
            kind: SymbolKind::Method,
            declaring_type: owner.to_owned(),
            type_name: property.type_name.clone(),
            signature: Some(signature),
            parameters: Vec::new(),
            visibility: property.visibility,
            is_static: property.is_static,
        });
    }
    let name = format!("set{capitalized}");
    let type_name = property.type_name.clone();
    let parameter_type = type_name.clone();
    let signature_type = type_name.as_deref().unwrap_or("def");
    accessors.push(ExternalMember {
        name: name.clone(),
        kind: SymbolKind::Method,
        declaring_type: owner.to_owned(),
        type_name: Some("void".into()),
        signature: Some(format!("{name}({signature_type})")),
        parameters: vec![Parameter {
            name: "value".into(),
            type_name: parameter_type,
            required: true,
            varargs: false,
        }],
        visibility: property.visibility,
        is_static: property.is_static,
    });
    accessors
}

impl TypeProvider for WorkspaceIndex {
    fn extension_methods(&self, receiver_type: &str) -> Vec<ExternalMember> {
        use std::collections::VecDeque;
        let (root, args) = parse_type_reference(receiver_type);
        let mut queue = VecDeque::from([(root, args)]);
        let mut visited = HashSet::new();
        let mut receiver_types = Vec::new();
        while let Some((name, type_args)) = queue.pop_front() {
            if name.is_empty() || !visited.insert(format!("{name}<{type_args:?}>")) {
                continue;
            }
            receiver_types.push(if type_args.is_empty() {
                name.clone()
            } else {
                format!("{name}<{}>", type_args.join(","))
            });
            for ty in self.find_type(&name) {
                let substitutions = type_substitutions(&ty, &type_args);
                for parent in ty.super_class.into_iter().chain(ty.interfaces) {
                    let parent = substitute_type(&parent, &substitutions);
                    queue.push_back(parse_type_reference(&parent));
                }
            }
            if visited.len() >= 64 {
                break;
            }
        }
        self.gdk_index.extension_methods(&receiver_types)
    }

    fn find_type(&self, name: &str) -> Vec<ExternalType> {
        let entries = if name.contains('.') {
            self.find_qualified_class(name)
        } else {
            self.find_classes(name)
        };
        let mut types = entries
            .into_iter()
            .filter_map(|entry| {
                let model = self.documents.get(&entry.uri)?;
                let declaration = model
                    .type_declarations
                    .iter()
                    .find(|declaration| declaration.symbol_id == entry.symbol.id)?;
                let qualified_name = entry
                    .symbol
                    .qualified_name
                    .clone()
                    .unwrap_or_else(|| entry.symbol.name.clone());
                let symbols = model
                    .symbols
                    .iter()
                    .filter(|symbol| {
                        symbol.container.as_deref() == Some(qualified_name.as_str())
                            && matches!(
                                symbol.kind,
                                SymbolKind::Field
                                    | SymbolKind::Property
                                    | SymbolKind::Method
                                    | SymbolKind::Constructor
                            )
                    })
                    .collect::<Vec<_>>();
                let mut members = symbols
                    .iter()
                    .map(|symbol| ExternalMember {
                        name: symbol.name.clone(),
                        kind: symbol.kind,
                        declaring_type: qualified_name.clone(),
                        type_name: symbol.type_name.clone(),
                        signature: symbol.signature.clone(),
                        parameters: symbol.parameters.clone(),
                        visibility: symbol.visibility,
                        is_static: symbol.is_static,
                    })
                    .collect::<Vec<_>>();
                for symbol in symbols {
                    for accessor in property_accessor_members(&qualified_name, symbol) {
                        if !members.iter().any(|member| {
                            member.name == accessor.name && member.signature == accessor.signature
                        }) {
                            members.push(accessor);
                        }
                    }
                }
                Some(ExternalType {
                    qualified_name,
                    kind: declaration.kind,
                    super_class: declaration.super_class.clone(),
                    interfaces: declaration.interfaces.clone(),
                    type_parameters: declaration.type_parameters.clone(),
                    members,
                })
            })
            .collect::<Vec<_>>();
        types.extend(self.java_classpath.find_type(name));
        if let Some(knowledge) = &self.knowledge_package {
            types.extend(knowledge.find_type(name));
        }
        types
    }

    fn resolve_unqualified(
        &self,
        name: &str,
        kind: ReferenceKind,
        argument_count: Option<usize>,
        argument_types: &[Option<String>],
    ) -> MemberResolution {
        self.knowledge_package
            .as_ref()
            .map_or(MemberResolution::Unknown, |knowledge| {
                knowledge.resolve_unqualified(name, kind, argument_count, argument_types)
            })
    }

    fn classify_members(&self, members: Vec<ExternalMember>) -> MemberResolution {
        if self.knowledge_package.as_ref().is_some_and(|knowledge| {
            members.iter().any(|member| {
                knowledge
                    .metadata_for_member(member)
                    .is_some_and(|symbol| !knowledge.symbol_is_verified(symbol))
            })
        }) {
            MemberResolution::Ambiguous(members)
        } else {
            MemberResolution::Resolved(members)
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
                .filter(|t| {
                    t.qualified_name == name || t.qualified_name.rsplit('.').next() == Some(name)
                })
                .cloned()
                .collect()
        }
    }
    fn ext_method(name: &str, owner: &str, sig: &str, ty: &str, statik: bool) -> ExternalMember {
        ExternalMember {
            name: name.into(),
            kind: SymbolKind::Method,
            declaring_type: owner.into(),
            type_name: Some(ty.into()),
            signature: Some(sig.into()),
            parameters: Vec::new(),
            visibility: MemberVisibility::Public,
            is_static: statik,
        }
    }
    #[test]
    fn external_type_provider_resolves_inheritance_overloads_generics_and_static_members() {
        let provider = FixtureTypeProvider(vec![
            ExternalType {
                qualified_name: "demo.Base".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.Named".into()],
                type_parameters: vec!["T".into()],
                members: vec![
                    ext_method("send", "demo.Base", "send(String)", "T", false),
                    ext_method("send", "demo.Base", "send(Integer)", "Integer", false),
                    ext_method("create", "demo.Base", "create()", "T", true),
                ],
            },
            ExternalType {
                qualified_name: "demo.Named".into(),
                kind: ExternalTypeKind::Interface,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![ext_method("name", "demo.Named", "name()", "String", false)],
            },
            ExternalType {
                qualified_name: "demo.Service".into(),
                kind: ExternalTypeKind::Class,
                super_class: Some("demo.Base<String>".into()),
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
            ExternalType {
                qualified_name: "demo.Specialized".into(),
                kind: ExternalTypeKind::Class,
                super_class: Some("demo.Base<String>".into()),
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![ext_method(
                    "send",
                    "demo.Specialized",
                    "send(Boolean)",
                    "Boolean",
                    false,
                )],
            },
        ]);
        assert!(
            matches!(resolve_members(&provider,"demo.Service","send",Some(false)),MemberResolution::Resolved(ms) if ms.len()==2&&ms[0].type_name.as_deref()==Some("Integer")&&ms[1].type_name.as_deref()==Some("String"))
        );
        assert!(
            matches!(resolve_members(&provider,"demo.Service","name",Some(false)),MemberResolution::Resolved(ms) if ms.len()==1&&ms[0].declaring_type=="demo.Named")
        );
        assert!(
            matches!(resolve_members(&provider,"demo.Service","create",Some(true)),MemberResolution::Resolved(ms) if ms.len()==1&&ms[0].type_name.as_deref()==Some("String"))
        );
        assert_eq!(
            resolve_members(&provider, "demo.Service", "create", Some(false)),
            MemberResolution::Unknown
        );
        assert!(matches!(
            resolve_members(&provider, "demo.Specialized", "send", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 3
                    && members.iter().any(|member| member.type_name.as_deref() == Some("Boolean"))
                    && members.iter().any(|member| member.type_name.as_deref() == Some("Integer"))
                    && members.iter().any(|member| member.type_name.as_deref() == Some("String"))
        ));
        let completions = members_of_type(&provider, "demo.Service", Some(false));
        assert!(completions.iter().any(|member| member.name == "send"));
        assert!(completions.iter().any(|member| member.name == "name"));
    }
    #[test]
    fn workspace_index_exposes_source_types_and_inherited_members() {
        let base = model(
            "package demo\nclass Base<T> { T value; T getValue() { value }; static String version }",
        );
        let child = model("package demo\nclass Child extends Base<String> {}");
        let index = WorkspaceIndex::from_documents([
            ("file:///Base.groovy".into(), base),
            ("file:///Child.groovy".into(), child),
        ]);

        let child_type = index.find_type("demo.Child");
        assert_eq!(child_type.len(), 1);
        assert_eq!(child_type[0].super_class.as_deref(), Some("Base<String>"));
        assert_eq!(child_type[0].type_parameters.len(), 0);

        assert!(matches!(
            resolve_members(&index, "demo.Child", "getValue", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].type_name.as_deref() == Some("String")
        ));
        assert!(matches!(
            resolve_members(&index, "demo.Child", "version", Some(true)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].type_name.as_deref() == Some("String")
        ));
    }

    #[test]
    fn typed_receiver_chains_resolve_properties_methods_and_definitions() {
        let client = model("package demo\nclass Client { String call(String value) { value } }");
        let service = model("package demo\nclass Service { Client client }");
        let index = WorkspaceIndex::from_documents([
            ("file:///Client.groovy".into(), client),
            ("file:///Service.groovy".into(), service),
        ]);
        let document = GroovyDocument::new(
            "package demo\nclass Consumer { Service service; def run() { def result = service.client.call('x'); return result } }",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let consumer = SemanticModel::analyze_with_provider(&document, &index);

        let client_reference = consumer
            .references
            .iter()
            .find(|reference| reference.name == "client")
            .unwrap();
        assert_eq!(client_reference.receiver_type.as_deref(), Some("Service"));
        assert!(matches!(
            client_reference.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(members))
                if members.len() == 1 && members[0].type_name.as_deref() == Some("Client")
        ));

        let call_reference = consumer
            .references
            .iter()
            .find(|reference| reference.name == "call")
            .unwrap();
        assert_eq!(call_reference.receiver_type.as_deref(), Some("Client"));
        assert!(matches!(
            call_reference.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(members))
                if members.len() == 1 && members[0].type_name.as_deref() == Some("String")
        ));
        assert_eq!(
            consumer
                .external_definition_at(call_reference.range.bytes.start)
                .map(|member| member.name.as_str()),
            Some("call")
        );
        assert_eq!(
            symbols(&consumer, "result")[0].type_name.as_deref(),
            Some("String")
        );
    }

    #[test]
    fn explicit_this_and_super_resolve_inherited_members() {
        let base = model("package demo\nclass Base { String call(String value) { value } }");
        let child = model("package demo\nclass Child extends Base {}");
        let source =
            "package demo\nclass Consumer extends Child { def run() { this.call('x'); super.call('y') } }";
        let consumer = model(source);
        let index = WorkspaceIndex::from_documents([
            ("file:///Base.groovy".into(), base),
            ("file:///Child.groovy".into(), child),
            ("file:///Consumer.groovy".into(), consumer),
        ]);
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        let consumer = SemanticModel::analyze_with_provider(&document, &index);
        let calls = consumer
            .references
            .iter()
            .filter(|reference| reference.name == "call")
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|reference| matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members)) if members.len() == 1
        )));
        assert!(calls.iter().all(|reference| {
            matches!(
                reference.receiver_type.as_deref(),
                Some("demo.Consumer" | "Child" | "demo.Child")
            )
        }));
    }

    #[test]
    fn property_reads_writes_and_constructor_calls_resolve_to_accessors() {
        let client = model(
            "package demo\nclass Client { public String name; Client(String name) { this.name = name }; String getName() { name }; void setName(String name) { this.name = name } }",
        );
        let index = WorkspaceIndex::from_documents([("file:///Client.groovy".into(), client)]);
        let document = GroovyDocument::new(
            "package demo\nclass Consumer { def run() { def bean = new Client('x'); bean.name = 'y'; def value = bean.name; new Client('y'); value } }",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let consumer = SemanticModel::analyze_with_provider(&document, &index);

        let resolved_accessors = consumer
            .references
            .iter()
            .filter(|reference| reference.name == "name")
            .filter_map(|reference| {
                consumer
                    .external_definition_at(reference.range.bytes.start)
                    .map(|member| member.name.as_str())
            })
            .collect::<Vec<_>>();
        assert!(resolved_accessors.contains(&"getName"));
        assert!(resolved_accessors.contains(&"setName"));

        let constructor = consumer
            .references
            .iter()
            .find(|reference| {
                reference.name == "Client"
                    && matches!(
                        reference.external_resolution,
                        Some(MemberResolution::Resolved(_))
                    )
            })
            .unwrap();
        assert_eq!(
            consumer
                .external_definition_at(constructor.range.bytes.start)
                .map(|member| member.kind),
            Some(SymbolKind::Constructor)
        );
    }

    #[test]
    fn external_type_provider_preserves_ambiguity_and_hides_private_members() {
        let ty = ExternalType {
            qualified_name: "demo.Service".into(),
            kind: ExternalTypeKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: Vec::new(),
        };
        assert_eq!(
            resolve_members(
                &FixtureTypeProvider(vec![ty.clone(), ty]),
                "demo.Service",
                "run",
                None
            ),
            MemberResolution::Ambiguous(Vec::new())
        );
        let provider = FixtureTypeProvider(vec![ExternalType {
            qualified_name: "demo.Private".into(),
            kind: ExternalTypeKind::Class,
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
            resolve_members(&provider, "demo.Private", "secret", None),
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
    fn static_import_alias_resolves_a_static_field_from_the_type_provider() {
        let provider = FixtureTypeProvider(vec![ExternalType {
            qualified_name: "demo.Util".into(),
            kind: ExternalTypeKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: vec![ExternalMember {
                name: "answer".into(),
                kind: SymbolKind::Field,
                declaring_type: "demo.Util".into(),
                type_name: Some("Integer".into()),
                signature: None,
                parameters: Vec::new(),
                visibility: MemberVisibility::Public,
                is_static: true,
            }],
        }]);
        let document = GroovyDocument::new(
            "import static demo.Util.answer as response\nclass Demo { def run() { println response } }\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &provider);
        assert!(model.imports.iter().any(|binding| {
            binding.is_static
                && !binding.is_wildcard
                && binding.name == "response"
                && binding.qualified_name == "demo.Util.answer"
        }));
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "response")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members))
                if members.len() == 1 && members[0].declaring_type == "demo.Util"
        ));
    }

    #[test]
    fn static_star_import_resolves_matching_static_members() {
        let provider = FixtureTypeProvider(vec![ExternalType {
            qualified_name: "demo.Util".into(),
            kind: ExternalTypeKind::Class,
            super_class: None,
            interfaces: Vec::new(),
            type_parameters: Vec::new(),
            members: vec![ExternalMember {
                name: "answer".into(),
                kind: SymbolKind::Field,
                declaring_type: "demo.Util".into(),
                type_name: Some("Integer".into()),
                signature: None,
                parameters: Vec::new(),
                visibility: MemberVisibility::Public,
                is_static: true,
            }],
        }]);
        let document = GroovyDocument::new(
            "import static demo.Util.*\nclass Demo { def run() { println answer } }\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &provider);
        assert!(model
            .imports
            .iter()
            .any(|binding| binding.is_static && binding.is_wildcard));
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "answer")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members)) if members.len() == 1
        ));
    }

    #[test]
    fn colliding_static_star_imports_remain_ambiguous() {
        let member = |owner: &str| ExternalMember {
            name: "answer".into(),
            kind: SymbolKind::Field,
            declaring_type: owner.into(),
            type_name: Some("Integer".into()),
            signature: None,
            parameters: Vec::new(),
            visibility: MemberVisibility::Public,
            is_static: true,
        };
        let provider = FixtureTypeProvider(vec![
            ExternalType {
                qualified_name: "demo.First".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![member("demo.First")],
            },
            ExternalType {
                qualified_name: "demo.Second".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![member("demo.Second")],
            },
        ]);
        let document = GroovyDocument::new(
            "import static demo.First.*\nimport static demo.Second.*\nclass Demo { def run() { println answer } }\n",
            PositionEncoding::Utf16,
        ).unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &provider);
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "answer")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Ambiguous(members)) if members.len() == 2
        ));
    }

    #[test]
    fn gdk_extensions_resolve_for_compatible_receivers_and_completion() {
        let index = WorkspaceIndex::default();
        let document = GroovyDocument::new(
            "def values = []\ndef collected = values.collect { it }\ndef name = 'abc'\ndef reversed = name.reverse()\ndef invalid = name.getText()\n",
            PositionEncoding::Utf16,
        ).unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &index);
        let collect = model
            .references
            .iter()
            .find(|reference| reference.name == "collect")
            .unwrap();
        assert!(matches!(
            &collect.external_resolution,
            Some(MemberResolution::Resolved(members))
                if members
                    .iter()
                    .any(|member| member.declaring_type.ends_with("DefaultGroovyMethods"))
        ));
        let reverse = model
            .references
            .iter()
            .find(|reference| reference.name == "reverse")
            .unwrap();
        assert!(matches!(
            &reverse.external_resolution,
            Some(MemberResolution::Resolved(members)) if members.len() == 1
        ));
        let unsupported = model
            .references
            .iter()
            .find(|reference| reference.name == "getText")
            .unwrap();
        assert!(matches!(
            &unsupported.external_resolution,
            Some(MemberResolution::Unknown)
        ));
        let string_members = members_of_type(&index, "String", Some(false));
        assert!(string_members.iter().any(|member| member.name == "reverse"));
        assert!(!string_members.iter().any(|member| member.name == "findAll"));
    }

    #[test]
    fn gdk_version_can_be_overridden_on_the_workspace_index() {
        let mut index = WorkspaceIndex::default();
        index.set_groovy_version(GroovyVersion::new(2, 3, 11));
        let list_members = members_of_type(&index, "List", Some(false));
        assert!(!list_members.iter().any(|member| member.name == "takeRight"));
        index.set_groovy_version(GroovyVersion::new(2, 4, 21));
        let list_members = members_of_type(&index, "List", Some(false));
        assert!(list_members.iter().any(|member| member.name == "takeRight"));
    }

    #[test]
    fn gdk_file_overloads_resolve_by_argument_count() {
        let index = WorkspaceIndex::default();
        let document = GroovyDocument::new(
            "File file = new File('example.txt')\nfile.getText()\nfile.getText('UTF-8')\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &index);
        let calls = model
            .references
            .iter()
            .filter(|reference| reference.name == "getText")
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().any(|reference| {
            matches!(
                &reference.external_resolution,
                Some(MemberResolution::Resolved(members))
                    if members.len() == 1 && members[0].parameters.is_empty()
            )
        }));
        assert!(calls.iter().any(|reference| {
            matches!(
                &reference.external_resolution,
                Some(MemberResolution::Resolved(members))
                    if members.len() == 1 && members[0].parameters.len() == 1
            )
        }));
    }

    #[test]
    fn gdk_generic_receiver_types_are_substituted_during_semantic_resolution() {
        let index = WorkspaceIndex::default();
        let document = GroovyDocument::new(
            "List<String> names = []\ndef matches = names.findAll { it.startsWith('a') }\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &index);
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "findAll")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members))
                if members.iter().any(|member| member.type_name.as_deref() == Some("java.util.List<String>"))
        ));
    }

    #[test]
    fn workspace_accepts_additional_extension_method_sources() {
        let mut index = WorkspaceIndex::default();
        let member = ext_method(
            "jenkinsHelper",
            "example.JenkinsExtensions",
            "jenkinsHelper()",
            "java.lang.String",
            false,
        );
        index.add_extension_method(ExtensionMethod {
            receiver_type: "java.lang.String".into(),
            member,
            since: GroovyVersion::new(2, 4, 0),
            until: None,
            provenance: "example.JenkinsExtensions".into(),
        });
        let document = GroovyDocument::new(
            "def value = 'x'\ndef result = value.jenkinsHelper()\n",
            PositionEncoding::Utf16,
        )
        .unwrap();
        let model = SemanticModel::analyze_with_provider(&document, &index);
        let reference = model
            .references
            .iter()
            .find(|reference| reference.name == "jenkinsHelper")
            .unwrap();
        assert!(matches!(
            &reference.external_resolution,
            Some(MemberResolution::Resolved(members))
                if members.len() == 1 && members[0].declaring_type == "example.JenkinsExtensions"
        ));
    }

    #[test]
    fn trait_inheritance_precedence_conflicts_and_generic_substitution_are_deterministic() {
        let trait_method = |name: &str, owner: &str, signature: &str, ty: &str| {
            ext_method(name, owner, signature, ty, false)
        };
        let provider = FixtureTypeProvider(vec![
            ExternalType {
                qualified_name: "demo.TraitA".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method("foo", "demo.TraitA", "foo()", "String")],
            },
            ExternalType {
                qualified_name: "demo.TraitB".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method("foo", "demo.TraitB", "foo()", "Integer")],
            },
            ExternalType {
                qualified_name: "demo.ParentTrait".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method(
                    "parent",
                    "demo.ParentTrait",
                    "parent()",
                    "String",
                )],
            },
            ExternalType {
                qualified_name: "demo.ChildTrait".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: vec!["demo.ParentTrait".into()],
                type_parameters: Vec::new(),
                members: vec![trait_method(
                    "child",
                    "demo.ChildTrait",
                    "child()",
                    "String",
                )],
            },
            ExternalType {
                qualified_name: "demo.WorkTrait".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method("work", "demo.WorkTrait", "work()", "Integer")],
            },
            ExternalType {
                qualified_name: "demo.JavaContract".into(),
                kind: ExternalTypeKind::Interface,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method(
                    "work",
                    "demo.JavaContract",
                    "work()",
                    "Boolean",
                )],
            },
            ExternalType {
                qualified_name: "demo.Base".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: Vec::new(),
                members: vec![trait_method("work", "demo.Base", "work()", "String")],
            },
            ExternalType {
                qualified_name: "demo.Implementor".into(),
                kind: ExternalTypeKind::Class,
                super_class: Some("demo.Base".into()),
                interfaces: vec![
                    "demo.WorkTrait".into(),
                    "demo.JavaContract".into(),
                    "demo.TraitA".into(),
                    "demo.TraitB".into(),
                    "demo.ChildTrait".into(),
                ],
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
            ExternalType {
                qualified_name: "demo.TraitOnly".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.WorkTrait".into(), "demo.JavaContract".into()],
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
            ExternalType {
                qualified_name: "demo.Override".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.TraitA".into(), "demo.TraitB".into()],
                type_parameters: Vec::new(),
                members: vec![trait_method("foo", "demo.Override", "foo()", "Boolean")],
            },
            ExternalType {
                qualified_name: "demo.GenericTrait".into(),
                kind: ExternalTypeKind::Trait,
                super_class: None,
                interfaces: Vec::new(),
                type_parameters: vec!["T".into()],
                members: vec![trait_method("value", "demo.GenericTrait", "value()", "T")],
            },
            ExternalType {
                qualified_name: "demo.StringBox".into(),
                kind: ExternalTypeKind::Class,
                super_class: None,
                interfaces: vec!["demo.GenericTrait<String>".into()],
                type_parameters: Vec::new(),
                members: Vec::new(),
            },
        ]);

        assert!(matches!(
            resolve_members(&provider, "demo.Implementor", "foo", Some(false)),
            MemberResolution::Ambiguous(members) if members.len() == 1
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Implementor", "parent", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "demo.ParentTrait"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Implementor", "work", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "demo.Base"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.TraitOnly", "work", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "demo.WorkTrait"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.Override", "foo", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "demo.Override"
        ));
        assert!(matches!(
            resolve_members(&provider, "demo.StringBox", "value", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].type_name.as_deref() == Some("String")
        ));
    }

    #[test]
    fn groovy_trait_properties_expose_inherited_accessors() {
        let mut index = WorkspaceIndex::default();
        let uri = "file:///workspace/Traits.groovy";
        index
            .update_source(
                uri,
                "trait Named { String name; boolean active }\nclass Person implements Named {}\n",
                PositionEncoding::Utf16,
            )
            .unwrap();
        assert!(matches!(
            resolve_members(&index, "Person", "name", Some(false)),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.kind == SymbolKind::Property && member.declaring_type == "Named")
        ));
        assert!(matches!(
            resolve_members(&index, "Person", "getName", Some(false)),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.declaring_type == "Named")
        ));
        assert!(matches!(
            resolve_members(&index, "Person", "setName", Some(false)),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.parameters.len() == 1)
        ));
        assert!(matches!(
            resolve_members(&index, "Person", "isActive", Some(false)),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.declaring_type == "Named")
        ));

        let mut conflicts = WorkspaceIndex::default();
        conflicts.update_source(
            "file:///workspace/TraitProperties.groovy",
            "trait First { String label }\ntrait Second { String label }\nclass Conflict implements First, Second {}\nclass Override implements First, Second { String label }\n",
            PositionEncoding::Utf16,
        ).unwrap();
        assert!(matches!(
            resolve_members(&conflicts, "Conflict", "label", Some(false)),
            MemberResolution::Ambiguous(_)
        ));
        assert!(matches!(
            resolve_members(&conflicts, "Override", "label", Some(false)),
            MemberResolution::Resolved(members)
                if members.len() == 1 && members[0].declaring_type == "Override"
        ));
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
    #[test]
    fn workspace_index_reanalyzes_dependents_when_a_type_changes_or_is_removed() {
        let mut index = WorkspaceIndex::default();
        index
            .update_source(
                "file:///workspace/Service.groovy",
                "class Service { void deploy() {} }",
                PositionEncoding::Utf16,
            )
            .unwrap();
        index
            .update_source(
                "file:///workspace/Consumer.groovy",
                "class Consumer { void run() { Service service = new Service(); service.deploy() } }",
                PositionEncoding::Utf16,
            )
            .unwrap();

        let resolved = index
            .model("file:///workspace/Consumer.groovy")
            .unwrap()
            .references
            .iter()
            .find(|reference| reference.name == "deploy")
            .unwrap();
        assert!(matches!(
            resolved.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(_))
        ));

        index
            .update_source(
                "file:///workspace/Service.groovy",
                "class Service { void shutdown() {} }",
                PositionEncoding::Utf16,
            )
            .unwrap();
        let updated = index
            .model("file:///workspace/Consumer.groovy")
            .unwrap()
            .references
            .iter()
            .find(|reference| reference.name == "deploy")
            .unwrap();
        assert!(!matches!(
            updated.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(_))
        ));

        index.remove("file:///workspace/Service.groovy");
        let removed = index
            .model("file:///workspace/Consumer.groovy")
            .unwrap()
            .references
            .iter()
            .find(|reference| reference.name == "deploy")
            .unwrap();
        assert!(!matches!(
            removed.external_resolution.as_ref(),
            Some(MemberResolution::Resolved(_))
        ));
    }
}
