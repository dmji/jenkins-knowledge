# OpenCode Skill-first integration

The recommended OpenCode workflow uses the portable Jenkins Knowledge Skill and the local `jenkins-runtime` CLI. It does **not** require an MCP server, an OpenCode plugin, or a network service.

The Skill is stored at `.agents/skills/jenkins-knowledge/SKILL.md`. OpenCode discovers `.agents/skills` as a project-compatibility location and can load the Skill explicitly with `@jenkins-knowledge`. The same Skill directory can be reused by other agent systems that support the Agent Skills layout.

See the official [OpenCode Skills guide](https://opencode.ai/docs/skills/) for discovery, IDs, loading, and permissions.

## Requirements

- OpenCode with Skills support.
- The `jenkins-runtime` executable from the Jenkins Knowledge platform tool bundle.
- A local Knowledge Package containing `manifest.json`.
- A package selected for the controller/profile relevant to the task.

The Runtime is read-only and offline. It reads the selected package; it does not connect to Jenkins/Git, refresh knowledge, or execute Pipeline code.

## Install and select a package

Extract the platform tool bundle after verifying its adjacent SHA-256 file. Add the extracted `bin` directory to `PATH`, then select the package in the shell that starts OpenCode.

Linux/macOS:

```sh
export PATH="/opt/jenkins-knowledge/tools/bin:$PATH"
export JENKINS_KNOWLEDGE_PACKAGE="/srv/jenkins-knowledge/production-pipelines"
opencode
```

Windows PowerShell:

```powershell
$env:PATH = "C:\Tools\jenkins-knowledge\bin;$env:PATH"
$env:JENKINS_KNOWLEDGE_PACKAGE = "C:\JenkinsKnowledge\production-pipelines"
opencode
```

The CLI still receives the package explicitly through `--package`; the environment variable is a convenient selection value for the Skill's shell commands. If no package is selected, the agent must ask which package/profile to use rather than silently choosing one.

## Verify the Skill and CLI

From the repository or workspace containing `.agents/skills/jenkins-knowledge/SKILL.md`:

1. Start OpenCode from that workspace.
2. Mention `@jenkins-knowledge` in a prompt, or allow OpenCode to select the advertised Skill when the task is relevant.
3. Confirm the CLI is available:

```sh
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" coverage
```

4. Ask a task-specific question, for example:

> Use @jenkins-knowledge to find the Shared Library function deployApp. Inspect its exact signature, pinned implementation, and catalog-backed examples. Do not invent missing behavior.

OpenCode lists a Skill's ID, name, and description before loading it. The full Markdown body is added only when the Skill is selected; supporting references are read on demand. This keeps the default prompt surface small. See [OpenCode Skill loading](https://opencode.ai/docs/skills/#loading).

## Typical CLI workflow

The Skill uses targeted Runtime commands:

```sh
# Shared Library function and implementation
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search deployApp --source-kind shared-library
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" get <symbol-id>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" symbol-source <symbol-id>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" source <package-relative-path>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" examples <symbol-id>

# Plugin API and target controller
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" search <api-name> --source-kind plugin --plugin <plugin-id>
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" controller
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" plugins
jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" compatibility
```

JSON is the default output for agents. Use `--limit` and `--offset` for bounded pagination. Use `--format text` for an interactive terminal view. For source reads, exact reads return the complete file; explicit line/byte ranges and truncation metadata are described in the [Runtime CLI guide]({{ '/reference-deployment/integration/runtime.html' | relative_url }}).

## Optional MCP integration

MCP remains available for clients that require native MCP tool/resource discovery. It is not part of the recommended OpenCode setup and should not be configured just to use this Skill.

The current MCP server exposes seven read-only catalog tools and 17 resources. It supports search, symbol details, examples, Pipeline steps, controller inventory, and compatibility. It returns source provenance but does not expose the new full source-file reader; use the CLI Skill when implementation text is required.

If MCP is already used by a client, it remains supported as an optional adapter over the same Runtime. It is shipped in the tool bundle and is not removed by this change. Any future removal must be a separate reviewed change after checking release assets and client dependencies. See [optional MCP setup]({{ '/reference-deployment/integration/mcp.html' | relative_url }}).

## Boundaries

- The Skill does not select a package implicitly or combine multiple profiles.
- Empty search results mean the selected package has no matching evidence; they do not prove the live controller lacks the API.
- Unknown plugin availability, versions, CPS/Sandbox behavior, and controller capabilities remain unknown.
- Generated Jenkinsfiles are proposals based on package evidence; the Runtime does not execute them.
- Do not use the Skill as a substitute for Builder collection or administrative credentials.

## Evaluation

See the [Skill-first vs MCP workflow evaluation]({{ '/skill-first-evaluation.html' | relative_url }}) for task success, invocation counts, context footprint, and the MCP retention decision.
