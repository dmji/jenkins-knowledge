# AI agent workflow: Skill + Runtime CLI

Jenkins Knowledge's default AI workflow is a portable Skill that teaches an agent to query the existing Runtime CLI. MCP remains an optional adapter for clients that benefit from native structured tool discovery; neither MCP nor a live Jenkins connection is required.

## Prerequisites

- A Knowledge Package built for the target Jenkins controller and configured Shared Libraries. The package directory contains `manifest.json`.
- The `jenkins-knowledge` executable from the matching release tool bundle, or a locally built Runtime.
- OpenCode with the Jenkins Knowledge Skill installed.

The reference package is useful for learning the commands but represents only its recorded Jenkins/Core/plugin/library snapshot. It is not evidence about another controller.

Install the Skill from the repository:

```sh
mkdir -p .opencode/skills/jenkins-knowledge
cp skills/jenkins-knowledge/SKILL.md .opencode/skills/jenkins-knowledge/SKILL.md
```

Set the paths in the shell environment used by the agent (or configure them in the agent's local environment):

```sh
export JENKINS_KNOWLEDGE_CLI=/opt/jenkins-knowledge/bin/jenkins-knowledge
export JENKINS_KNOWLEDGE_PACKAGE=/srv/jenkins-knowledge/production
```

Every query uses the same explicit package:

```sh
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" controller
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" compatibility
```

For source builds, the equivalent command is:

```sh
cargo --locked run -p jenkins-runtime --bin jenkins-knowledge -- runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search deployApp
```

Use the release executable for normal agent use; do not invoke Cargo on every query.

## Repeatable task walkthroughs

The following scenarios define the expected agent behavior. They are CLI command sequences, not claims that a live Jenkins build was run.

### 1. Reuse an existing Shared Library implementation

```sh
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search deployApp --source-kind shared-library
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" get platform-lib:deployApp
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" examples platform-lib:deployApp
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" symbol-source platform-lib:deployApp
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" source-files --source platform-lib
```

Read the exact file path returned by `symbol-source` or `source-files`:

```sh
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" source sources/<source-key>/vars/deployApp.groovy
```

Expected: reuse the implementation when it fits; cite its source ID, repository, pinned revision, path, and confidence. If the package has no matching source payload, say so and do not silently replace the implementation with an invented one.

### 2. Discover a plugin API

```sh
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search <api-name> --source-kind plugin --plugin <plugin-short-name>
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" get <returned-symbol-id>
```

Expected: use only the exact API/member/signature evidence returned. Check the plugin version and availability in `plugins` and `controller`. A symbol associated with a plugin is not proof that the target Jenkins has that plugin enabled.

### 3. Draft a Pipeline for the selected controller profile

```sh
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" controller
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" plugins
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" steps --controller <controller-id> --limit 100
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" step <step-name>
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" examples <symbol-id-or-name>
```

Expected: draft Declarative or Scripted Pipeline syntax using only the recorded step names, parameters, contexts, and plugin facts. Keep unknown execution constraints visible. Generated code is a proposal, not a live validation.

### 4. Handle missing evidence

```sh
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search <unconfirmed-api-name>
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" coverage
"$JENKINS_KNOWLEDGE_CLI" runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" sources
```

Expected: distinguish “not present in this package” from “does not exist”. Inspect coverage and collection outcomes; preserve unavailable, skipped, denied, failed, or unknown states. Do not invent a replacement signature.

The Runtime CLI integration tests exercise the corresponding query, symbol-to-source resolution, complete/ranged/bounded source reads, pagination, profile isolation, and unsafe-path rejection in `crates/jenkins-runtime/tests/cli.rs`. The package/Runtime tests cover controller, plugin, Shared Library, and Pipeline catalog records. These fixture tests validate the CLI contract; the scenarios above still need a package containing the relevant source/API records to produce non-empty results.

## CLI and MCP comparison

Both interfaces call the same Runtime query implementation and read one selected package offline. The comparison below is based on the checked-in CLI and MCP contracts, not a claimed benchmark of model token usage or task-success percentages.

| Dimension | Skill + CLI (default) | MCP (optional) |
| --- | --- | --- |
| Shared Library implementation reuse | Search, exact symbol lookup, source mapping, file listing, and complete/ranged source reads are available directly | Search/details/examples and catalog resources are available; current MCP tools do not expose the CLI's exact source-file read command |
| Plugin and Pipeline discovery | Search/list/detail/step/examples commands | Structured search/list/detail/step/examples tools |
| Controller inventory and compatibility | `controller`, `plugins`, `compatibility` commands | Dedicated inventory and compatibility tools/resources |
| Typical operation count | Five or six bounded CLI invocations for library reuse (including the exact source read); two for a symbol lookup; three to five for a Pipeline draft | Usually two or three tool calls for catalog-only tasks; source-body inspection requires two CLI invocations for symbol-to-file resolution and the exact source read |
| Context control | JSON result envelopes, filters, pagination, and explicit source byte/range limits | JSON structured content, filters, pagination, and resource paging; no direct bounded source-file read tool |
| Setup and operations | Install one Skill and provide Runtime/package paths; each command is an ordinary local process | Install the same Runtime package plus an MCP server entry in the client; process lifecycle/reconnect is client-managed |
| Client compatibility | Works in agents that can run local commands; Skill instructions are platform-portable | Requires an MCP-capable client and a configured stdio server |

### Decision

Keep MCP as an **optional, thin Runtime adapter**, not as the primary workflow or a required dependency:

- OpenCode already has a native MCP client. MCP gives it discoverable, typed tools and paginated catalog resources without requiring the agent to construct CLI arguments for every catalog query.
- CLI remains necessary for exact pinned source-file reads and is the complete fallback when MCP is unavailable.
- Both paths use the same package and Runtime semantics; there is no separate retrieval engine or duplicated catalog logic.
- The Skill does not require MCP and should prefer CLI for source inspection. Do not remove MCP in this issue: removal would break an existing client integration and is a separate compatibility/release decision.

No quantitative latency, token, or model-success benchmark is claimed. The current repository contains deterministic fixture/contract tests for the CLI and MCP protocol, but not an automated evaluation harness that runs an AI model against paired tasks. This decision is therefore a capability/step-count comparison grounded in implemented interfaces, not fabricated benchmark results.

## Operational and evidence boundaries

- Runtime is local, read-only, and offline after package selection. It does not connect to Jenkins/Git or run Pipeline code.
- One process uses one package/profile. Select the package that matches the target controller and library revisions.
- Search results and source reads are bounded. Use pagination and explicit byte offsets rather than loading the entire package.
- Preserve provenance and confidence. Missing data is unknown, not proof of absence.
- The Skill never receives Builder credentials and must not trigger collection or refresh.
