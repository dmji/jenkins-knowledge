# Groovy parser frontend spike

Issue: [#178](https://github.com/dmji/jenkins-knowledge/issues/178)

## Decision

**Use Tree-sitter with the `dekobon-tree-sitter-groovy` grammar as the parser frontend for the next implementation phase. Do not adopt `groovyrs` as a dependency or fork it for this purpose.**

Keep parsing separate from semantic analysis:

- Tree-sitter owns syntax parsing, byte ranges, incremental reparsing, and error recovery.
- A Jenkins Knowledge-owned Rust layer owns scopes, symbols, imports, type inference/resolution, method overloads, and project/workspace indexing.
- The existing Jenkins-specific semantic layer remains responsible for Pipeline DSL, plugins, Shared Libraries, CPS constraints, and Knowledge Package data.

This is a parser choice, not a claim that Tree-sitter provides Groovy semantic analysis or a complete Groovy compiler.

## Scope and method

This spike is intentionally limited to static analysis and editor assistance. No Groovy execution, bytecode generation, JVM, debugger, or runtime is required.

The comparison is based on upstream source, manifests, grammar corpus, Rust binding tests, and the current Jenkins Knowledge workspace. The fixture corpus in [`tests/fixtures/groovy-parser-spike/`](../tests/fixtures/groovy-parser-spike/) captures representative inputs for a follow-up executable integration test.

No parser dependency or production code path is added by this spike. Runtime benchmarks are therefore not claimed.

## Candidate comparison

| Criterion | `groovyrs` 0.1.16 | `dekobon-tree-sitter-groovy` 0.7.0 |
|---|---|---|
| Primary purpose | Groovy frontend for a standalone runtime/compiler | Groovy grammar for syntax tooling |
| Parser | Custom recursive-descent parser | Tree-sitter generated parser + external scanner |
| AST/source locations | AST statements retain a line; AST nodes do not expose complete start/end ranges or identifier token ranges | Every syntax node exposes byte ranges and points; identifier nodes can be queried precisely |
| Incomplete editor buffers | Parser returns `Result<Program, String>`; malformed input does not produce a recoverable partial syntax tree | Explicit `ERROR` and missing nodes; upstream has error-recovery and incremental-reparse tests |
| Incremental parsing | No incremental parser API found | Native Tree-sitter incremental parsing |
| Grammar coverage | Documented executable subset; parser source explicitly describes script statements and selected constructs | Dedicated Groovy grammar; corpus covers declarations, annotations, generics, closures, command chains, operators, statements, and Jenkins Pipeline shape |
| LSP | Read-only completion/hover catalogue and parser diagnostics | No semantic LSP; intended to be consumed by editor tooling |
| Runtime coupling | Published crate directly depends on `fusevm` with `jit`, `jit-disk-cache`, `aot`, and `ffi` features | Parser crate depends on `tree-sitter-language`; runtime Tree-sitter engine is supplied by the consumer |
| License | MIT | Apache-2.0 OR MIT |
| Rust compatibility | Edition 2021, Rust 1.80 | Edition 2024, Rust 1.90 |

### `groovyrs` findings

Inspected upstream `main` at the time of this spike (crate version 0.1.16).

- `src/parser.rs` documents a recursive-descent parser for the Groovy script model and a deliberately selected subset of statements and expressions.
- `src/ast.rs` documents the same runtime-oriented subset. `Stmt` carries a 1-based line number; the AST is not a source-preserving syntax tree with ranges for all nodes and identifiers.
- `src/lib.rs` publicly exposes `parse`, but also exposes compiler/runtime APIs and imports `fusevm`.
- `Cargo.toml` unconditionally depends on `fusevm` with JIT, disk-cache, AOT, and FFI features. There is no parser-only feature that removes this dependency.
- `src/lsp.rs` advertises completion and hover from a fixed language/runtime catalogue and parser diagnostics. It does not implement semantic symbol resolution, definition, references, rename, or signature help.

The parser could be copied/forked, but that would mean maintaining a second parser frontend and extending its AST with precise ranges, recovery, and incremental parsing. This is not the shortest path.

### Tree-sitter findings

Inspected upstream `main` at the time of this spike (crate manifest version 0.7.0).

- The Rust crate is a grammar binding. It depends on `tree-sitter-language`; the consuming application supplies the Tree-sitter runtime.
- The grammar emits distinct named nodes for Groovy operators, which is useful for semantic queries without fragile tree-shape heuristics.
- The upstream corpus includes declarations, annotations, generic types, imports, closures, lambdas, command chains, GStrings, operators, and statement forms.
- `test/stress/jenkins_pipeline.groovy` contains a realistic Declarative Pipeline closure tree and documents a zero-`ERROR`/zero-missing-node contract.
- Upstream Rust tests cover incremental reparsing and error-recovery behavior, including unfinished annotations, malformed constructs, and edits that change lexical context.
- Tree-sitter nodes provide byte ranges and row/column points. The semantic layer can map these to LSP ranges and exact identifier spans.
- The grammar targets Groovy 6.x and explicitly documents remaining divergences. It is not a promise of perfect Apache Groovy compatibility.

### Compatibility with this repository

The workspace uses Rust 1.100.0 and edition 2021 for its current crates. The candidate grammar requires Rust 1.90 and edition 2024, so the repository toolchain is new enough. The parser crate's own dev tests use Tree-sitter 0.27; pin a compatible Tree-sitter runtime version when adding it to the workspace and verify API compatibility in the integration PR.

The current `jenkins-lsp` depends on `jenkins-runtime` and implements Jenkins-specific completion, hover, definition, and signature help in one LSP binary. The parser should be introduced behind a small internal Groovy frontend module/crate; it must not replace Jenkins-specific symbol sources or the Knowledge Package model.

## Fixture coverage

The fixture corpus contains:

- Jenkins Declarative Pipeline: nested `pipeline`, `agent`, `environment`, `stages`, `stage`, `steps`, `post`, named arguments, and GString interpolation.
- Shared Library source: package/import declarations, annotations, generics, classes, methods, closures, and method calls.
- Incomplete editor buffer: unfinished method/closure/GString and partial Pipeline syntax.

The next implementation task should add an executable Rust test that parses all fixtures with the selected grammar and asserts that complete fixtures contain no `ERROR`/missing nodes while incomplete fixtures return a usable partial tree. That test should also assert exact byte ranges for representative declarations and references.

## Limitations and risks

1. **Grammar compatibility:** upstream targets Groovy 6.x; Jenkins environments may use older Groovy versions. Verify syntax used by supported Jenkins versions against real Shared Library samples before relying on newer syntax.
2. **Dynamic semantics:** Tree-sitter does not resolve dynamic properties, extension methods, DSL delegates, or overloads. Those belong in our semantic layer and may remain unknown when evidence is insufficient.
3. **Error recovery:** recovery is not equivalent to accepting every incomplete construct. The fixture-based integration test must define the minimum editor behavior we require.
4. **Maintenance:** the grammar is a community project. Pin a release, retain a focused compatibility corpus, and review upstream changes before upgrades.
5. **License:** the grammar is dual-licensed Apache-2.0 OR MIT. Preserve the selected license and upstream notices when vendoring; using the published crate retains its package license metadata.

## Recommended next steps

1. Add `dekobon-tree-sitter-groovy` and a compatible Tree-sitter runtime to the workspace.
2. Add fixture-based parser tests for complete and incomplete Groovy/Jenkins source, including byte-range assertions.
3. Introduce a small internal frontend API that returns syntax trees and source spans; keep Tree-sitter types out of the Jenkins semantic model where practical.
4. Build a minimal symbol index for local declarations, parameters, imports, classes, methods, and closure scopes.
5. Connect Jenkins symbols from the Knowledge Package after generic Groovy scopes work.
6. Only revisit `groovyrs` if a specific parser capability is missing from Tree-sitter and cannot be fixed upstream.

## Upstream references

- [groovyrs repository](https://github.com/MenkeTechnologies/groovyrs)
- [groovyrs Cargo manifest](https://github.com/MenkeTechnologies/groovyrs/blob/main/Cargo.toml)
- [groovyrs parser](https://github.com/MenkeTechnologies/groovyrs/blob/main/src/parser.rs)
- [groovyrs AST](https://github.com/MenkeTechnologies/groovyrs/blob/main/src/ast.rs)
- [groovyrs LSP](https://github.com/MenkeTechnologies/groovyrs/blob/main/src/lsp.rs)
- [dekobon Tree-sitter Groovy](https://github.com/dekobon/tree-sitter-groovy)
- [Grammar corpus](https://github.com/dekobon/tree-sitter-groovy/tree/main/test/corpus)
- [Jenkins Pipeline stress fixture](https://github.com/dekobon/tree-sitter-groovy/blob/main/test/stress/jenkins_pipeline.groovy)
- [Incremental reparse tests](https://github.com/dekobon/tree-sitter-groovy/blob/main/bindings/rust/tests/incremental_reparse.rs)
- [Error recovery tests](https://github.com/dekobon/tree-sitter-groovy/blob/main/bindings/rust/tests/error_recovery_cost.rs)
