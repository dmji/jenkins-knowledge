//! Read-only adapter from a validated Jenkins Knowledge Package to Groovy semantic lookup.
use crate::{
    ExternalMember, ExternalType, ExternalTypeKind, MemberResolution, MemberVisibility, Parameter,
    ReferenceKind, SymbolKind, TypeProvider,
};
use jenkins_runtime::Runtime;
use serde_json::Value;
use std::collections::HashMap;

/// Indexed catalog symbol and source metadata. Raw catalog fields are retained so
/// confidence, evidence, availability, execution constraints and provenance are not lost.
#[derive(Clone, Debug)]
pub struct KnowledgePackageIndex {
    profile: String,
    types: HashMap<String, Vec<ExternalType>>,
    unqualified: HashMap<String, Vec<ExternalMember>>,
    symbols: Vec<Value>,
    sources: HashMap<String, Value>,
    source_paths: HashMap<(String, String), String>,
}

impl KnowledgePackageIndex {
    pub fn from_runtime(runtime: &Runtime) -> Self {
        let sources = runtime
            .sources()
            .iter()
            .filter_map(|source| {
                source["id"]
                    .as_str()
                    .map(|id| (id.to_owned(), source.clone()))
            })
            .collect();
        let source_paths = runtime.manifest()["sourceFiles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| {
                Some((
                    (
                        file["sourceId"].as_str()?.to_owned(),
                        file["relativePath"].as_str()?.to_owned(),
                    ),
                    {
                        let path = std::path::PathBuf::from(file["path"].as_str()?);
                        if path.is_absolute() {
                            path.to_string_lossy().into_owned()
                        } else {
                            runtime
                                .package_root()
                                .join(path)
                                .to_string_lossy()
                                .into_owned()
                        }
                    },
                ))
            })
            .collect();
        let symbols = runtime.symbols().to_vec();
        let mut index = Self {
            profile: runtime.profile().to_owned(),
            types: HashMap::new(),
            unqualified: HashMap::new(),
            symbols,
            sources,
            source_paths,
        };
        index.build_types();
        index.build_unqualified();
        index
    }

    pub fn profile(&self) -> &str {
        &self.profile
    }

    /// Catalog entries with this exact name, retaining the original evidence fields.
    pub fn symbols_named(&self, name: &str) -> Vec<&Value> {
        self.symbols
            .iter()
            .filter(|symbol| symbol["name"].as_str() == Some(name))
            .collect()
    }

    /// Whether catalog evidence explicitly marks a symbol as verified.
    pub fn symbol_is_verified(&self, symbol: &Value) -> bool {
        symbol["confidence"].as_str() == Some("verified")
    }

    pub fn symbol_details(&self, id: &str) -> Option<Value> {
        self.symbols
            .iter()
            .find(|symbol| symbol["id"].as_str() == Some(id))
            .cloned()
    }

    pub fn source_name_for_symbol(&self, id: &str) -> Option<&str> {
        let symbol = self
            .symbols
            .iter()
            .find(|symbol| symbol["id"].as_str() == Some(id))?;
        let source_id = symbol["sourceId"].as_str()?;
        self.sources.get(source_id)?["name"].as_str()
    }

    pub fn metadata_for_type(&self, name: &str) -> Option<&Value> {
        self.symbols.iter().find(|symbol| {
            symbol["kind"] == "class"
                && (symbol["name"].as_str() == Some(name)
                    || symbol["namespace"].as_str() == Some(name)
                    || symbol["qualifiedName"].as_str() == Some(name)
                    || symbol["provenance"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .any(|location| {
                            location == name || location.split(':').next() == Some(name)
                        }))
        })
    }

    pub fn source_for_type(&self, name: &str) -> Option<(String, String, Option<usize>)> {
        let symbol = self.metadata_for_type(name)?;
        self.source_for_symbol(symbol["id"].as_str()?)
    }

    pub fn source_for_symbol(&self, id: &str) -> Option<(String, String, Option<usize>)> {
        let symbol = self
            .symbols
            .iter()
            .find(|symbol| symbol["id"].as_str() == Some(id))?;
        let source_id = symbol["sourceId"].as_str()?;
        let source = self.sources.get(source_id)?;
        let provenance = symbol["provenance"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .next()?;
        let (relative_path, line) = provenance
            .rsplit_once(':')
            .and_then(|(path, suffix)| {
                suffix
                    .split_whitespace()
                    .next()?
                    .parse::<usize>()
                    .ok()
                    .map(|line| (path, Some(line)))
            })
            .unwrap_or((provenance, None));
        let path = self
            .source_paths
            .get(&(source_id.to_owned(), relative_path.to_owned()))?
            .clone();
        Some((
            path,
            source["kind"].as_str().unwrap_or("unknown").to_owned(),
            line,
        ))
    }

    /// Unqualified Pipeline steps, globals and catalog methods for semantic resolution.
    pub fn unqualified_members(&self) -> Vec<ExternalMember> {
        let mut members = self
            .unqualified
            .values()
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        members.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.signature.cmp(&right.signature))
                .then_with(|| left.declaring_type.cmp(&right.declaring_type))
        });
        members
    }

    pub fn member_allowed_in_context(
        &self,
        member: &ExternalMember,
        contexts: &[String],
        kinds: &[String],
    ) -> bool {
        let Some(symbol) = self.metadata_for_member(member) else {
            return true;
        };
        let kind = symbol["kind"].as_str().unwrap_or_default();
        if kind == "method"
            && !member.declaring_type.starts_with("Jenkins Pipeline DSL")
            && !member.declaring_type.starts_with("Shared Library:")
            && !member.declaring_type.starts_with("Jenkins Knowledge:")
        {
            return true;
        }
        let unqualified_library_method = kind == "method"
            && (member.declaring_type.starts_with("Shared Library:")
                || member.declaring_type.starts_with("Jenkins Knowledge:"));
        if !kinds.is_empty()
            && !kinds.iter().any(|candidate| candidate == kind)
            && !(kind == "step" && kinds.iter().any(|candidate| candidate == "step"))
            && !(unqualified_library_method
                && kinds.iter().any(|candidate| candidate == "global-variable"))
        {
            return false;
        }
        let declared = symbol["contexts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if declared.is_empty() || contexts.is_empty() {
            return true;
        }
        declared
            .iter()
            .any(|context| contexts.iter().any(|current| current == context))
            || (kind == "step" && contexts.iter().any(|context| context == "scripted"))
    }

    pub fn unqualified_members_for_context(
        &self,
        contexts: &[String],
        kinds: &[String],
    ) -> Vec<ExternalMember> {
        self.unqualified_members()
            .into_iter()
            .filter(|member| self.member_allowed_in_context(member, contexts, kinds))
            .collect()
    }

    pub fn metadata_for_member(&self, member: &ExternalMember) -> Option<&Value> {
        self.symbols
            .iter()
            .find(|symbol| {
                symbol["kind"] != "global-variable"
                    && Self::symbol_matches_member_owner(symbol, member)
                    && member.signature.as_deref().is_none_or(|signature| {
                        symbol["signature"].as_str() == Some(signature)
                            || symbol["overloads"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .any(|value| value.as_str() == Some(signature))
                    })
            })
            .or_else(|| {
                self.symbols.iter().find(|symbol| {
                    symbol["kind"] == "global-variable"
                        && member.kind == SymbolKind::Method
                        && Self::symbol_matches_member_owner(symbol, member)
                })
            })
    }

    fn symbol_matches_member_owner(symbol: &Value, member: &ExternalMember) -> bool {
        symbol["name"].as_str() == Some(member.name.as_str())
            && (symbol["declaringClass"].as_str() == Some(member.declaring_type.as_str())
                || symbol["namespace"].as_str() == Some(member.declaring_type.as_str())
                || member
                    .declaring_type
                    .strip_prefix("Jenkins Pipeline DSL:")
                    .is_some_and(|id| symbol["sourceId"].as_str() == Some(id))
                || member
                    .declaring_type
                    .strip_prefix("Shared Library:")
                    .and_then(|value| value.split(':').next())
                    .is_some_and(|id| symbol["sourceId"].as_str() == Some(id))
                || member
                    .declaring_type
                    .strip_prefix("Jenkins Knowledge:")
                    .and_then(|value| value.split(':').next())
                    .is_some_and(|id| symbol["sourceId"].as_str() == Some(id)))
    }

    fn metadata_for_global_variable(&self, member: &ExternalMember) -> Option<&Value> {
        self.symbols.iter().find(|symbol| {
            symbol["kind"] == "global-variable"
                && Self::symbol_matches_member_owner(symbol, member)
        })
    }

    pub fn source_for_member(
        &self,
        member: &ExternalMember,
    ) -> Option<(String, String, Option<usize>)> {
        let symbol = self.metadata_for_member(member)?;
        self.source_for_symbol(symbol["id"].as_str()?)
    }

    fn from_catalog(profile: &str, catalog: Value) -> Self {
        let sources = catalog["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|source| {
                source["id"]
                    .as_str()
                    .map(|id| (id.to_owned(), source.clone()))
            })
            .collect();
        let mut index = Self {
            profile: profile.to_owned(),
            types: HashMap::new(),
            unqualified: HashMap::new(),
            symbols: catalog["symbols"].as_array().cloned().unwrap_or_default(),
            sources,
            source_paths: HashMap::new(),
        };
        index.build_types();
        index.build_unqualified();
        index
    }

    fn build_unqualified(&mut self) {
        let symbols = self.symbols.clone();
        for symbol in &symbols {
            let kind = symbol["kind"].as_str().unwrap_or_default();
            if !matches!(kind, "step" | "global-variable" | "declarative-directive")
                && !(kind == "method"
                    && symbol["namespace"].is_null()
                    && symbol["declaringClass"].is_null())
            {
                continue;
            }
            if symbol["availability"]["status"] == "unavailable" {
                continue;
            }
            if let Some(member) = self.member_from_symbol(symbol, None) {
                self.unqualified
                    .entry(member.name.clone())
                    .or_default()
                    .push(member);
            }
        }
        for members in self.unqualified.values_mut() {
            members.sort_by(|left, right| {
                left.signature
                    .cmp(&right.signature)
                    .then_with(|| left.declaring_type.cmp(&right.declaring_type))
            });
        }
    }

    fn build_types(&mut self) {
        let classes = self
            .symbols
            .iter()
            .filter(|symbol| symbol["kind"] == "class")
            .cloned()
            .collect::<Vec<_>>();
        for class in classes {
            let name = class["name"].as_str().unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let provenance_name = class["provenance"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .find(|value| value.contains('.') && !value.contains('/') && !value.contains(':'));
            let qualified_name = class["namespace"]
                .as_str()
                .or_else(|| class["qualifiedName"].as_str())
                .or(provenance_name)
                .unwrap_or(name)
                .to_owned();
            let members = self
                .symbols
                .iter()
                .filter_map(|symbol| {
                    let owner = symbol["declaringClass"]
                        .as_str()
                        .or_else(|| symbol["namespace"].as_str())?;
                    if owner != qualified_name && owner != name {
                        return None;
                    }
                    self.member_from_symbol(symbol, Some(&qualified_name))
                })
                .chain(
                    class["properties"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|property| {
                            let mut property = property.clone();
                            if let Some(object) = property.as_object_mut() {
                                object.insert("kind".into(), Value::String("property".into()));
                                object.insert("sourceId".into(), class["sourceId"].clone());
                                object.insert(
                                    "declaringClass".into(),
                                    Value::String(qualified_name.clone()),
                                );
                                object.insert("provenance".into(), class["provenance"].clone());
                                object.insert("confidence".into(), class["confidence"].clone());
                                object.insert("evidence".into(), class["evidence"].clone());
                            }
                            self.member_from_symbol(&property, Some(&qualified_name))
                        }),
                )
                .collect::<Vec<_>>();
            let declaration = class["signature"].as_str().unwrap_or_default();
            let declared_super = declaration
                .split_once("extends ")
                .map(|(_, rest)| {
                    rest.split(" implements ")
                        .next()
                        .unwrap_or(rest)
                        .trim()
                        .to_owned()
                })
                .filter(|name| !name.is_empty());
            let declared_interfaces = declaration
                .split_once("implements ")
                .map(|(_, rest)| {
                    rest.split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let interfaces = class["interfaces"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or(declared_interfaces);
            let ty = ExternalType {
                qualified_name: qualified_name.clone(),
                kind: match class["typeKind"].as_str() {
                    Some("interface") => ExternalTypeKind::Interface,
                    Some("enum") => ExternalTypeKind::Enum,
                    Some("trait") => ExternalTypeKind::Trait,
                    Some("record") => ExternalTypeKind::Record,
                    _ => ExternalTypeKind::Class,
                },
                super_class: class["superClass"]
                    .as_str()
                    .map(str::to_owned)
                    .or(declared_super),
                interfaces,
                type_parameters: class["typeParameters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                members,
            };
            self.types
                .entry(name.to_owned())
                .or_default()
                .push(ty.clone());
            self.types.entry(qualified_name).or_default().push(ty);
        }
    }

    fn member_from_symbol(&self, symbol: &Value, owner: Option<&str>) -> Option<ExternalMember> {
        let name = symbol["name"].as_str()?.to_owned();
        let catalog_kind = symbol["kind"].as_str().unwrap_or_default();
        let source_id = symbol["sourceId"].as_str().unwrap_or("catalog");
        let source_kind = self
            .sources
            .get(source_id)
            .and_then(|source| source["kind"].as_str())
            .unwrap_or_default();
        let global_script = catalog_kind == "global-variable"
            && source_kind == "shared-library"
            && symbol["provenance"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(|path| path.starts_with("vars/"));
        let kind = match catalog_kind {
            "class" => return None,
            "property" => SymbolKind::Property,
            "global-variable" if !global_script => SymbolKind::Property,
            "step" | "global-variable" | "declarative-directive" | "method" => SymbolKind::Method,
            _ => SymbolKind::Field,
        };
        let source_name = self
            .sources
            .get(source_id)
            .and_then(|source| source["name"].as_str())
            .unwrap_or(source_id);
        let global_call = if global_script {
            self.symbols.iter().find(|candidate| {
                candidate["kind"] == "method"
                    && candidate["name"] == "call"
                    && candidate["namespace"].as_str() == Some(name.as_str())
                    && candidate["sourceId"].as_str() == Some(source_id)
            })
        } else {
            None
        };
        let declaring_type = owner
            .map(str::to_owned)
            .or_else(|| {
                symbol["declaringClass"]
                    .as_str()
                    .or_else(|| symbol["namespace"].as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| {
                if catalog_kind == "step" || catalog_kind == "declarative-directive" {
                    format!("Jenkins Pipeline DSL:{source_id}")
                } else if source_kind == "shared-library" {
                    format!("Shared Library:{source_id}:{source_name}")
                } else {
                    format!("Jenkins Knowledge:{source_id}:{source_name}")
                }
            });
        let parameters: Vec<Parameter> = symbol["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|parameter| Parameter {
                name: parameter["name"].as_str().unwrap_or("arg").to_owned(),
                type_name: parameter["type"]
                    .as_str()
                    .or_else(|| parameter["genericType"].as_str())
                    .map(str::to_owned),
                required: parameter["required"].as_bool().unwrap_or(false),
                varargs: parameter["varargs"].as_bool().unwrap_or(false)
                    || symbol["varargs"].as_bool().unwrap_or(false),
            })
            .collect();
        let modifiers = symbol["modifiers"].as_str().unwrap_or_default();
        let visibility = if modifiers.contains("private") {
            MemberVisibility::Private
        } else if modifiers.contains("protected") {
            MemberVisibility::Protected
        } else {
            MemberVisibility::Public
        };
        Some(ExternalMember {
            name,
            kind,
            declaring_type,
            type_name: symbol["returnType"]
                .as_str()
                .or_else(|| symbol["type"].as_str())
                .map(str::to_owned),
            signature: symbol["signature"]
                .as_str()
                .or_else(|| global_call.and_then(|call| call["signature"].as_str()))
                .map(str::to_owned),
            parameters: if global_script && parameters.is_empty() {
                global_call
                    .and_then(|call| call["parameters"].as_array())
                    .into_iter()
                    .flatten()
                    .map(|parameter| Parameter {
                        name: parameter["name"].as_str().unwrap_or("arg").to_owned(),
                        type_name: parameter["type"]
                            .as_str()
                            .or_else(|| parameter["genericType"].as_str())
                            .map(str::to_owned),
                        required: parameter["required"].as_bool().unwrap_or(false),
                        varargs: parameter["varargs"].as_bool().unwrap_or(false),
                    })
                    .collect()
            } else {
                parameters
            },
            visibility,
            is_static: modifiers
                .split_whitespace()
                .any(|modifier| modifier == "static"),
        })
    }
}

impl TypeProvider for KnowledgePackageIndex {
    fn find_type(&self, name: &str) -> Vec<ExternalType> {
        self.types.get(name).cloned().unwrap_or_default()
    }

    fn resolve_unqualified(
        &self,
        name: &str,
        kind: ReferenceKind,
        _argument_count: Option<usize>,
        _argument_types: &[Option<String>],
    ) -> MemberResolution {
        let members = self.unqualified.get(name).cloned().unwrap_or_default();
        let members = match kind {
            ReferenceKind::MethodCall => members
                .into_iter()
                .filter(|member| member.kind.is_callable())
                .collect::<Vec<_>>(),
            ReferenceKind::Variable => members
                .into_iter()
                .filter(|member| {
                    self.metadata_for_global_variable(member).is_some()
                })
                .map(|mut member| {
                    member.kind = SymbolKind::Property;
                    member
                })
                .collect::<Vec<_>>(),
            ReferenceKind::Type => Vec::new(),
        };
        match members.len() {
            0 => MemberResolution::Unknown,
            _ => MemberResolution::Resolved(members),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture_index() -> KnowledgePackageIndex {
        let catalog: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/catalog-valid.json"))
                .unwrap();
        KnowledgePackageIndex::from_catalog("fixture", catalog)
    }

    #[test]
    fn indexes_catalog_classes_by_simple_and_provenance_names() {
        let index = fixture_index();
        let qualified = "org.jenkinsci.plugins.workflow.steps.durable_task.ShellStep";
        assert_eq!(index.find_type("ShellStep").len(), 1);
        assert_eq!(index.find_type(qualified).len(), 1);
        assert!(index.metadata_for_type(qualified).is_some());
    }

    #[test]
    fn catalog_pipeline_steps_and_globals_are_unqualified_symbols() {
        let index = fixture_index();
        assert!(
            matches!(index.resolve_unqualified("sh", ReferenceKind::MethodCall, Some(1), &[]), MemberResolution::Resolved(members)
            if members.iter().any(|member| member.kind == SymbolKind::Method))
        );
    }

    #[test]
    fn distinguishes_callable_shared_library_globals_from_global_value_reads() {
        let index = fixture_index();
        assert!(matches!(
            index.resolve_unqualified("deployApp", ReferenceKind::MethodCall, Some(1), &[]),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.kind == SymbolKind::Method)
        ));
        assert!(matches!(
            index.resolve_unqualified("deployApp", ReferenceKind::Variable, None, &[]),
            MemberResolution::Resolved(members)
                if members.iter().any(|member| member.kind == SymbolKind::Property)
        ));
    }

    #[test]
    fn filters_unqualified_symbols_by_declared_context_and_kind() {
        let index = fixture_index();
        let pipeline = vec!["pipeline".to_owned()];
        let scripted = vec!["pipeline".to_owned(), "scripted".to_owned()];
        let steps = vec!["pipeline".to_owned(), "steps".to_owned()];
        let step_kinds = vec!["step".to_owned(), "global-variable".to_owned()];
        let directive_kinds = vec!["declarative-directive".to_owned()];
        assert!(!index
            .unqualified_members_for_context(&pipeline, &step_kinds)
            .iter()
            .any(|member| member.name == "sh"));
        assert!(index
            .unqualified_members_for_context(&scripted, &step_kinds)
            .iter()
            .any(|member| member.name == "sh"));
        assert!(index
            .unqualified_members_for_context(&steps, &step_kinds)
            .iter()
            .any(|member| member.name == "sh"));
        assert!(index
            .unqualified_members_for_context(&pipeline, &directive_kinds)
            .iter()
            .any(|member| member.name == "agent"));
    }

    #[test]
    fn retains_catalog_evidence_and_availability() {
        let index = fixture_index();
        let symbol = index.symbols_named("sh").into_iter().next().unwrap();
        assert_eq!(symbol["confidence"].as_str(), Some("verified"));
        assert_eq!(symbol["availability"]["status"].as_str(), Some("available"));
        assert!(!symbol["evidence"].as_array().unwrap().is_empty());
    }
}
