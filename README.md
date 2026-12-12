# Jenkins Knowledge

Build and distribute verified Jenkins Pipeline API knowledge for IDEs and AI agents.

## Architecture

The application has two deliberately separate stages:

1. **Administrative collection (Builder):** an administrator maintains the controller and Shared Library profile and explicitly runs collection. Builder uses the configured Jenkins/Git credentials, gathers and validates source snapshots, and publishes a versioned Knowledge Package. Refresh is always an explicit administrative action.
2. **Developer and agent workflows:** developers use the unified CLI through the portable OpenCode Skill, or edit Jenkinsfiles and matching Shared Library Groovy sources through the LSP in VS Code/Neovim. MCP is an optional structured adapter for compatible agents. All consumers use one selected, already-built Knowledge Package; none contacts Jenkins or remote Git, accesses collection credentials, invokes Builder, refreshes data, or mutates the package. The LSP may read local Git configuration to verify that an open Groovy file belongs to a pinned Shared Library snapshot.

The **Knowledge Package** is the versioned handoff between these stages: manifest, catalog, pinned Shared Library source payloads, provenance, outcomes, and checksums. The **Catalog** remains the canonical symbol/API contract. Profiles select the exact controller snapshot and library revisions included in a package. Groovy stubs, MCP resources, editor completions, and documentation are derived from package evidence; they are not the source of truth.

See [the architecture and trust-boundary document](docs/architecture.md).

## Repository layout

```text
.devcontainer/  Reproducible VS Code Dev Container
crates/         Rust Builder, Runtime, scanners, validators, and LSP
Dockerfile.*    Separate Builder and Runtime images
schemas/        JSON Schemas for catalogs and package manifests
profiles/       Reproducible source selections
examples/       Example profiles and catalog data
scripts/        Local validation workflow
editors/vscode/ Thin VS Code extension host
editors/neovim/ Self-contained Neovim plugin, Lua modules, and documentation
```

## Design principles

1. Pin every Shared Library source to a Git commit SHA.
2. Keep controller- and plugin-specific APIs associated with their source snapshot.
3. Record provenance and confidence for every symbol.
4. Select API combinations through named profiles; do not silently mix library versions.
5. Keep runtime read-only and independent of Jenkins/Git credentials.
6. If API evidence is absent, report that it is unknown rather than inventing names or parameters.

## Implementation language and toolchain

Rust is the primary implementation language. Builder, Runtime, MCP server, CLI, catalog validation, scanners, and package tooling are implemented in Rust. Groovy is limited to Jenkins/Groovy compatibility, generated stubs, and fixtures. The VS Code extension host is a thin TypeScript layer required by the VS Code API.

The root Cargo workspace includes all ten Rust crates. The pinned stable toolchain installs `rustfmt` and `clippy`. No Gradle/JVM build system is used.

## Development environment

Open the repository in VS Code and choose **Reopen in Container**. The Dev Container provides Rust 1.100.0, Node.js 26.13.1 (npm 11.20.0), Git, and access to the host Docker engine. Its post-create step installs the VS Code extension dependencies.

Run the complete local validation from the repository root:

```sh
sh scripts/validate.sh
```

The script checks formatting without rewriting source. New Rust files and changed files whose base revision is already formatted are checked; pre-existing formatting drift in a legacy file is reported and preserved rather than silently rewritten. A deliberately unformatted fixture verifies that the read-only formatter check fails. The script also runs tests, Clippy, catalog schemas, deterministic fixture generation (two consecutive builds are compared), Runtime package loading, the MCP server, Jenkins LSP, VS Code extension compilation, both container image builds, and the Builder-to-Runtime handoff. It verifies the checked-out commit SHA and fails if validation changes tracked or untracked working-tree files. Run it from a clean checkout. Cargo outputs are written under `target/`; the fixture package is `target/fixture-package/`.

Individual workspace commands:

```sh
cargo fmt --all -- --check
cargo --locked test --workspace --all-targets
cargo --locked clippy --workspace --all-targets -- -D warnings
```

## Reproducible dependencies and lockfile policy

The repository commits the workspace `Cargo.lock` and VS Code `editors/vscode/package-lock.json`. CI and the Dev Container install the exact locked dependency graph (`cargo --locked` and `npm ci`); validation must not create, rewrite, or silently commit lockfiles.

Use the explicit refresh command when intentionally updating dependency resolution:

```sh
sh scripts/refresh-lockfiles.sh
```

Review both lockfile diffs with the manifest changes, then run the full validation before opening a dependency-update PR. Dependabot checks Cargo, npm, and GitHub Actions weekly. Workflow actions are pinned to immutable upstream commit SHAs with their release tags recorded as comments. The Rust compiler and Node/npm versions are pinned in `rust-toolchain.toml` and the workflow/Dev Container configuration.

## Catalog contract and validation

The canonical catalog contract is documented in [docs/catalog-contract.md](docs/catalog-contract.md). Validate catalog JSON and semantic source references with:

```sh
cargo --locked run -p catalog-validator -- examples/catalog/catalog.json schemas/catalog.schema.json
```

## Declarative Pipeline model

The Rust Declarative Pipeline model emits schema-compatible directive symbols with parent contexts, nesting constraints, and conservative confidence. See [model usage and limitations](crates/declarative-model/README.md).

## Jenkins Shared Library scanning

Scan configured Shared Library Git revisions and emit schema-validated catalogs with exact resolved commit provenance:

```sh
cargo --locked run -p shared-library-scanner -- libraries.json catalog.json
```

See [scanner usage and extraction limitations](crates/shared-library-scanner/README.md).

## Jenkins controller GDSL extraction

The Rust collector fetches the Pipeline DSL exposed by a configured controller and emits a schema-validated catalog. See [collector usage and compatibility notes](crates/jenkins-gdsl-collector/README.md).

## Building a Knowledge Package

Build from a profile. The checked-in fixture profile does not require Jenkins or Git access:

```sh
SOURCE_DATE_EPOCH=0 cargo --locked run -p knowledge-builder -- build profiles/fixture.yml target/fixture-package
```

The output contains `catalog.json`, `manifest.json`, and (when configured Shared Libraries are collected) pinned source payloads under `sources/`. Profiles may set `collectionProfile: quick|standard|deep` (default `quick`). The manifest records package/catalog schema versions, profile identity, build timestamp, source revisions, source provenance, tool version, SHA-256 checksums for the catalog and every source payload, and explicit package-level/per-source collection outcomes. Optional-source failures preserve successful data and mark the package partial; mandatory controller metadata failure aborts the build. The `checksums` object covers every declared payload; `manifest.json` is not self-checksummed. Runtime verifies every declared file before parsing the catalog and rejects missing files, invalid digests, duplicate entries, unsafe paths, and symbolic links. Set `SOURCE_DATE_EPOCH=0` for a stable timestamp and byte-identical fixture package output. See [Builder documentation](crates/knowledge-builder/README.md) for live collection and credential requirements.

## Read-only unified CLI

A package directory contains `manifest.json`, the catalog file named by its `catalog` field (currently `catalog.json`), and any pinned Shared Library source payloads declared by `manifest.sourceFiles`. Runtime embeds the manifest and catalog schemas in the executable, verifies every file listed in `manifest.checksums` with SHA-256 before parsing the catalog, and rejects packages with missing or mismatched files, malformed or duplicate checksum entries, unsafe paths, or symbolic links. Schema loading and package validation are independent of the process working directory. It performs no Jenkins, Git, or network access.

```sh
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime --package target/fixture-package search deploy
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime --package target/fixture-package --profile fixture list --kind step
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime --package target/fixture-package get deployApp
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime --package target/fixture-package examples deployApp
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime --package target/fixture-package step sh
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime --package target/fixture-package source-files --source platform-lib
cargo --locked run -p jenkins-knowledge --bin jenkins-knowledge -- runtime --package target/fixture-package symbol-source platform-lib:deployApp
```

The optional `--profile` must match the package manifest; selecting another profile requires selecting its package explicitly. Results include the source snapshot, profile, and confidence.

## Unified CLI

The `jenkins-knowledge` command groups Runtime, LSP, MCP, package build/validation, configuration inspection, and shell completion under one namespace-based interface. The release provides no `jk` CLI binary; users may optionally define a local `jk` alias in their shell profile (see the [CLI reference](docs/cli.md)). See the [CLI reference](docs/cli.md) for command help, package discovery, color, completion setup, and optional local aliases.

## AI agent workflow: Skill + CLI

Install the portable Skill from `skills/jenkins-knowledge/SKILL.md` into `.opencode/skills/jenkins-knowledge/SKILL.md` and provide the local Runtime executable plus a selected Knowledge Package. The Skill teaches an agent to search catalog evidence, inspect exact symbol details/examples, resolve pinned Shared Library source files, and preserve unknown type/API information. MCP is optional; the CLI can complete the workflow without an MCP server. See [the AI agent workflow and CLI/MCP comparison](docs/ai-agent-workflow.md).

## Read-only MCP server (optional)

Build and launch the MCP stdio server against one explicit Knowledge Package:

```sh
cargo --locked run -p jenkins-runtime --bin jenkins-mcp -- --package ./target/fixture-package
```

The server exposes search_api, get_api_details, list_api, get_usage_examples, and get_pipeline_step, plus catalog resources. It is read-only and never connects to Jenkins or executes Pipeline steps. See [MCP server documentation](runtime/mcp.md).

## Container images

Build the Builder and Runtime release binaries once before packaging either image. Both images consume these same workspace artifacts; Docker does not compile Rust:

```sh
cargo --locked build --release -p knowledge-builder -p jenkins-runtime -p jenkins-knowledge
docker build -f Dockerfile.builder -t jenkins-knowledge-builder .
docker build -f Dockerfile.runtime -t jenkins-knowledge-runtime .
```

The Docker build context includes only the two required release executables from `target/release/`; other Cargo build artifacts remain excluded by `.dockerignore`.

The Builder image includes the compiled Builder, Git, and CA certificates for source collection. Pass credentials at runtime through environment variables or a Git credential helper; never bake them into an image. For an offline fixture build, mount the repository and an output directory:

```sh
docker run --rm \
  -v "$PWD:/workspace" \
  -v "$PWD/target:/output" \
  -w /workspace \
  jenkins-knowledge-builder \
  build profiles/fixture.yml /output/fixture-package
```

The Runtime image contains only the read-only MCP executable with embedded schemas and CA certificates. Mount a prebuilt package at `/package`:

```sh
docker run --rm -i -v "$PWD/target/fixture-package:/package:ro" jenkins-knowledge-runtime
```

It contains no Git client, Rust toolchain, Builder, or Jenkins credentials.

## Local Jenkins 2.356 demo

An optional Docker Compose environment starts an isolated Jenkins 2.356/Java 17 controller with the exact plugin lock used by the live compatibility test. It builds a local Knowledge Package, exposes the unified CLI, optional MCP, and LSP, and verifies the VS Code extension against a pinned Shared Library. It does not connect to a production Jenkins controller. See [the local demo guide](demo/README.md).

## VS Code integration

The VS Code extension is distributed as one platform-independent VSIX. It uses the platform-specific `jenkins-knowledge` executable and an explicitly selected Knowledge Package. The LSP provides Pipeline completion, Signature Help, hover, navigation, and evidence-based diagnostics in Jenkinsfiles. It enables Shared Library completion/hover/navigation/signatures in local `.groovy` files only when the Git remote and repository-relative path match a pinned source snapshot in the selected package; unrelated Groovy projects retain their normal Groovy tooling without Jenkins-specific suggestions. The same LSP features are available in Neovim 0.12.6 through its built-in client. The Neovim plugin lives under `editors/neovim/`; add that subdirectory to Neovim's runtime path when installing the monorepo through a plugin manager.

Install the VSIX through **Extensions: Install from VSIX...**, then configure `jenkinsKnowledge.serverPath` and `jenkinsKnowledge.packagePath`. See [VS Code setup and smoke tests](editors/vscode/README.md), the [Neovim integration entry point](editors/neovim/README.md), the [detailed Neovim guide](docs/neovim.md), and the [editor snippet reference](docs/editor-snippets.md). Build the unified CLI and embedded LSP with `cargo --locked build --release -p jenkins-knowledge`. The [Groovy LSP parity fixture suite](docs/groovy-lsp-parity.md) documents deterministic capability regression tests and the upstream comparison status.


## Choose a Knowledge Package

There are two ways to get a package; both use the same format and the same offline Runtime:

- **Start without Jenkins:** download a versioned Jenkins 2.356 / Java 17 reference package and the matching Linux x86_64 or Windows x86_64 tool bundle from the [GitHub Releases page](https://github.com/dmji/jenkins-knowledge/releases), verify their SHA-256 assets, then use the Skill + unified CLI or configure an editor. Install the separate platform-independent VSIX for VS Code; MCP is optional.
- **Use your own Jenkins:** an administrator runs Builder against the actual controller, Java runtime, plugin inventory, and configured Shared Libraries. Developers then consume that custom package locally; they do not need Builder credentials.

The [package lifecycle guide](docs/prebuilt-packages.md) explains both paths, exact commands, manifest and compatibility-report interpretation, and how reference packages are updated. The [local Jenkins demo](demo/README.md) is a separate disposable Builder example, not a prerequisite for the prebuilt path.

## Published documentation

The [Jenkins Knowledge reference deployment and operations guide](docs/index.md) covers integration with an existing Jenkins controller, collection profiles, package publication, the Skill + CLI AI workflow, VS Code/Neovim setup, optional MCP, and the isolated demo environment. Enable GitHub Pages in repository Settings → Pages and select **GitHub Actions** as the build and deployment source.
