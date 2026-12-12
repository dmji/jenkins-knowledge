# CodeNarc Jenkins CPS rules

CodeNarc has a dedicated Jenkins ruleset containing seven checks. These are not generic Groovy lint rules: they reason about Jenkins Pipeline's CPS transformation, serialization boundary, and non-CPS methods. The native analyzer keeps them in a Jenkins-only diagnostic domain and must not emit them for arbitrary Groovy files.

## Rule inventory

| Upstream rule | Intent | Required evidence | Native assessment |
|---|---|---|---|
| ClassNotSerializable | Require user-defined classes used in Pipeline libraries to be Serializable. | Jenkins scope, class hierarchy, package/classpath | **Contextual**; apply only to verified Pipeline/Shared Library code and only when package/type resolution is complete. |
| ClosureInGString | Flag CPS-transformed closures embedded in GString interpolation, which can fail at runtime. | GString AST, closure AST, Jenkins CPS scope | **Implemented** for direct closure interpolation patterns in Jenkinsfiles; ordinary method calls returning values are not flagged. |
| CpsCallFromNonCpsMethod | Flag calls from non-CPS methods into CPS-transformed methods/steps. | @NonCPS recognition, local declarations, verified Pipeline step metadata | **Conservative initial slice implemented**; see supported subset below. |
| ExpressionInCpsMethodNotSerializable | Flag values/expressions live across CPS suspension that cannot be serialized. | CPS control flow, liveness, resolved types, serialization model | **Defer/contextual**; this is a data-flow and type-analysis problem, not a local AST pattern. |
| ForbiddenCallInCpsMethod | Flag non-CPS library methods called with CPS-transformed closure arguments. | Resolved method owner/signature, CPS closure context, compatibility metadata | **Contextual**; requires a maintained method compatibility catalog and overload resolution. |
| ObjectOverrideOnlyNonCpsMethods | Require overrides of non-CPS platform methods to be marked non-CPS. | Resolved override target, annotations, method signature | **Contextual**; only report when the overridden declaration is known. |
| ParameterOrReturnTypeNotSerializable | Require CPS method parameters and return types to satisfy Jenkins serialization requirements. | Jenkins scope, resolved type hierarchy, CPS method classification | **Contextual**; unresolved/dynamic types must remain unknown. |

## Native implementation status

- `jenkins/cps/closure-in-gstring` detects a closure literal used directly as a GString brace-interpolation value in Jenkinsfile documents. It is syntax-only and does not require a Knowledge Package. Ordinary Groovy files are explicitly excluded. Shared Library source support is deferred until the LSP diagnostic scope is wired to the verified source-snapshot matcher.
- `jenkins/cps-call-from-noncps` detects a deliberately narrow set of calls from `@NonCPS` methods in Jenkinsfile documents.

### CpsCallFromNonCps supported subset

The initial implementation recognizes both `@NonCPS` and `@groovy.transform.NonCPS` method annotations. Within such a method it reports an unqualified call only when the target is proven by one of these sources:

1. Exactly one same-file local method declaration with that name, provided the target is not itself annotated `@NonCPS`.
2. Exactly one verified Pipeline step symbol in the active Knowledge Package, with verified symbol evidence.

The diagnostic code is `jenkins/cps-call-from-noncps`; its range points to the called method identifier. It is emitted only for Jenkinsfile documents.

The implementation intentionally does **not** infer calls through explicit/dynamic receivers, method pointers, ambiguous local overloads, unresolved or unverified package symbols, nested closures, or parser-recovery trees. It does not resolve Shared Library methods, external classes, overload signatures, or arbitrary dynamic dispatch. Absence of a diagnostic is therefore not proof that a Pipeline is CPS-safe; it means this conservative resolver did not establish a supported violation.

## Why CPS analysis is separate

Jenkins Pipeline transforms eligible Groovy code into continuations so execution can be paused and resumed. That changes the rules for method/closure interaction and for values retained between suspension points. A normal Groovy parser can identify syntax, but it cannot prove CPS compatibility from syntax alone.

A credible native implementation needs these layers:

1. **Document scope** — distinguish Jenkinsfiles and verified Shared Library source from unrelated Groovy.
2. **CPS classification** — identify CPS-transformed methods, constructors, @NonCPS methods, and configured library packages.
3. **Call resolution** — resolve method receiver, owner, overload, annotations, and Pipeline step identity where evidence exists.
4. **CPS compatibility metadata** — maintain versioned knowledge of methods that are not CPS transformed or cannot accept CPS closures.
5. **Serialization analysis** — determine which values may be retained across suspension points and whether their types are serializable.
6. **Confidence tracking** — avoid reporting definite errors for unresolved dynamic dispatch, dynamic types, generated members, or incomplete package metadata.

## Relationship to the Knowledge Package

The upstream Jenkins rules are enhanced-classpath checks: CodeNarc expects analyzed application classes and referenced classes to be available. That dependency is a useful parity boundary to document, not a reason to introduce a JVM/classpath requirement into the Rust runtime. The native implementation should consume explicit package metadata and report which parts of the upstream behavior it can prove.

The Knowledge Package is a natural source for controller/plugin version and Pipeline step metadata, but it is not automatically sufficient for all CPS rules. A package-backed analysis should record the package identity and compatibility profile used. Rules that depend on local library source or JDK classes must state those additional inputs explicitly.

Suggested rule IDs:

- jenkins/cps-closure-in-gstring
- jenkins/cps-call-from-noncps
- jenkins/cps-nonserializable-expression
- jenkins/cps-forbidden-noncps-call
- jenkins/cps-override-must-be-noncps
- jenkins/cps-nonserializable-signature
- jenkins/cps-class-not-serializable

These are proposals; retain any existing stable IDs in the implementation.

## Safe rollout

1. Enable the direct ClosureInGString pattern only for Jenkins-scoped sources.
2. Add explicit @NonCPS boundary recognition and conservative calls into proven CPS targets. **Implemented as the initial CpsCallFromNonCps slice described above.**
3. Build a versioned registry for known non-CPS methods and Pipeline steps, and expand call resolution only where evidence is authoritative.
4. Add type/serialization checks only when the package and classpath model can justify them.
5. Keep uncertain results as informational or suppressed diagnostics, never as hard errors.

## Test matrix

- Jenkinsfile vs ordinary Groovy file (scope isolation).
- @NonCPS method calling local CPS method and verified Pipeline step.
- Local @NonCPS target is excluded.
- Pipeline step invoked through a dynamic receiver is excluded.
- Ambiguous local overloads, unresolved/unverified package symbols, nested closures, and parser-recovery regions are excluded.
- GString closure interpolation vs a normal GString expression.
- Closure passed to known CPS-safe vs known non-CPS method.
- Serializable and non-serializable values live across a Pipeline suspension point.
- Missing package/type metadata.

## Sources

- [CodeNarc Jenkins rules](https://codenarc.org/codenarc-rules-jenkins.html)
- [Jenkins Pipeline CPS method mismatches](https://www.jenkins.io/doc/book/pipeline/cps-method-mismatches/)
- [CodeNarc rule index](https://codenarc.org/codenarc-rule-index.html)
