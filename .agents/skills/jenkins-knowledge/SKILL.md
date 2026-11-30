---
name: Jenkins Knowledge
description: Inspect a selected offline Jenkins Knowledge Package before writing Jenkinsfiles or Shared Library code. Use verified signatures, pinned source, controller/plugin evidence, and report unknowns instead of guessing.
---

# Jenkins Knowledge

Use this skill whenever an answer or code change depends on Jenkins Pipeline steps, plugins, controller capabilities, Groovy types, or Shared Library APIs.

## Preconditions

- Require an explicit local Knowledge Package. Use `JENKINS_KNOWLEDGE_PACKAGE` if set; otherwise ask the user which package/profile to use. Never choose a package implicitly.
- Require `jenkins-runtime` on `PATH`, or use the absolute binary path supplied by the user.
- Invoke the CLI as `jenkins-runtime --package "$JENKINS_KNOWLEDGE_PACKAGE" ...`. JSON is the default output and is preferred for agent workflows.
- The package is a local snapshot. Do not contact Jenkins, Git, package registries, or external documentation to fill gaps unless the user explicitly asks for a separate research task.
- Do not start the MCP server by default. The Skill-first OpenCode path uses the Runtime CLI directly.

## Workflow

1. **Select the evidence scope.** Use `coverage`, `controller`, `plugins`, or `compatibility` only when the task needs those facts. Record the package profile.
2. **Find exact symbols.** Use `search` with a narrow query and filters such as `--kind step`, `--source-kind plugin`, `--source-kind shared-library`, `--plugin`, or `--controller`. Follow `hasMore` with `--offset`; do not dump the full catalog.
3. **Inspect before using.** Call `get <symbol-id>` for the exact signature, parameters, return type, source, confidence, and execution constraints. Use `step <name>` for Pipeline steps and `examples <symbol-id>` for catalog-backed examples.
4. **Inspect Shared Library implementation.** Call `symbol-source <symbol-id>`, then read the returned package-relative path with `source <path>`. Use `source-files --source <source-id>` to browse the pinned library snapshot. A source response with `complete: false` is not a complete file; continue using `nextByteOffset` with `--max-bytes` and `--byte-offset`.
5. **Generate Pipeline code only from evidence.** Check the selected controller profile and relevant plugin inventory, then inspect every step and Shared Library symbol used. Preserve exact names and supported parameters.
6. **Handle missing evidence conservatively.** An empty search means the selected package has no matching entry; it does not prove that the live Jenkins controller lacks the API. Report unknown, unavailable, partial, or not-collected facts explicitly. Never invent signatures, plugin versions, CPS/Sandbox behavior, or controller capabilities.

## Response requirements

- State the Knowledge Package profile used.
- Cite symbol IDs and source provenance. For Shared Libraries, include source ID, repository, and pinned revision.
- Preserve the catalog confidence value: `verified`, `inferred`, or `unknown`.
- Distinguish package evidence from assumptions and proposed code. Never claim that a generated Pipeline has been executed.
- Use `--format text` only when a concise interactive display is more useful; keep JSON for structured reasoning.

Read [workflow recipes](references/workflows.md) for tested command sequences and expected evidence.
