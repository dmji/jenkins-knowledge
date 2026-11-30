# Optional read-only MCP server

For OpenCode, the recommended default is the portable Skill plus Runtime CLI in [docs/reference-deployment/integration/opencode-skill.md](../docs/reference-deployment/integration/opencode-skill.md); MCP is not required for that workflow. Keep this server for clients that need native MCP tools/resources.

The jenkins-mcp binary exposes one validated Knowledge Package over the Model Context Protocol (MCP) stdio transport. It belongs to the user-query stage and reads the selected package only: it never connects to Jenkins or Git, starts collection, invokes Builder, accesses collection credentials, refreshes knowledge, executes Pipeline steps, or modifies package files.

## Build and launch

Run from the repository root so the JSON schemas are available:

```sh
cargo build --manifest-path crates/jenkins-runtime/Cargo.toml --bin jenkins-mcp
cargo run --manifest-path crates/jenkins-runtime/Cargo.toml --bin jenkins-mcp -- --package ./target/fixture-package
```

A package is mandatory. JENKINS_KNOWLEDGE_PACKAGE may be used instead. One server process serves exactly one package/profile. To switch profiles, launch another process with that profile's package; results never mix library versions.

## MCP client configuration

For the current OpenCode configuration shape, see [the optional OpenCode MCP guide](../docs/reference-deployment/integration/mcp.md). The generic `mcpServers` example below is for clients that use that configuration convention, not OpenCode.

```json
{
  "mcpServers": {
    "jenkins-knowledge": {
      "command": "cargo",
      "args": ["run", "--quiet", "--manifest-path", "/path/to/jenkins-knowledge/crates/jenkins-runtime/Cargo.toml", "--bin", "jenkins-mcp", "--", "--package", "/path/to/knowledge-package"]
    }
  }
}
```

For a prebuilt binary, use its absolute path as command and remove the Cargo arguments.

## Tools

All tools accept JSON object arguments and return catalog data as MCP text content. Search and list share the Runtime query contract; results preserve profile, source snapshot, confidence, and provenance.

| Tool | Input | Behavior |
| --- | --- | --- |
| search_api | query?, kind?, source?, controller?, sourceKind?, context?, plugin?, owner?, type?, confidence?, offset?, limit? | Case-insensitive bounded search across Pipeline steps, globals, Declarative constructs, Groovy types/members, and Shared Library APIs |
| get_api_details | name_or_id | Exact symbol details; ambiguous names are errors |
| list_api | kind?, source?, controller?, sourceKind?, context?, plugin?, owner?, type?, confidence?, offset?, limit? | Bounded symbol listing |
| get_usage_examples | name_or_id | Catalog-backed examples and provenance |
| get_pipeline_step | name | Exact Jenkins Pipeline step details |
| get_controller_inventory | — | Controller identity, Core/plugin inventory, capability status, collection outcomes, package freshness, provenance, and a conservative compatibility summary |
| get_package_compatibility | targetEnvironment? | Package environment/completeness and warnings; optionally compares exact Core, Java, vendor, and complete plugin inventory supplied by the caller, offline |

Valid confidence values are `verified`, `inferred`, and `unknown`. The default result limit is 50; callers may request 1–100 and use `offset` for bounded pagination. Results are sorted by name and then symbol ID. Controller, source kind, context, plugin, owner, and type filters use explicit catalog metadata and never infer missing values. Unknown or uninspected CPS, Sandbox, context, and plugin-availability data remains explicitly unknown in results.

`get_controller_inventory` and the matching resource return the selected package only. Plugin inventory status and capability status are independent of the presence of partial entries: an inventory without an explicit availability capability is `partial`, an unknown or permission-limited inventory is not reported as complete, and an empty unqualified inventory remains `unknown`. `freshness.controllerObservedAt` is the recorded controller snapshot time; `packageGeneratedAt` comes from the manifest `createdAt` timestamp. Missing controller observation time is reported as unknown rather than inferred from package generation time.

`get_package_compatibility` does not connect to Jenkins. Without `targetEnvironment`, comparison is `not-compared` and compatibility is `unknown`. A supplied target object may contain `coreVersion`, `javaVersion`, `javaVendor`, and a complete `plugins` array of `{shortName, version}` records. Exact environment differences are reported as `environment-different`; an exact match with complete package data is only `not-proven`, never `compatible`, because version equality does not establish API, configuration, or Pipeline compatibility. The supplied target metadata is a caller assertion and is not independently verified. Missing metadata and partial collection remain explicit warnings.

## Resources

- jenkins://catalog/manifest — selected package manifest, including optional package collection completeness and per-source outcomes.
- jenkins://catalog/collection — normalized package completeness and per-source collection outcomes; older packages without this metadata report status `unknown`.
- jenkins://catalog/controller-inventory — combined controller identity, Jenkins Core and plugin sources/inventory, capability status, controller/package collection outcomes, profile, snapshot timestamps, provenance, and compatibility summary.
- jenkins://catalog/compatibility — offline package environment/completeness report without a target environment.
- jenkins://catalog/libraries — pinned Shared Library source snapshots.
- jenkins://catalog/pipeline-steps — bounded Pipeline step symbols.
- jenkins://catalog/coverage — collection coverage records for the selected profile.
- jenkins://catalog/profiles/{profile} — selected profile metadata; only the loaded profile is served.

The server implements initialize, ping, tools/list, tools/call, resources/list, and resources/read over newline-delimited JSON-RPC stdio. It exposes no mutation tools or resource subscriptions.

The current MCP tool set exposes catalog details and source provenance, not full Shared Library source content. Use the Runtime CLI's `symbol-source` and `source` commands for pinned implementation reads. MCP remains a thin adapter over Runtime query methods; it does not duplicate catalog or source-resolution logic.
