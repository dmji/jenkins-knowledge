# Jenkins Knowledge

**Build or consume a versioned Jenkins Knowledge Package — with or without administering Jenkins.**

Jenkins Knowledge separates administrator-controlled collection from two developer workflows. Builder reads the configured Jenkins controller and pinned Shared Libraries, then produces an immutable Knowledge Package with catalog metadata and source snapshots. AI agents use a portable Skill with the Runtime CLI; VS Code and Neovim use the LSP. MCP is optional. Consumers use the selected package locally without Jenkins credentials, remote Git access, or background collection.

<div class="guide-summary">
  <div><strong>For administrators</strong><span>Collect and publish an evidence-backed package from an existing controller</span></div>
  <div><strong>For developers</strong><span>Reuse pinned Shared Library code with an AI agent or edit Jenkinsfiles and library sources in an IDE</span></div>
  <div><strong>For operators</strong><span>Promote immutable releases and roll back without recollecting</span></div>
</div>

## Choose your starting point

- **No Jenkins controller to collect from?** Start with a [published prebuilt package]({{ '/prebuilt-packages.html' | relative_url }}). Releases include the package, Linux x86_64 and Windows x86_64 tool bundles, and one platform-independent VS Code VSIX. The VSIX still requires the matching platform `jenkins-knowledge` executable and a Knowledge Package. Browse the [GitHub Releases page](https://github.com/dmji/jenkins-knowledge/releases).
- **Need knowledge from your own Jenkins?** Follow the [custom deployment guide]({{ '/reference-deployment/guide.html' | relative_url }}). An administrator configures Builder for the real controller, Java runtime, plugin inventory, and Shared Libraries; developers consume the resulting package locally.

Both paths produce the same package contract and use the same offline Runtime. The [optional local demo]({{ '/reference-deployment/demo-environment/walkthrough.html' | relative_url }}) is a disposable Builder example, not a prerequisite for the prebuilt path.

## Reference material

- [AI agent workflow]({{ '/ai-agent-workflow.html' | relative_url }}) — portable Skill, Runtime CLI, OpenCode setup, realistic retrieval tasks, and CLI/MCP comparison.
- [AI agent and IDE interfaces]({{ '/interfaces.html' | relative_url }}) — Skill + CLI retrieval, VS Code/Neovim LSP features, and optional MCP tools/resources.
- [Architecture and trust boundaries]({{ '/architecture.html' | relative_url }}) — why collection and consumption are separate.
- [Catalog contract]({{ '/catalog-contract.html' | relative_url }}) — package schema, evidence, coverage, and completeness semantics.
- [Prebuilt package releases]({{ '/prebuilt-packages.html' | relative_url }}) — download, verify, extract, and use the versioned Jenkins 2.356 reference package.
- [Deployment acceptance checklist]({{ '/reference-deployment/acceptance-tests.html' | relative_url }}) — validate an integration before rollout.
- [Detailed deployment reference]({{ '/reference-deployment/index.html' | relative_url }}) — focused pages for individual operations.
- [Optional demo environment]({{ '/reference-deployment/demo-environment/walkthrough.html' | relative_url }}) — disposable Jenkins 2.356 / Java 17 fixture, not a production prerequisite.
- [Groovy lint rule catalog]({{ '/groovy-lint-rules/README.html' | relative_url }}) — CodeNarc rule inventory, static-analysis applicability, Jenkins CPS constraints, and native implementation mapping.

## Product components

- [Builder source and commands](https://github.com/dmji/jenkins-knowledge/tree/master/crates/knowledge-builder)
- [Runtime library, unified CLI, and optional MCP](https://github.com/dmji/jenkins-knowledge/tree/master/crates/jenkins-runtime)
- [LSP server](https://github.com/dmji/jenkins-knowledge/tree/master/crates/jenkins-lsp)
- [VS Code extension](https://github.com/dmji/jenkins-knowledge/tree/master/editors/vscode)
- [Neovim integration](https://github.com/dmji/jenkins-knowledge/tree/master/editors/neovim) — native LSP client setup and installation guidance

## Publishing

The site is built from `docs/` and deployed by the **Documentation Pages** GitHub Actions workflow. Pull requests validate the site without publishing it; merges to `master` trigger deployment.

## Editor snippets

See the [Groovy and Jenkins Pipeline snippet reference](editor-snippets.md) for the package-independent snippets available in VS Code and Neovim.
