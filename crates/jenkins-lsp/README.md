# Jenkins LSP completion context

The LSP uses a bounded lexical scan of the Jenkinsfile prefix up to the completion cursor to determine the active Declarative Pipeline blocks. It tracks all opening braces (including unclassified Groovy closures) so closing a nested block does not accidentally close its parent.

The scanner recognizes these Declarative block names: \`pipeline\`, \`stages\`, \`stage\`, \`steps\`, \`post\`, \`script\`, \`agent\`, \`environment\`, \`options\`, \`parameters\`, \`triggers\`, \`tools\`, \`when\`, \`parallel\`, \`matrix\`, \`axes\`, \`excludes\`, and \`input\`.

It skips line comments, block comments, single- and double-quoted strings, triple-single/triple-double-quoted strings, slashy strings, and dollar-slashy strings. Escaped delimiters and dollar-slashy escape sequences are honored. String interpolation is skipped as literal content so embedded braces and directive-like names cannot affect the Declarative stack. Incomplete documents and unterminated comments/strings are handled conservatively; unclosed blocks remain active until a matching brace appears. Context scanning is capped at 1 MiB before the cursor. Larger prefixes fall back to the safe non-Declarative completion context.

This is a context heuristic, not a complete Groovy parser. Block names are considered only at statement starts outside argument lists, map/list literals, ordinary Groovy closures, and `script` bodies; qualified method calls, assignments, and map keys do not open Declarative contexts. GString interpolation is intentionally treated as opaque literal content. Annotations/macros that generate structure and unusual block headers are not fully parsed. The scanner does not execute source or perform unbounded parsing. Add regression cases before extending the recognized syntax.


## Collection completeness

The LSP preserves the package's collection status separately from symbol confidence. The custom request `jenkinsKnowledge/collection` returns the manifest's package-level completeness and per-source outcomes, including permission-denied, unavailable, failed, skipped-by-profile, and not-configured states. `jenkinsKnowledge/coverage` remains the API-surface coverage view. Older packages without the additive manifest collection object return an explicit `unknown` status; absence is never upgraded to complete.


The custom request `jenkinsKnowledge/search` accepts the same package-scoped selectors as Runtime: `query`, `kind`, `source`, `controller`, `sourceKind`, `plugin`, `owner`, `type`, `context`, `confidence`, and `limit`. Search results include the source and selected controller identity plus an `executionConstraintsSummary`; absent CPS, Sandbox, context, or plugin-availability evidence remains `unknown`.

Additional read-only requests are available: `jenkinsKnowledge/list` (the same filters plus `offset`/`limit` pagination), `jenkinsKnowledge/get` (`nameOrId` or `id` for detailed symbol/type/member relationships), `jenkinsKnowledge/controller`, `jenkinsKnowledge/plugins`, and `jenkinsKnowledge/sources`. Use `kind` to list Pipeline steps (`step`), globals (`global-variable`), Declarative directives (`declarative-directive`), or Groovy types (`class`); use `sourceKind` for plugin or Shared Library symbols. All requests read only the selected local package and make no Jenkins or network calls.

## Generic Groovy semantic model

The LSP builds a workspace index for `.groovy` files and Jenkinsfiles. It tracks package/import, class, method/constructor, field/property, parameter, and local symbols across compilation-unit, class, method, closure, and nested-block scopes. Completion observes lexical visibility and shadowing; hover and go-to-definition use exact declaration/reference ranges; Document Symbols exposes declarations for navigation.

Type information is conservative: explicit types and basic literal/constructor/assignment inference are retained, and method overloads are filtered by arity and known argument types. When dynamic dispatch leaves multiple candidates, the model reports ambiguity instead of selecting an arbitrary overload. Workspace class imports resolve to indexed source files when the qualified name is unique. The model does not execute Groovy, load a JVM, perform reflection, or claim certainty for arbitrary dynamic receivers.

At startup the index scans at most 2,000 Groovy/Jenkinsfile documents, each no larger than 2 MiB, and skips generated/dependency directories such as `target`, `build`, `.gradle`, `node_modules`, and `.git`. Open/change/close notifications update the corresponding index entry; closing a file restores its on-disk contents when available.

## Jenkinsfile intelligence

Jenkinsfile documents (`Jenkinsfile`, `Jenkinsfile.*`, and `*.jenkinsfile`) retain context-aware Pipeline completion, hover, definition, and evidence-based diagnostics. Scripted Pipeline completion includes registered steps, catalogued globals, Shared Library symbols, and context-supported Jenkins core/plugin types. Declarative completion adds directives only outside `steps`; `script` bodies use the Scripted/Groovy catalog scope.

Groovy files inside a local Shared Library checkout receive Shared Library completion, hover, definition, and signature help only when both the repository's configured Git remote and the repository-relative file path match a source snapshot declared in the selected Knowledge Package. This prevents a similarly named file in an unrelated Groovy project from receiving Jenkins-specific suggestions. Other `.groovy` files remain the responsibility of installed Groovy tooling. The LSP reads the local Git config only; it does not run Git or access the network.

Signature Help is available for known method/constructor calls in Jenkinsfiles and verified Shared Library source files. It reports catalogued overloads, parameter names, and only explicit or evidence-backed types; inferred types are identified as inferred, while unknown types remain omitted. A missing signature never suppresses completion or hover documentation.

Hover resolves exact-name overloads through Runtime and shows parameter/return details, plugin inventory and availability, source revision, provenance, execution constraints, confidence, and selected profile. Go-to-definition is returned only when a catalog evidence location or provenance entry identifies a safe source file under a GitHub repository URL; the link is pinned to the recorded source revision. The LSP does not fetch that URL.

Push diagnostics are published for open Jenkinsfiles. They report Declarative directive context mismatches, explicitly unavailable plugin symbols, CPS-incompatible symbols, and sandbox-rejected symbols only when symbol confidence is `verified` and `fieldEvidence` marks the relevant `contexts`, `availability`, or `executionConstraints` field as `verified`. Missing, `unknown`, or `not-inspected` values never produce an error. Each diagnostic carries symbol/source IDs, source revision, provenance, confidence, and profile in `data`.

The `jenkinsKnowledge/reload` request accepts `packagePath` and optional `profile` (or a `settings` wrapper). `workspace/didChangeConfiguration` is handled the same way. Relative paths resolve against the LSP workspace root. A successful selection replaces the Runtime and republishes diagnostics for open documents; a failed selection unloads the prior Runtime and clears diagnostics, so completion, hover, and diagnostics cannot retain symbols from the previous profile. Reload only opens a local package; it does not run collection or contact Jenkins/Git.


## Workspace indexing

The LSP creates an isolated semantic index for each folder supplied through LSP `workspaceFolders` (with `rootUri`/`rootPath` as a single-root fallback), so declarations from one root do not leak into another. Java classpaths are resolved relative to their owning root. A background polling worker detects file additions, edits, deletions, and workspace-folder changes; changes are applied to the semantic index between LSP messages. Open editor buffers take precedence over disk snapshots and are restored from disk when closed.

The default scan limits are 2,000 files, 2 MiB per file, and 64 MiB total per scan. They can be adjusted through `initializationOptions.workspaceIndex`:

```json
{
  "workspaceIndex": {
    "maxFiles": 2000,
    "maxFileBytes": 2097152,
    "maxTotalBytes": 67108864,
    "maxTotalBytes": 67108864,
    "include": [".groovy", "Jenkinsfile"],
    "exclude": ["generated", "fixtures/large"]
  }
}
```

The `include` entries are filename matches or path suffixes; `exclude` entries are relative paths or directory names. Common generated, build, dependency, and VCS directories remain excluded by default. Configuration changes are picked up through `workspace/didChangeConfiguration`. Clients can query `jenkinsKnowledge/indexStatus` for readiness, indexed document count, pending event count, and active workspace-root count.

## Formatting and linting

The server advertises `textDocument/formatting` and delegates to the shared Groovy formatter. It honors the client's indentation width and tabs/spaces preference, and returns a single full-document edit only when the result changes. Files outside Groovy/Jenkinsfile scope and documents with parser errors are left unchanged.

Groovy syntax and static lint diagnostics are published together on open/change/save. Stable rule IDs include `groovy/syntax-error` and `groovy/unused-local`; unresolved dynamic references are not treated as certain errors. These generic Groovy rules also work in ordinary `.groovy` files, while Jenkins-specific diagnostics remain restricted to Jenkinsfiles and verified Shared Library sources.
