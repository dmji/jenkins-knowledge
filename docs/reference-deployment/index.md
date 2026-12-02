# Deployment reference

This section documents the **custom package path** for administrators collecting from their own Jenkins controller. If you do not administer a controller, start with the [prebuilt package guide]({{ '/prebuilt-packages.html' | relative_url }}) and browse the [published Releases](https://github.com/dmji/jenkins-knowledge/releases). Both paths use the same package contract and Runtime.

The [end-to-end custom deployment guide]({{ '/reference-deployment/guide.html' | relative_url }}) explains the complete workflow from controller access and Builder collection to local developer consumers. This section retains focused references for individual operations.

## Before collection

- [Prerequisites and compatibility]({{ '/reference-deployment/prerequisites.html' | relative_url }}) — toolchain, network, and compatibility evidence.
- [Connect a controller]({{ '/reference-deployment/integration/controller.html' | relative_url }}) — profile shape and endpoint constraints.
- [Permissions]({{ '/reference-deployment/integration/permissions.html' | relative_url }}) and [credentials]({{ '/reference-deployment/integration/credentials.html' | relative_url }}) — least privilege and secret handling.
- [Shared Libraries]({{ '/reference-deployment/integration/shared-libraries.html' | relative_url }}) — pinned revisions and scanner boundaries.

## Collection and consumers

For a feature-oriented explanation of the two consumer workflows, see the [AI agent and IDE interface guide]({{ '/interfaces.html' | relative_url }}): Skill + Runtime CLI for source-aware AI reuse, VS Code/Neovim LSP for editing, and optional MCP for structured tool discovery. The [Neovim 0.12.6/LazyVim guide]({{ '/neovim.html' | relative_url }}) and [AI agent workflow]({{ '/ai-agent-workflow.html' | relative_url }}) provide dedicated setup steps.

- [Collection profiles and commands]({{ '/reference-deployment/integration/collection.html' | relative_url }})
- [Package structure and completeness]({{ '/reference-deployment/integration/package.html' | relative_url }})
- [Runtime CLI and source retrieval]({{ '/reference-deployment/integration/runtime.html' | relative_url }})
- [AI agent Skill + CLI workflow]({{ '/ai-agent-workflow.html' | relative_url }})
- [VS Code extension]({{ '/reference-deployment/integration/vscode.html' | relative_url }})
- [Neovim 0.12.6 / LazyVim]({{ '/neovim.html' | relative_url }})
- [Optional MCP server]({{ '/reference-deployment/integration/mcp.html' | relative_url }})

## Operations

- [Refresh]({{ '/reference-deployment/operations/refresh.html' | relative_url }}) — explicit rebuild workflow and cache behavior.
- [Versioning and promotion]({{ '/reference-deployment/operations/versioning.html' | relative_url }}) — immutable releases and rollback.
- [Backup and restore]({{ '/reference-deployment/operations/backup-restore.html' | relative_url }})
- [Troubleshooting]({{ '/reference-deployment/operations/troubleshooting.html' | relative_url }})
- [Acceptance checklist]({{ '/reference-deployment/acceptance-tests.html' | relative_url }})

## Optional demo

The [Demo Environment]({{ '/reference-deployment/demo-environment/installation.html' | relative_url }}) is a disposable Jenkins 2.356 / Java 17 test fixture. It is not required for production integration and should not be mistaken for a production deployment recipe.

---

[Back to documentation home]({{ '/index.html' | relative_url }})
