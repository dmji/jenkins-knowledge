# Groovy semantic analysis

This crate builds a repository-owned semantic model on top of `groovy-syntax`. It does not execute Groovy, load a JVM, compile bytecode, or use reflection.

## Model

- Lexical scopes: compilation unit, class, method, closure, and nested block.
- Symbols: packages/imports, classes, methods/constructors, fields/properties, parameters, and locals.
- References: type names, variable references, and direct method calls, each with exact source ranges.
- Resolution: nearest lexical declaration wins; local/parameter shadowing is source-order aware.
- Types: explicit declarations plus conservative inference from constructors, literals, collections, closures, casts, and assignments.
- Overloads: candidates are filtered by arity, default/varargs parameters, and known argument types. More than one remaining candidate stays ambiguous.
- Workspace index: classes are indexed by simple and qualified name. Replacing or removing a document invalidates its class entries.
- External type contract: `TypeProvider`, `ExternalType`, and `ExternalMember` let workspace, Java classpath, and Jenkins catalog adapters provide type/member metadata without exposing parser internals.
- Member lookup: `resolve_members` traverses the nearest superclass/interface level, retains overloads, substitutes generic parameters, filters static/instance access and private members, and reports unknown or ambiguous results explicitly.
- Groovy extension methods: the versioned `GdkIndex` supplies declaration-only DGM/ResourceGroovyMethods metadata for common Iterable, Map, CharSequence, File, and URL receivers. Native members take precedence; extension candidates retain helper-class provenance and are filtered by receiver compatibility and Groovy version.
- Closure resolution API: `ClosureContext` models owner, delegate, thisObject, and the explicit owner/delegate resolution strategy. `resolve_closure_member` preserves receiver provenance and refuses to claim definitions for dynamic receivers or `TO_SELF`, whose closure-class members are not indexed yet.
- Groovy traits: trait declarations and implemented traits participate in member lookup. Resolution is deterministic: class members, superclass members, trait defaults, then interface defaults. Same-precedence conflicts remain ambiguous; explicit class overrides win. Trait properties contribute synthetic getter/setter declarations, and generic trait arguments are substituted where the source signatures provide enough information.

- Extension sources: callers can add repository-specific `ExtensionMethod` declarations to `WorkspaceIndex` without loading helper classes or executing Groovy. The default GDK target is Groovy 2.4.21; LSP clients can override it with `jenkinsKnowledge.groovyVersion`.

- Workspace adapter: `WorkspaceIndex` implements `TypeProvider` for indexed source classes, carrying superclass/interface declarations, generic parameters, member signatures, visibility, and static modifiers into the same lookup path.
- Typed receivers: `SemanticModel::analyze_with_provider` resolves chained field/property/method receivers against a provider and retains external member resolution for definition queries.
- Accessors and constructors: property reads fall back to `getX`/`isX`, writes prefer `setX`, and `new Type(args)` resolves matching external constructors.

## Deliberate limits

Groovy is dynamic. The model returns unknown/ambiguous results instead of guessing for dynamic receivers, unresolved method calls, runtime metaprogramming, extension methods, or incomplete signatures. It currently resolves direct lexical method calls and imported workspace classes; member access through arbitrary typed receivers is not treated as certain.

The parser exposes parent/child indices and grammar field names as owned metadata. The semantic crate consumes that stable interface and does not depend on Tree-sitter internals.

## Performance

The test suite analyzes 32 copies of the representative Shared Library fixture, builds the workspace class index, and reports elapsed time in the test log. This is a repeatable measurement rather than a runner-dependent hard latency assertion. The LSP workspace scanner is bounded to 2,000 Groovy/Jenkinsfile documents and 2 MiB per file, skips generated/dependency directories, and incrementally replaces the index entry on open/change/close.

## Static linting

The `lint` module exposes `lint(&GroovyDocument)` and returns stable rule IDs, severity, messages, and source ranges. The initial rules report parser errors (`groovy/syntax-error`) and high-confidence unread local declarations (`groovy/unused-local`). Semantic findings are skipped for parser-recovery trees, and unresolved same-name references suppress unused-local findings rather than guessing about dynamic Groovy behavior. Linting is read-only and never evaluates scripts.
