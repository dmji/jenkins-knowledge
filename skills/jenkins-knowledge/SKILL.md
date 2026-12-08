---
name: jenkins-knowledge
description: Use Jenkins Knowledge before writing or reviewing Jenkins Pipeline, Jenkins plugin API, Groovy Shared Library, or Jenkins controller-specific code.
---

# Jenkins Knowledge

Use the selected Jenkins Knowledge Package as the evidence source for Jenkins-specific APIs. Prefer the CLI; MCP is an optional alternative for catalog queries.

## Locate the Runtime and package

Find the installed `jenkins-knowledge` executable and the package directory containing `manifest.json`. Use explicit absolute paths:

```sh
CLI="${JENKINS_KNOWLEDGE_CLI:-/opt/jenkins-knowledge/bin/jenkins-knowledge}"
PACKAGE="${JENKINS_KNOWLEDGE_PACKAGE:-/srv/jenkins-knowledge/production}"
"$CLI" runtime --package "$PACKAGE" controller
```

The CLI defaults to JSON. Add `--format text` only for human-readable inspection. The Runtime is offline and read-only. Do not run Builder, connect to Jenkins/Git, or refresh the package as part of a query.

## Workflow

1. **Identify the selected environment.** Run `controller`, `plugins`, `sources`, and `compatibility` when the target profile or its completeness matters. Preserve the package profile and source revisions in your answer.
2. **Search before inventing.** Use `search <query>` with the narrowest useful filters (`--kind`, `--source-kind`, `--source`, `--plugin`, `--controller`, `--context`, `--confidence`). Use `--limit` and `--offset` for bounded pagination.
3. **Inspect exact evidence.** Use `get <symbol-id-or-name>`, `step <step-name>`, and `examples <symbol-id-or-name>`. Prefer stable symbol IDs when names are ambiguous.
4. **Reuse Shared Library code.** Search with `--source-kind shared-library`; inspect the symbol and examples; resolve its exact implementation with `symbol-source <symbol-id>`; list files with `source-files --source <source-id>`; then read the package-relative path returned by Runtime with `source <package-relative-path>`.
5. **Check plugin APIs.** Search with `--source-kind plugin` and, where known, `--plugin <short-name>`. Inspect the exact result and its provenance before using the API in a Jenkinsfile.
6. **Draft against evidence.** Use only documented names, signatures, types, contexts, and plugin dependencies present in the selected package. State unknowns and assumptions explicitly.

## Source reads

Exact source reads return the complete file (up to the Runtime's 1 MiB per-read ceiling). For larger files, request a bounded range or use `--max-bytes`; if the JSON response says `truncated: true`, continue from `nextByteOffset` using `--byte-offset`. Never treat a truncated response as a complete implementation. Paths must come from `source-files` or `symbol-source`; do not construct paths from untrusted symbol text.

Example:

```sh
"$CLI" runtime --package "$PACKAGE" search deployApp --source-kind shared-library
"$CLI" runtime --package "$PACKAGE" get platform-lib:deployApp
"$CLI" runtime --package "$PACKAGE" examples platform-lib:deployApp
"$CLI" runtime --package "$PACKAGE" symbol-source platform-lib:deployApp
"$CLI" runtime --package "$PACKAGE" source-files --source platform-lib
# Read the exact package-relative path returned above:
"$CLI" runtime --package "$PACKAGE" source sources/<source-key>/vars/deployApp.groovy
```

## Evidence rules

- Preserve `verified`, `inferred`, and `unknown` confidence exactly as returned. Do not promote inferred evidence to verified.
- Do not fabricate parameter types, defaults, overloads, return types, plugin dependencies, Pipeline contexts, or API members.
- A missing search result means the selected package has no matching recorded evidence. It does **not** prove the live Jenkins controller lacks the API.
- Check `coverage`, collection outcomes, source inventory, and package profile before interpreting missing results. Partial, skipped, denied, failed, stale, or uninspected data must remain explicit.
- A matching Core/Java/plugin inventory is not proof that a Pipeline will execute successfully.
- Do not claim that generated code was run or validated against a live controller unless that separate validation actually occurred.

## OpenCode installation

Copy this directory into the project-level OpenCode skills directory:

```sh
mkdir -p .opencode/skills/jenkins-knowledge
cp skills/jenkins-knowledge/SKILL.md .opencode/skills/jenkins-knowledge/SKILL.md
```

OpenCode can then load the Skill for Jenkins-specific tasks. The CLI and package paths remain machine-specific configuration; do not commit workstation paths or credentials.
