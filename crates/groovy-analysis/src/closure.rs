//! Conservative owner/delegate member resolution for Groovy closures.
//!
//! This module models the resolution rules independently from parsing. Callers
//! must supply receiver types only when they are backed by explicit syntax or
//! resolved semantic metadata; dynamic receivers remain unknown.

use crate::{resolve_members, ExternalMember, MemberResolution, SyntaxRange, TypeProvider};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClosureResolveStrategy {
    OwnerFirst,
    DelegateFirst,
    OwnerOnly,
    DelegateOnly,
    ToSelf,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClosureReceiverKind {
    Owner,
    Delegate,
    ThisObject,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClosureReceiver {
    pub type_name: Option<String>,
    pub statically_known: bool,
}

impl ClosureReceiver {
    pub fn known(type_name: impl Into<String>) -> Self {
        Self {
            type_name: Some(type_name.into()),
            statically_known: true,
        }
    }

    pub fn unknown() -> Self {
        Self {
            type_name: None,
            statically_known: false,
        }
    }

    fn members(
        &self,
        provider: &dyn TypeProvider,
        name: &str,
        static_access: Option<bool>,
    ) -> MemberResolution {
        if !self.statically_known {
            return MemberResolution::Unknown;
        }
        let Some(type_name) = self.type_name.as_deref() else {
            return MemberResolution::Unknown;
        };
        resolve_members(provider, type_name, name, static_access)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClosureContext {
    pub owner: ClosureReceiver,
    pub delegate: ClosureReceiver,
    pub this_object: ClosureReceiver,
    pub strategy: ClosureResolveStrategy,
}

impl ClosureContext {
    pub fn resolution_order(&self) -> &[ClosureReceiverKind] {
        match self.strategy {
            ClosureResolveStrategy::OwnerFirst => {
                &[ClosureReceiverKind::Owner, ClosureReceiverKind::Delegate]
            }
            ClosureResolveStrategy::DelegateFirst => {
                &[ClosureReceiverKind::Delegate, ClosureReceiverKind::Owner]
            }
            ClosureResolveStrategy::OwnerOnly => &[ClosureReceiverKind::Owner],
            ClosureResolveStrategy::DelegateOnly => &[ClosureReceiverKind::Delegate],
            // A closure's own members are not currently indexed, so TO_SELF
            // deliberately does not fall back to owner/delegate.
            ClosureResolveStrategy::ToSelf | ClosureResolveStrategy::Unknown => &[],
        }
    }

    fn receiver(&self, kind: ClosureReceiverKind) -> &ClosureReceiver {
        match kind {
            ClosureReceiverKind::Owner => &self.owner,
            ClosureReceiverKind::Delegate => &self.delegate,
            ClosureReceiverKind::ThisObject => &self.this_object,
        }
    }
}


/// Semantic receiver and strategy information for one closure expression.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClosureSemanticContext {
    pub range: SyntaxRange,
    pub context: ClosureContext,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClosureMember {
    pub member: ExternalMember,
    pub receiver: ClosureReceiverKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClosureMemberResolution {
    Resolved(Vec<ClosureMember>),
    Unknown,
    Ambiguous(Vec<ClosureMember>),
}

/// Resolve an unqualified closure member according to its statically known
/// owner/delegate strategy. A dynamic receiver never supplies an authoritative
/// definition. When both receivers provide a candidate at the same strategy
/// rank, the result remains ambiguous rather than choosing arbitrarily.
pub fn resolve_closure_member(
    provider: &dyn TypeProvider,
    context: &ClosureContext,
    member_name: &str,
    static_access: Option<bool>,
) -> ClosureMemberResolution {
    for receiver_kind in context.resolution_order() {
        let receiver = context.receiver(*receiver_kind);
        // If a higher-precedence receiver is dynamic, a lower-precedence
        // candidate cannot be considered authoritative.
        if !receiver.statically_known || receiver.type_name.is_none() {
            return ClosureMemberResolution::Unknown;
        }
        let resolution = receiver.members(provider, member_name, static_access);
        match resolution {
            MemberResolution::Resolved(members) if !members.is_empty() => {
                return ClosureMemberResolution::Resolved(
                    members
                        .into_iter()
                        .map(|member| ClosureMember {
                            member,
                            receiver: *receiver_kind,
                        })
                        .collect(),
                );
            }
            MemberResolution::Ambiguous(members) => {
                return ClosureMemberResolution::Ambiguous(
                    members
                        .into_iter()
                        .map(|member| ClosureMember {
                            member,
                            receiver: *receiver_kind,
                        })
                        .collect(),
                );
            }
            MemberResolution::Resolved(_) => {}
            MemberResolution::Unknown => {
                let known_receiver = receiver.type_name.as_deref().is_some_and(|type_name| {
                    let (root, _) = crate::parse_type_reference(type_name);
                    !provider.find_type(&root).is_empty()
                        || !provider.extension_methods(type_name).is_empty()
                });
                if !known_receiver {
                    return ClosureMemberResolution::Unknown;
                }
            }
        }
    }
    ClosureMemberResolution::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ExternalType, ExternalTypeKind, MemberVisibility, Parameter, PositionEncoding,
        SemanticModel, SymbolKind,
    };
    use groovy_syntax::GroovyDocument;
    use std::collections::HashMap;

    struct Provider(HashMap<String, ExternalType>);

    impl TypeProvider for Provider {
        fn find_type(&self, name: &str) -> Vec<ExternalType> {
            self.0.get(name).cloned().into_iter().collect()
        }
    }

    fn provider() -> Provider {
        let member = |owner: &str| ExternalMember {
            name: "deploy".into(),
            kind: SymbolKind::Method,
            declaring_type: owner.into(),
            type_name: Some("String".into()),
            signature: Some("deploy(String)".into()),
            parameters: vec![Parameter {
                name: "target".into(),
                type_name: Some("String".into()),
                required: true,
                varargs: false,
            }],
            visibility: MemberVisibility::Public,
            is_static: false,
        };
        Provider(HashMap::from([
            (
                "Owner".into(),
                ExternalType {
                    qualified_name: "Owner".into(),
                    kind: ExternalTypeKind::Class,
                    super_class: None,
                    interfaces: Vec::new(),
                    type_parameters: Vec::new(),
                    members: vec![member("Owner")],
                },
            ),
            (
                "Delegate".into(),
                ExternalType {
                    qualified_name: "Delegate".into(),
                    kind: ExternalTypeKind::Class,
                    super_class: None,
                    interfaces: Vec::new(),
                    type_parameters: Vec::new(),
                    members: vec![member("Delegate")],
                },
            ),
        ]))
    }

    fn context(strategy: ClosureResolveStrategy) -> ClosureContext {
        ClosureContext {
            owner: ClosureReceiver::known("Owner"),
            delegate: ClosureReceiver::known("Delegate"),
            this_object: ClosureReceiver::unknown(),
            strategy,
        }
    }

    #[test]
    fn explicitly_typed_closure_parameters_keep_their_declared_type() {
        let source = "class Build { def run() { def action = { String target -> target } } }";
        let document = GroovyDocument::new(source, PositionEncoding::Utf16).unwrap();
        let model = SemanticModel::analyze(&document);
        let parameter = model
            .symbols
            .iter()
            .find(|symbol| symbol.name == "target")
            .unwrap();
        assert_eq!(parameter.kind, SymbolKind::Parameter);
        assert_eq!(parameter.type_name.as_deref(), Some("String"));
        assert_eq!(
            model.scopes[parameter.scope_id].kind,
            crate::ScopeKind::Closure
        );
    }

    #[test]
    fn owner_first_and_delegate_first_preserve_resolution_provenance() {
        let provider = provider();
        let owner = resolve_closure_member(
            &provider,
            &context(ClosureResolveStrategy::OwnerFirst),
            "deploy",
            Some(false),
        );
        let delegate = resolve_closure_member(
            &provider,
            &context(ClosureResolveStrategy::DelegateFirst),
            "deploy",
            Some(false),
        );
        let ClosureMemberResolution::Resolved(owner) = owner else {
            panic!("expected owner resolution")
        };
        let ClosureMemberResolution::Resolved(delegate) = delegate else {
            panic!("expected delegate resolution")
        };
        assert_eq!(owner[0].receiver, ClosureReceiverKind::Owner);
        assert_eq!(delegate[0].receiver, ClosureReceiverKind::Delegate);
    }

    #[test]
    fn known_owner_without_member_falls_back_to_delegate() {
        let mut provider = provider();
        provider.0.get_mut("Owner").unwrap().members.clear();
        let result = resolve_closure_member(
            &provider,
            &context(ClosureResolveStrategy::OwnerFirst),
            "deploy",
            Some(false),
        );
        let ClosureMemberResolution::Resolved(members) = result else {
            panic!("expected delegate fallback")
        };
        assert_eq!(members[0].receiver, ClosureReceiverKind::Delegate);
    }

    #[test]
    fn owner_only_and_delegate_only_do_not_fall_back() {
        let provider = provider();
        let owner_only = resolve_closure_member(
            &provider,
            &context(ClosureResolveStrategy::OwnerOnly),
            "missing",
            Some(false),
        );
        let delegate_only = resolve_closure_member(
            &provider,
            &context(ClosureResolveStrategy::DelegateOnly),
            "missing",
            Some(false),
        );
        assert_eq!(owner_only, ClosureMemberResolution::Unknown);
        assert_eq!(delegate_only, ClosureMemberResolution::Unknown);
    }

    #[test]
    fn unknown_preferred_receiver_blocks_lower_precedence_fallback() {
        let provider = provider();
        let mut context = context(ClosureResolveStrategy::OwnerFirst);
        context.owner = ClosureReceiver::known("UnindexedOwner");
        assert_eq!(
            resolve_closure_member(&provider, &context, "deploy", Some(false)),
            ClosureMemberResolution::Unknown
        );
    }

    #[test]
    fn dynamic_preferred_receiver_blocks_lower_precedence_fallback() {
        let provider = provider();
        let mut dynamic = context(ClosureResolveStrategy::DelegateFirst);
        dynamic.delegate = ClosureReceiver::unknown();
        assert_eq!(
            resolve_closure_member(&provider, &dynamic, "deploy", Some(false)),
            ClosureMemberResolution::Unknown
        );

        let mut dynamic_owner = context(ClosureResolveStrategy::OwnerFirst);
        dynamic_owner.owner = ClosureReceiver::unknown();
        assert_eq!(
            resolve_closure_member(&provider, &dynamic_owner, "deploy", Some(false)),
            ClosureMemberResolution::Unknown
        );

        assert_eq!(
            resolve_closure_member(
                &provider,
                &context(ClosureResolveStrategy::ToSelf),
                "deploy",
                Some(false)
            ),
            ClosureMemberResolution::Unknown
        );
    }
}
