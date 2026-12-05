//! Versioned, declaration-only Groovy JDK extension method metadata.
//!
//! The index models the receiver-first static helper convention used by Groovy
//! extension modules. It never loads helper classes or executes Groovy code.

use crate::{
    ExternalMember, MemberVisibility, Parameter, SymbolKind,
};
use std::{collections::HashSet, fs, path::{Path, PathBuf}};

/// Groovy language version used to select compatible GDK declarations.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct GroovyVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
}

impl GroovyVersion {
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self { major, minor, patch }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let mut parts = value.split('.');
        Some(Self {
            major: parts.next()?.parse().ok()?,
            minor: parts.next()?.parse().ok()?,
            patch: parts.next().unwrap_or("0").parse().ok()?,
        })
    }
}

/// A receiver-aware extension declaration that can also be supplied by
/// Jenkins-specific semantic sources.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtensionMethod {
    pub receiver_type: String,
    pub member: ExternalMember,
    pub since: GroovyVersion,
    pub until: Option<GroovyVersion>,
    pub provenance: String,
}

impl ExtensionMethod {
    pub fn available_in(&self, version: GroovyVersion) -> bool {
        version >= self.since && self.until.is_none_or(|until| version <= until)
    }
}

/// Bounded GDK metadata for one Groovy compatibility target.
#[derive(Clone, Debug)]
pub struct GdkIndex {
    version: GroovyVersion,
    methods: Vec<ExtensionMethod>,
}

impl Default for GdkIndex {
    fn default() -> Self {
        Self::new(GroovyVersion::new(2, 4, 21))
    }
}

impl GdkIndex {
    pub fn new(version: GroovyVersion) -> Self {
        Self {
            version,
            methods: builtin_methods(),
        }
    }

    pub fn version(&self) -> GroovyVersion {
        self.version
    }

    pub fn set_version(&mut self, version: GroovyVersion) {
        self.version = version;
    }

    /// Add extension metadata from another semantic source without coupling
    /// the core analyzer to Jenkins or a Groovy runtime.
    pub fn add_extension_method(&mut self, method: ExtensionMethod) {
        self.methods.push(method);
    }

    /// Materialize a declaration-only helper stub for IDE navigation.
    pub fn materialize_definition_stub(
        &self,
        root: &Path,
        member: &ExternalMember,
    ) -> Result<Option<(PathBuf, u32)>, String> {
        let Some(target) = self.methods.iter().find(|method| {
            method.available_in(self.version)
                && method.member.declaring_type == member.declaring_type
                && method.member.name == member.name
                && method.member.signature == member.signature
        }) else {
            return Ok(None);
        };
        let mut relative = PathBuf::new();
        for segment in target.provenance.split('.') {
            relative.push(sanitize_segment(segment));
        }
        relative.set_extension("java");
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let helper = target.provenance.rsplit('.').next().unwrap_or("GroovyExtensions");
        let package = target.provenance.rsplit_once('.').map(|(package, _)| package);
        let mut lines = Vec::new();
        if let Some(package) = package {
            lines.push(format!("package {package};"));
            lines.push(String::new());
        }
        lines.push(format!("public class {helper} {{"));
        let mut target_line = 0u32;
        for extension in self.methods.iter().filter(|method| {
            method.available_in(self.version) && method.provenance == target.provenance
        }) {
            let member = &extension.member;
            let line = lines.len() as u32;
            let receiver = java_stub_type(&extension.receiver_type);
            let mut parameters = vec![format!("{receiver} self")];
            parameters.extend(member.parameters.iter().map(|parameter| {
                format!(
                    "{} {}",
                    java_stub_type(parameter.type_name.as_deref().unwrap_or("java.lang.Object")),
                    sanitize_segment(&parameter.name),
                )
            }));
            let return_type = member.type_name.as_deref().unwrap_or("void");
            let body = if return_type == "void" {
                "{}".to_owned()
            } else {
                format!("{{ return {}; }}", java_stub_default(return_type))
            };
            lines.push(format!(
                "    public static {} {}({}) {}",
                java_stub_type(return_type),
                member.name,
                parameters.join(", "),
                body,
            ));
            if member.name == target.member.name && member.signature == target.member.signature {
                target_line = line;
            }
        }
        lines.push("}".to_owned());
        fs::write(&path, lines.join("\n") + "\n").map_err(|error| error.to_string())?;
        Ok(Some((path, target_line)))
    }

    pub fn extension_methods(&self, receiver_types: &[String]) -> Vec<ExternalMember> {
        let receivers = receiver_types.iter().map(|name| {
            let (root, arguments) = super::parse_type_reference(name);
            (receiver_aliases(&root).into_iter().collect::<HashSet<_>>(), arguments)
        }).collect::<Vec<_>>();
        let mut members = self.methods.iter()
            .filter(|method| method.available_in(self.version))
            .filter_map(|method| {
                let (target, parameters) = super::parse_type_reference(&method.receiver_type);
                let (_, arguments) = receivers.iter()
                    .find(|(aliases, _)| aliases.contains(&target))?;
                let substitutions = parameters.iter().cloned()
                    .zip(arguments.iter().cloned())
                    .collect::<std::collections::HashMap<_, _>>();
                let mut member = method.member.clone();
                member.type_name = member.type_name.as_deref()
                    .map(|name| super::substitute_type(name, &substitutions));
                for parameter in &mut member.parameters {
                    parameter.type_name = parameter.type_name.as_deref()
                        .map(|name| super::substitute_type(name, &substitutions));
                }
                Some(member)
            })
            .collect::<Vec<_>>();
        members.sort_by(|left, right| {
            left.name.cmp(&right.name)
                .then_with(|| left.signature.cmp(&right.signature))
                .then_with(|| left.declaring_type.cmp(&right.declaring_type))
        });
        members.dedup_by(|left, right| {
            left.name == right.name
                && left.signature == right.signature
                && left.declaring_type == right.declaring_type
        });
        members
    }
}


fn sanitize_segment(value: &str) -> String {
    value.chars()
        .map(|character| if character.is_ascii_alphanumeric() || matches!(character, '_' | '
    let name = name.split('<').next().unwrap_or(name).trim();
    let simple = name.rsplit('.').next().unwrap_or(name);
    let mut aliases = vec![name.to_owned()];
    let parents: &[&str] = match simple {
        "String" => &["java.lang.String", "java.lang.CharSequence"],
        "GString" => &["groovy.lang.GString", "java.lang.CharSequence"],
        "ArrayList" | "LinkedList" | "List" => &[
            "java.util.List", "java.util.Collection", "java.lang.Iterable",
        ],
        "HashSet" | "LinkedHashSet" | "TreeSet" | "Set" => &[
            "java.util.Set", "java.util.Collection", "java.lang.Iterable",
        ],
        "Collection" => &["java.util.Collection", "java.lang.Iterable"],
        "Iterable" => &["java.lang.Iterable"],
        "HashMap" | "LinkedHashMap" | "TreeMap" | "Map" => &["java.util.Map"],
        "File" => &["java.io.File"],
        "URL" => &["java.net.URL"],
        _ => &[],
    };
    aliases.extend(parents.iter().map(|parent| (*parent).to_owned()));
    aliases
}

fn member(
    receiver: &str,
    name: &str,
    return_type: &str,
    parameters: &[(&str, &str)],
    helper: &str,
    since: GroovyVersion,
) -> ExtensionMethod {
    let parameters = parameters.iter().map(|(name, type_name)| Parameter {
        name: (*name).to_owned(),
        type_name: Some((*type_name).to_owned()),
        required: true,
        varargs: false,
    }).collect::<Vec<_>>();
    let signature = format!(
        "{}({})",
        name,
        parameters.iter().map(|parameter| {
            format!("{} {}", parameter.type_name.as_deref().unwrap_or("def"), parameter.name)
        }).collect::<Vec<_>>().join(", ")
    );
    ExtensionMethod {
        receiver_type: receiver.to_owned(),
        member: ExternalMember {
            name: name.to_owned(),
            kind: SymbolKind::Method,
            declaring_type: helper.to_owned(),
            type_name: Some(return_type.to_owned()),
            signature: Some(signature),
            parameters,
            visibility: MemberVisibility::Public,
            is_static: false,
        },
        since,
        until: None,
        provenance: helper.to_owned(),
    }
}

fn builtin_methods() -> Vec<ExtensionMethod> {
    let v1 = GroovyVersion::new(1, 0, 0);
    let v187 = GroovyVersion::new(1, 8, 7);
    let v24 = GroovyVersion::new(2, 4, 0);
    let dgm = "org.codehaus.groovy.runtime.DefaultGroovyMethods";
    let rgm = "org.codehaus.groovy.runtime.ResourceGroovyMethods";
    vec![
        member("java.lang.Iterable<T>", "each", "java.lang.Iterable<T>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "collect", "java.util.List<R>", &[("closure", "groovy.lang.Closure<R>")], dgm, v1),
        member("java.lang.Iterable", "find", "T", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "findAll", "java.util.List<T>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "any", "boolean", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "every", "boolean", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "takeWhile", "java.util.Collection<T>", &[("condition", "groovy.lang.Closure")], dgm, v187),
        member("java.lang.Iterable", "takeRight", "java.util.Collection<T>", &[("count", "int")], dgm, v24),
        member("java.util.Map<K,V>", "each", "java.util.Map<K,V>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.util.Map", "find", "java.util.Map.Entry<K,V>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.util.Map", "findAll", "java.util.Map<K,V>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.util.Map", "collect", "java.util.List<R>", &[("closure", "groovy.lang.Closure<R>")], dgm, v1),
        member("java.util.Map", "any", "boolean", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.util.Map", "every", "boolean", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.CharSequence", "reverse", "java.lang.String", &[], dgm, v1),
        member("java.lang.CharSequence", "tokenize", "java.util.List<java.lang.String>", &[], dgm, v1),
        member("java.lang.CharSequence", "toBigDecimal", "java.math.BigDecimal", &[], dgm, v1),
        member("java.io.File", "getText", "java.lang.String", &[("charset", "java.lang.String")], rgm, v1),
        member("java.io.File", "readLines", "java.util.List<java.lang.String>", &[], rgm, v1),
        member("java.io.File", "eachLine", "java.lang.Object", &[("closure", "groovy.lang.Closure")], rgm, v1),
        member("java.io.File", "write", "void", &[("text", "java.lang.String")], rgm, v1),
        member("java.net.URL", "getText", "java.lang.String", &[], rgm, v1),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdk_methods_are_receiver_specific_and_version_bounded() {
        let old = GdkIndex::new(GroovyVersion::new(2, 3, 11));
        let current = GdkIndex::new(GroovyVersion::new(2, 4, 21));
        assert!(!old.extension_methods(&["List".into()]).iter().any(|method| method.name == "takeRight"));
        assert!(current.extension_methods(&["List".into()]).iter().any(|method| method.name == "takeRight"));
        assert!(!current.extension_methods(&["java.io.File".into()]).iter().any(|method| method.name == "reverse"));
        let generic = current.extension_methods(&["List<String>".into()]);
        assert!(generic.iter().any(|method| {
            method.name == "findAll"
                && method.type_name.as_deref() == Some("java.util.List<String>")
        }));
    }

    #[test]
    fn gdk_index_accepts_external_semantic_sources() {
        let mut index = GdkIndex::default();
        index.add_extension_method(member(
            "java.lang.String",
            "jenkinsHelper",
            "java.lang.String",
            &[],
            "Jenkins Extension: Example",
            GroovyVersion::new(2, 4, 0),
        ));
        assert!(index.extension_methods(&["String".into()]).iter().any(|method| {
            method.name == "jenkinsHelper"
                && method.declaring_type == "Jenkins Extension: Example"
        }));
    }

    #[test]
    #[test]
    fn materializes_helper_source_for_gdk_navigation() {
        let index = GdkIndex::default();
        let member = index
            .extension_methods(&["List".into()])
            .into_iter()
            .find(|member| member.name == "collect")
            .unwrap();
        let root = std::env::temp_dir()
            .join(format!("jenkins-knowledge-gdk-{}", std::process::id()));
        let (path, line) = index
            .materialize_definition_stub(&root, &member)
            .unwrap()
            .unwrap();
        let source = fs::read_to_string(&path).unwrap();
        assert!(source.contains("class DefaultGroovyMethods"));
        assert!(source.contains("static java.util.List collect"));
        assert!(source.lines().nth(line as usize).unwrap().contains("collect"));
        let _ = fs::remove_dir_all(root);
    }

    fn parses_groovy_versions() {
        assert_eq!(GroovyVersion::parse("2.4.21"), Some(GroovyVersion::new(2, 4, 21)));
        assert_eq!(GroovyVersion::parse("4.0"), Some(GroovyVersion::new(4, 0, 0)));
        assert_eq!(GroovyVersion::parse("invalid"), None);
    }
}
) { character } else { '_' })
        .collect()
}

fn java_stub_type(value: &str) -> String {
    let value = value.trim();
    if value.contains('<') {
        return value.split('<').next().unwrap_or("java.lang.Object").to_owned();
    }
    if value.len() == 1 && value.chars().all(|character| character.is_ascii_uppercase()) {
        return "java.lang.Object".to_owned();
    }
    value.to_owned()
}

fn java_stub_default(value: &str) -> &'static str {
    match value {
        "void" => "",
        "boolean" => "false",
        "byte" | "short" | "int" | "long" | "float" | "double" => "0",
        "char" => "'\\0'",
        _ => "null",
    }
}

fn receiver_aliases(name: &str) -> Vec<String> {
    let name = name.split('<').next().unwrap_or(name).trim();
    let simple = name.rsplit('.').next().unwrap_or(name);
    let mut aliases = vec![name.to_owned()];
    let parents: &[&str] = match simple {
        "String" => &["java.lang.String", "java.lang.CharSequence"],
        "GString" => &["groovy.lang.GString", "java.lang.CharSequence"],
        "ArrayList" | "LinkedList" | "List" => &[
            "java.util.List", "java.util.Collection", "java.lang.Iterable",
        ],
        "HashSet" | "LinkedHashSet" | "TreeSet" | "Set" => &[
            "java.util.Set", "java.util.Collection", "java.lang.Iterable",
        ],
        "Collection" => &["java.util.Collection", "java.lang.Iterable"],
        "Iterable" => &["java.lang.Iterable"],
        "HashMap" | "LinkedHashMap" | "TreeMap" | "Map" => &["java.util.Map"],
        "File" => &["java.io.File"],
        "URL" => &["java.net.URL"],
        _ => &[],
    };
    aliases.extend(parents.iter().map(|parent| (*parent).to_owned()));
    aliases
}

fn member(
    receiver: &str,
    name: &str,
    return_type: &str,
    parameters: &[(&str, &str)],
    helper: &str,
    since: GroovyVersion,
) -> ExtensionMethod {
    let parameters = parameters.iter().map(|(name, type_name)| Parameter {
        name: (*name).to_owned(),
        type_name: Some((*type_name).to_owned()),
        required: true,
        varargs: false,
    }).collect::<Vec<_>>();
    let signature = format!(
        "{}({})",
        name,
        parameters.iter().map(|parameter| {
            format!("{} {}", parameter.type_name.as_deref().unwrap_or("def"), parameter.name)
        }).collect::<Vec<_>>().join(", ")
    );
    ExtensionMethod {
        receiver_type: receiver.to_owned(),
        member: ExternalMember {
            name: name.to_owned(),
            kind: SymbolKind::Method,
            declaring_type: helper.to_owned(),
            type_name: Some(return_type.to_owned()),
            signature: Some(signature),
            parameters,
            visibility: MemberVisibility::Public,
            is_static: false,
        },
        since,
        until: None,
        provenance: helper.to_owned(),
    }
}

fn builtin_methods() -> Vec<ExtensionMethod> {
    let v1 = GroovyVersion::new(1, 0, 0);
    let v187 = GroovyVersion::new(1, 8, 7);
    let v24 = GroovyVersion::new(2, 4, 0);
    let dgm = "org.codehaus.groovy.runtime.DefaultGroovyMethods";
    let rgm = "org.codehaus.groovy.runtime.ResourceGroovyMethods";
    vec![
        member("java.lang.Iterable<T>", "each", "java.lang.Iterable<T>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "collect", "java.util.List<R>", &[("closure", "groovy.lang.Closure<R>")], dgm, v1),
        member("java.lang.Iterable", "find", "T", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "findAll", "java.util.List<T>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "any", "boolean", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "every", "boolean", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.Iterable", "takeWhile", "java.util.Collection<T>", &[("condition", "groovy.lang.Closure")], dgm, v187),
        member("java.lang.Iterable", "takeRight", "java.util.Collection<T>", &[("count", "int")], dgm, v24),
        member("java.util.Map<K,V>", "each", "java.util.Map<K,V>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.util.Map", "find", "java.util.Map.Entry<K,V>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.util.Map", "findAll", "java.util.Map<K,V>", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.util.Map", "collect", "java.util.List<R>", &[("closure", "groovy.lang.Closure<R>")], dgm, v1),
        member("java.util.Map", "any", "boolean", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.util.Map", "every", "boolean", &[("closure", "groovy.lang.Closure")], dgm, v1),
        member("java.lang.CharSequence", "reverse", "java.lang.String", &[], dgm, v1),
        member("java.lang.CharSequence", "tokenize", "java.util.List<java.lang.String>", &[], dgm, v1),
        member("java.lang.CharSequence", "toBigDecimal", "java.math.BigDecimal", &[], dgm, v1),
        member("java.io.File", "getText", "java.lang.String", &[("charset", "java.lang.String")], rgm, v1),
        member("java.io.File", "readLines", "java.util.List<java.lang.String>", &[], rgm, v1),
        member("java.io.File", "eachLine", "java.lang.Object", &[("closure", "groovy.lang.Closure")], rgm, v1),
        member("java.io.File", "write", "void", &[("text", "java.lang.String")], rgm, v1),
        member("java.net.URL", "getText", "java.lang.String", &[], rgm, v1),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdk_methods_are_receiver_specific_and_version_bounded() {
        let old = GdkIndex::new(GroovyVersion::new(2, 3, 11));
        let current = GdkIndex::new(GroovyVersion::new(2, 4, 21));
        assert!(!old.extension_methods(&["List".into()]).iter().any(|method| method.name == "takeRight"));
        assert!(current.extension_methods(&["List".into()]).iter().any(|method| method.name == "takeRight"));
        assert!(!current.extension_methods(&["java.io.File".into()]).iter().any(|method| method.name == "reverse"));
        let generic = current.extension_methods(&["List<String>".into()]);
        assert!(generic.iter().any(|method| {
            method.name == "findAll"
                && method.type_name.as_deref() == Some("java.util.List<String>")
        }));
    }

    #[test]
    fn gdk_index_accepts_external_semantic_sources() {
        let mut index = GdkIndex::default();
        index.add_extension_method(member(
            "java.lang.String",
            "jenkinsHelper",
            "java.lang.String",
            &[],
            "Jenkins Extension: Example",
            GroovyVersion::new(2, 4, 0),
        ));
        assert!(index.extension_methods(&["String".into()]).iter().any(|method| {
            method.name == "jenkinsHelper"
                && method.declaring_type == "Jenkins Extension: Example"
        }));
    }

    #[test]
    fn parses_groovy_versions() {
        assert_eq!(GroovyVersion::parse("2.4.21"), Some(GroovyVersion::new(2, 4, 21)));
        assert_eq!(GroovyVersion::parse("4.0"), Some(GroovyVersion::new(4, 0, 0)));
        assert_eq!(GroovyVersion::parse("invalid"), None);
    }
}
