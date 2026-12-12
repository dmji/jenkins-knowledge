# CodeNarc import and unused-code rules

This page covers the upstream Imports and Unused rule groups. These rules are especially relevant to a native static analyzer because most are based on source structure and symbol references rather than execution. The main challenge is not parsing the declaration; it is modeling Groovy's dynamic name resolution without turning uncertainty into false positives.

## Imports rules

CodeNarc documents these as file-based checks rather than ordinary AST-based rules. A native implementation can improve on that model by using the parser and symbol table, but it should preserve the upstream distinction between file-wide checks and declaration-level checks.

| Upstream rule | Intent | Scope / evidence | Assessment |
|---|---|---|---|
| `DuplicateImport` | Report the same import declaration more than once. | groovy / syntax | **Implement**; compare normalized import declarations, including static and aliased forms. |
| `ImportFromSamePackage` | Avoid explicitly importing a type already in the current package. | groovy / package | **Contextual**; requires a reliable package declaration and canonical import target. |
| `ImportFromSunPackages` | Discourage dependencies on non-portable `sun.*` implementation packages. | groovy / syntax | **Implement** as a configurable portability warning; do not assume every JDK-specific environment forbids it. |
| `MisorderedStaticImports` | Enforce configured ordering between static and ordinary imports. | groovy / syntax | **Formatter**; this is ordering/style policy and belongs with import organization. |
| `NoWildcardImports` | Discourage wildcard imports that obscure the imported symbol set. | groovy / syntax | **Optional**; configurable policy, not a correctness defect. |
| `UnnecessaryGroovyImport` | Remove imports for packages/types Groovy automatically imports. | groovy / syntax + language version | **Contextual**; the implicit-import set can vary with Groovy version and should be explicit in configuration. |
| `UnusedImport` | Find imported types or static members that have no references in the source. | groovy / symbols | **Implement** conservatively; support aliases and static imports, and do not claim wildcard imports are unused without package/type resolution. |

### Import-resolution constraints

- An import alias changes the local symbol name; usage analysis must resolve the alias, not search for the original fully qualified name.
- Static imports may expose methods/properties into unqualified expression lookup. A same-spelling local variable or method can shadow them.
- Wildcard imports require package/type resolution to prove that no imported member is used. A text-only scan is insufficient.
- Strings, comments, GStrings, annotations, generated members, and dynamic metaprogramming must not be treated as ordinary references without AST context.
- Jenkins Shared Libraries can contribute symbols through package-specific conventions and generated globals. An import rule must not silently assume a complete classpath if the selected Knowledge Package does not provide it.

## Unused rules

| Upstream rule | Intent | Scope / evidence | Assessment |
|---|---|---|---|
| `UnusedArray` | Report an array allocation whose value is discarded before subsequent statements. | groovy / syntax + local flow | **Implement** for direct allocation expressions in non-final statement position; preserve final expressions that may be implicit return values. |
| `UnusedMethodParameter` | Report non-private method/constructor parameters not read by the body. | groovy / symbols | **Contextual**; honor overrides, entry points, generated methods, and configurable ignored names. |
| `UnusedObject` | Report object construction whose result is discarded before later statements. | groovy / syntax + local flow | **Implement** only for clearly side-effect-free allocation patterns; constructors may intentionally perform registration or other side effects. |
| `UnusedPrivateField` | Report private fields with no references in their declaring class. | groovy / symbols | **Contextual**; account for property access, annotations, delegates, serialization hooks, reflection, and dynamic access. |
| `UnusedPrivateMethod` | Report private methods that have no call sites in the declaring class. | groovy / symbols + call sites | **Contextual**; dynamic invocation, method pointers, property conventions, reflection, and overloaded methods complicate proof. |
| `UnusedPrivateMethodParameter` | Report unused parameters of private methods/constructors. | groovy / symbols | **Implement** when lexical binding is certain; nested closures and inner classes must be included in reference analysis. |
| `UnusedVariable` | Report local variables that are assigned but never read. | groovy / symbols + scopes | **Implement** for lexical locals with correct shadowing and closure capture; assignment alone is not a read. |

## Native implementation status

- `groovy/unused-local` is already implemented using resolved lexical bindings and separate read/write access.
- `groovy/unused-import` now covers explicit type imports and explicit static imports. Alias names are honored; static imports are considered used when a same-name static member reference occurs. Both ordinary and static wildcard imports are intentionally excluded because individual member use cannot be proven from the import declaration alone.
- The semantic import model marks wildcard imports independently of `static`, so regular package wildcards are not mistaken for explicit single-type imports.

## Important differences from a text-based implementation

CodeNarc documents limitations in its unused/import checks, including wildcard imports, name collisions across scopes, and references expressed through Groovy dynamic syntax. The native analyzer should use those limitations as test cases rather than inherit them.

The minimum correct model needs:

1. Lexical scopes for scripts, classes, methods, closures, blocks, and loop variables.
2. Binding identity for each declaration, not just identifier text.
3. Reads and writes as separate reference kinds.
4. Closure capture and nested-scope visibility.
5. Groovy property conventions where a property read can correspond to a getter.
6. Import aliases and static imports.
7. Explicit unknown edges for reflective/dynamic references that cannot be resolved.

A finding should be suppressed or downgraded when a dynamic construct could plausibly reference the symbol. This is preferable to a confident but incorrect unused warning.

## Suggested native IDs

| Native ID proposal | Upstream mapping |
|---|---|
| `groovy/duplicate-import` | `DuplicateImport` |
| `groovy/unused-import` | `UnusedImport` |
| `groovy/unnecessary-groovy-import` | `UnnecessaryGroovyImport` |
| `groovy/wildcard-import` | `NoWildcardImports` |
| `groovy/unused-local` | `UnusedVariable` |
| `groovy/unused-parameter` | `UnusedMethodParameter`, `UnusedPrivateMethodParameter` |
| `groovy/unused-private-field` | `UnusedPrivateField` |
| `groovy/unused-private-method` | `UnusedPrivateMethod` |
| `groovy/discarded-allocation` | `UnusedArray`, `UnusedObject` |

These are mapping proposals. Existing IDs in the implementation take precedence and must not be renamed merely to match this table.

## Recommended implementation sequence

1. Confirm current local/parameter binding identity and read/write tracking.
2. Add unused local detection with shadowing, closure capture, and UTF-16 diagnostic range fixtures.
3. Add duplicate imports and unused imports with alias/static-import fixtures. The initial unused-import implementation deliberately skips wildcard imports and treats same-name static references conservatively.
4. Add unused parameters and private members only after method/property reference modeling is reliable.
5. Add configurable convention rules (wildcard imports, implicit imports) separately from correctness-oriented rules.

## Sources

- [CodeNarc Imports rules](https://codenarc.org/codenarc-rules-imports.html)
- [CodeNarc Unused rules](https://codenarc.org/codenarc-rules-unused.html)
- [CodeNarc rule configuration and suppressions](https://codenarc.org/codenarc-configuring-rules.html)
