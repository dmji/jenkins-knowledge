# Runtime

The Runtime is the shared, read-only source of truth for loading and querying a validated Knowledge Package. CLI, MCP, and LSP use the same symbol enrichment, provenance, confidence, filtering, and bounded search implementation. It performs no Jenkins, Git, or network access.

## Query contract

```rust
SearchOptions {
    query,
    kind,
    source,
    plugin,
    owner,
    type_name,
    confidence,
    limit,
}
```

All filters are optional. Text matching is case-insensitive across name, description, signature, namespace, and return type. Plugin matches the symbol's plugin source or declared plugin dependencies; owner matches explicit owner/namespace/class/type metadata; type matches explicit type/returnType/namespace/class metadata. Missing metadata does not produce inferred matches.

Results are sorted by symbol name and then stable symbol ID. The default limit is 50 and the hard maximum is 100. A caller cannot request an unbounded result set. Exact detail lookups reject ambiguous names and direct callers to use a symbol ID.

The Runtime also exposes catalog coverage without converting missing or unavailable coverage into verified symbols.

## Unified CLI usage

```sh
cargo run -p jenkins-runtime --bin jenkins-knowledge -- runtime --package target/fixture-package search deploy --kind global-variable --confidence inferred --limit 20
cargo run -p jenkins-runtime --bin jenkins-knowledge -- runtime --package target/fixture-package list --plugin workflow-basic-steps
cargo run -p jenkins-runtime --bin jenkins-knowledge -- runtime --package target/fixture-package coverage
```

The `coverage` command reports collected and unavailable catalog surfaces for the selected package. Supported search filters: `--kind`, `--source`, `--plugin`, `--owner`, `--type`, `--confidence`, and `--limit`. Valid confidence values are `verified`, `inferred`, and `unknown`. Search and list now return an envelope containing `profile`, `limit`, and `results`; consumers that previously expected a bare array should read the `results` field.

## LSP

The Jenkins LSP uses Runtime search for completion and hover, preserving the same deterministic ordering and maximum result bound. It exposes `jenkinsKnowledge/search` with the shared filters and `jenkinsKnowledge/coverage` as read-only custom requests.

## MCP

See [MCP server documentation](mcp.md) for tool and resource schemas. MCP `search_api` and `list_api` expose the same filters and limits as the Runtime API, and `jenkins://catalog/coverage` returns coverage for the loaded profile.

## Shared Library source retrieval

The Runtime exposes a bounded source index and file reader through the unified CLI. MCP and LSP adapters already reuse the same Runtime API for catalog queries; the bounded source-file retrieval workflow is currently exposed through the CLI. Use the symbol ID to resolve exact file provenance, then read the package-relative payload path:

```sh
jenkins-knowledge runtime --package ./package search deployApp --source-kind shared-library
jenkins-knowledge runtime --package ./package get platform-lib:deployApp
jenkins-knowledge runtime --package ./package symbol-source platform-lib:deployApp
jenkins-knowledge runtime --package ./package source-files --source platform-lib --limit 50
jenkins-knowledge runtime --package ./package source sources/0123456789abcdef/vars/deployApp.groovy
jenkins-knowledge runtime --package ./package source sources/0123456789abcdef/vars/deployApp.groovy --start-line 10 --end-line 30
jenkins-knowledge runtime --package ./package source sources/0123456789abcdef/vars/deployApp.groovy --max-bytes 4096 --byte-offset 4096
```

Exact reads return the complete file. Optional line ranges are one-based and inclusive; explicit `--max-bytes` responses are marked as truncated and include the next byte offset; pass that value as `--byte-offset` to continue. Reads are local, checksum-verified, and bounded to 1 MiB. Use `--format text` for interactive output or the default JSON for agent workflows.
