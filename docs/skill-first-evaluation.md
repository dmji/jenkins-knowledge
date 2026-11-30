---
title: Skill-first vs MCP evaluation
---

# Skill-first vs MCP evaluation

This is a deterministic interface-level evaluation for the OpenCode integration. It compares command/tool sequences and interface payload size; it is not a head-to-head benchmark of model reasoning quality.

The tested task fixtures cover a Shared Library implementation, plugin API discovery, controller-specific Pipeline authoring, and missing evidence. CLI behavior is exercised by `crates/jenkins-runtime/tests/cli.rs`; MCP behavior is covered by the tool/resource tests in `crates/jenkins-runtime/src/bin/mcp.rs`.

## Task comparison

Invocation counts are the minimum calls needed for each task with the selected package. Additional calls may be needed for overloaded symbols or pagination.

| Realistic task | Skill + CLI sequence | CLI calls | Current MCP sequence | MCP calls | Outcome |
|---|---|---:|---|---:|---|
| Reuse a Shared Library function and inspect implementation | `search` → `get` → `symbol-source` → `source` → `examples` | 5 | `search_api` → `get_api_details` → `get_usage_examples` | 3 | CLI succeeds. MCP returns symbol/provenance/examples but has no source-file read tool, so it cannot inspect implementation text. A hybrid MCP+CLI flow needs the source lookup/read commands as well. |
| Discover a plugin API | `search --source-kind plugin` → `get` → `plugins` | 3 | `search_api` → `get_api_details` → `get_controller_inventory` | 3 | Both succeed for evidence present in the selected package. |
| Draft a Pipeline for the selected controller | `controller` → `plugins` → `compatibility` → `search --kind step` → `get` | 5 | `get_controller_inventory` → `get_package_compatibility` → `search_api` → `get_pipeline_step` | 4 | Both expose the controller/plugin snapshot and exact step metadata. MCP needs one fewer call for the combined inventory. |
| Identify missing evidence | `search` → `coverage` | 2 | `search_api` → `get_package_compatibility` | 2 | Both can report that the selected package contains no match and preserve collection/compatibility uncertainty. |

**Task success:** Skill + CLI completes all four tasks (4/4). The current MCP surface completes three (3/4); the Shared Library implementation task is incomplete without switching to the CLI. MCP has fewer calls in some tasks, but it does not cover the full source-inspection workflow.

## Context footprint

The following byte counts are measured from the checked-in Skill and current MCP tool schemas. They are payload-size proxies, not model-token counts.

| Surface | Measured size | Loading behavior |
|---|---:|---|
| Skill discovery metadata (ID, name, description) | 283 bytes | Advertised to OpenCode; full Skill body is not loaded yet |
| Full `SKILL.md` | 3,355 bytes | Added only when the Skill is selected |
| MCP `tools/list` JSON schemas | 6,232 bytes for 7 tools | Direct tool mode exposes the schemas to the model |
| MCP resources | 17 resource URIs | Resource contents are fetched only when listed/read; the full catalog is not preloaded |

OpenCode documents that Skills are advertised by ID/name/description and loaded on demand, while MCP tools consume model context. The existing MCP configuration uses direct tool exposure (`codemode: false`); Code Mode can change the visible tool surface but does not add source-file reading to the current server. See the official [Skills loading documentation](https://opencode.ai/docs/skills/#loading) and [MCP context documentation](https://opencode.ai/docs/mcp-servers/#context).

Runtime command outputs are bounded and query-specific. CLI emits one JSON response. MCP tool responses contain both `structuredContent` and a pretty-printed text representation, so the raw MCP response also carries a duplicate representation of the same result. Exact dynamic output size depends on the selected package, query, result limit, and source range.

## Operational complexity

| Concern | Skill + CLI | MCP |
|---|---|---|
| Install | One Runtime binary from the tool bundle | MCP binary from the same bundle |
| Package selection | Explicit `--package` on each CLI invocation | One package per server process, selected at startup |
| OpenCode configuration | No MCP server configuration; Skill auto-discovery | `mcp.servers` local stdio entry and package path |
| Lifecycle | No persistent process | Server startup, connection status, reconnect/restart after package changes |
| Source implementation | Full source-file lookup and read | Provenance only; source body unavailable through current MCP tools |
| Portability | Portable Markdown Skill plus CLI | MCP-compatible client required |

## Decision

- **Default for OpenCode:** Skill-first CLI. It has the smaller discovery footprint, needs no server configuration, and is the only current path that can inspect pinned Shared Library implementation files.
- **MCP:** retain as an optional compatibility interface for MCP-native clients. It remains a thin adapter over Runtime methods; tool handlers delegate to `Runtime::search_page`, `get`, `examples`, `pipeline_step`, `controller_details`, and `compatibility_report`. No source retrieval logic is duplicated in MCP.
- Do not configure MCP automatically for OpenCode. Users who already depend on MCP can continue to use it for catalog search, details, examples, inventory, and compatibility.
- Do not remove MCP in this Skill-first change: the executable is shipped in the release tool bundle and has documented client configuration. Any removal requires a separate reviewed change after auditing release and client dependencies.

## Reproduction

1. Run the Runtime CLI integration tests: `cargo test -p jenkins-runtime --test cli`.
2. Run MCP contract tests: `cargo test -p jenkins-runtime --bin jenkins-mcp`.
3. Inspect the checked-in tool schemas in `crates/jenkins-runtime/src/bin/mcp.rs`; the counts above are for the current seven-tool surface and 17 resource URIs.
4. Recalculate Skill sizes from `.agents/skills/jenkins-knowledge/SKILL.md` if its instructions change.
