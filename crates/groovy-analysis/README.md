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
- External type contract: `TypeProvider`, `ExternalType`, and `ExternalMember` let workspace, Java classpath, and Jenkins catalog adapters provide metadata without exposing parser internals.
- Member lookup: `resolve_members` traverses superclass and interface graphs, retains overloads, substitutes generic parameters, filters static/instance access and private members, and preserves unknown or ambiguous results.
- External type contract: `TypeProvider`, `ExternalType`, and `ExternalMember` let workspace, Java classpath, and Jenkins catalog adapters provide type/member metadata without exposing parser internals.
- Member lookup: `resolve_members` searches the nearest superclass/interface level, retains overloads, filters static/instance access and private members, and reports unknown or ambiguous results explicitly.

## Deliberate limits

Groovy is dynamic. The model returns unknown/ambiguous results instead of guessing for dynamic receivers, unresolved method calls, runtime metaprogramming, extension methods, or incomplete signatures. It currently resolves direct lexical method calls and imported workspace classes; member access through arbitrary typed receivers is not treated as certain.

The parser exposes parent/child indices and grammar field names as owned metadata. The semantic crate consumes that stable interface and does not depend on Tree-sitter internals.

## Performance

The test suite analyzes 32 copies of the representative Shared Library fixture, builds the workspace class index, and reports elapsed time in the test log. This is a repeatable measurement rather than a runner-dependent hard latency assertion. The LSP workspace scanner is bounded to 2,000 Groovy/Jenkinsfile documents and 2 MiB per file, skips generated/dependency directories, and incrementally replaces the index entry on open/change/close.
