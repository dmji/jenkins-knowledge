# Jenkins Knowledge for VS Code

## Install a release VSIX

Download `jenkins-knowledge-0.1.0.vsix` from the [GitHub Releases](https://github.com/dmji/jenkins-knowledge/releases) page. In VS Code, open the Extensions view, select the `...` menu, choose **Extensions: Install from VSIX...**, and select the downloaded file. The VSIX is platform-independent.

The extension starts `jenkins-knowledge lsp start` as a child process when a Groovy document activates it; users do not start the LSP manually. The extension requires two separate runtime inputs:

- The `jenkins-knowledge` executable from the platform-specific tool bundle matching your operating system and CPU architecture. The CLI starts the bundled LSP implementation with `lsp start`.
- A valid Knowledge Package directory, either the published reference package or one built from your own Jenkins instance.

Configure `jenkinsKnowledge.serverPath` (the unified CLI executable; leave empty to use `jenkins-knowledge` or `jenkins-knowledge.exe` from PATH) and `jenkinsKnowledge.packagePath` as described below. The VSIX does not bundle either dependency.

This is a thin VS Code client for the Rust language server in `crates/jenkins-lsp`. It coexists with installed Groovy tooling; ordinary Groovy parsing and language features remain the responsibility of that tooling. Jenkinsfile documents receive Pipeline catalog intelligence. Shared Library `.groovy` sources receive catalog features only when their local Git remote and repository-relative path match a pinned source file in the selected Knowledge Package; unrelated Groovy files remain isolated.

## Build

From the repository root:

```sh
cargo build --release -p jenkins-runtime --bin jenkins-knowledge
cargo build --release -p jenkins-lsp
cd editors/vscode
npm ci
npm run compile
```

## Configure

Set the following workspace settings:

```json
{
  "jenkinsKnowledge.serverPath": "target/release/jenkins-knowledge",
  "jenkinsKnowledge.packagePath": "target/fixture-package",
  "jenkinsKnowledge.profile": "fixture",
  "jenkinsKnowledge.groovyVersion": "2.4.21",
  "files.associations": {
    "Jenkinsfile": "groovy",
    "*.jenkinsfile": "groovy"
  }
}
```

Build the package before starting VS Code:

```sh
cargo run --manifest-path crates/knowledge-builder/Cargo.toml -- build profiles/fixture.yml target/fixture-package
```

The package path is resolved relative to the workspace. Set `jenkinsKnowledge.groovyVersion` to the project's Groovy compatibility version; it selects the version-bounded built-in GDK metadata used for static member resolution, completion, and definition stubs. The default is `2.4.21`. The Rust server validates the package using Runtime and rejects a configured profile mismatch. Changing `jenkinsKnowledge.packagePath` or `jenkinsKnowledge.profile` reloads a different local package selection; it does not run Builder, contact Jenkins or remote Git, or refresh the package contents. The LSP reads local `.git/config` metadata only to verify a Groovy file's repository identity. Use **Jenkins Knowledge: Reload Knowledge Package** to explicitly reload the selected local package/profile. Invalid configuration clears catalog results and diagnostics rather than retaining stale symbols.

## Extension-host acceptance

The reproducible acceptance suite launches a pinned VS Code 1.91.0 extension host with the real release `jenkins-knowledge` CLI. It starts from the Deep package collected from the ephemeral Jenkins 2.356 controller, then explicitly reloads deterministic primary and alternate packages built by Builder.

From the repository root, after `tests/jenkins-2.356/run.sh` has completed:

```sh
bash tests/jenkins-2.356/run-vscode-acceptance.sh
```

The host test exercises actual VS Code completion, hover, and Signature Help against the live package; Shared Library completion, hover, and revision-pinned definition against the primary package; the verified unavailable-plugin diagnostic; comment/string/unknown-name negative cases; package reload and stale-symbol isolation against the alternate package; and the absence of Jenkins-specific completion and hover in unrelated Groovy files. The same script also runs the fast extension-adapter test without launching VS Code. The integration workflow runs the host suite after the live Jenkins matrix; it never depends on a public Jenkins service.

## Features and limitations

- Scripted and Declarative Jenkinsfiles receive context-aware completion for registered Pipeline steps, globals, Declarative extensions, Shared Library symbols, and selected Jenkins core/plugin types.
- Groovy files in a local Shared Library checkout receive Shared Library completion, hover, definition, and Signature Help only when the Git remote and relative file path match the selected package's pinned source snapshot.
- Signature Help shows known overloads and parameter names; calls to a Shared Library global such as `deployApp(...)` resolve through the `call(...)` method in `vars/deployApp.groovy`. It shows only explicit or evidence-backed types and marks inferred types. Unknown types remain omitted.
- Hover includes overloads, parameters, return types, plugin availability, source revision/provenance, CPS/Sandbox constraints, confidence, and profile.
- Go-to-definition opens a revision-pinned GitHub source location when the catalog contains a safe file path.
- Diagnostics report only verified, explicit catalog evidence: invalid Declarative contexts, unavailable plugin symbols, CPS incompatibility, and sandbox rejection. Unknown or uninspected values are not errors.
- Ordinary Groovy source files continue to use the installed Groovy tooling without Jenkins catalog completions.
- Results come from one explicitly selected local Knowledge Package; symbols from other profiles are never mixed in.

## Smoke test

1. Build the fixture Knowledge Package and the Rust server.
2. Open a Groovy workspace containing a Jenkinsfile.
3. Configure the package path and profile as above, then reload the VS Code window.
4. In a Scripted Pipeline (`node { ... }`), type `sh`, a controller/plugin global, or a Shared Library global such as `deployApp`; verify completion appears. In a Declarative Pipeline, verify directives appear at pipeline/stage level and disappear inside `steps`.
5. Request Signature Help inside `Jenkins.getInstance()` or a known Shared Library global call; verify the active overload and parameter are selected without invented types. Hover an overloaded plugin method; verify parameter/return details, plugin/source revision, availability, provenance, constraints, confidence, and profile are shown.
6. Use Go to Definition on a Shared Library symbol with a recorded file path; verify the link opens the matching revision. Symbols without safe source locations should have no definition target.
7. Add a verified unavailable-plugin symbol or known CPS/Sandbox restriction to a fixture Jenkinsfile; verify a diagnostic includes source evidence. Remove the evidence or set it to `unknown`; verify the diagnostic disappears. Comments and strings must not trigger diagnostics.
8. Change the package path/profile or run **Jenkins Knowledge: Reload Knowledge Package**; verify completions, hover, and diagnostics switch together. Select a mismatched profile and verify old results and diagnostics are cleared.
9. Open the matching Shared Library checkout at `vars/deployApp.groovy`; verify completion, hover, go-to-definition, and Signature Help use the selected package snapshot. Change the Git remote or open an unrelated Groovy file; verify Jenkins-specific suggestions disappear while installed Groovy tooling remains active.

The extension host is intentionally limited to process startup and configuration forwarding. Catalog access and language intelligence remain in Rust.


## Automated extension-host acceptance

CI launches a real VS Code extension host against a sanitized Jenkins Knowledge Package produced by Builder and the compiled local LSP. The suite verifies extension activation, Jenkinsfile completion, hover, revision-pinned go-to-definition, Signature Help, verified unavailable-plugin diagnostics, exclusion of unrelated Groovy files, and clearing/restoring catalog results after a profile mismatch/reload. It uses only local fixture data and does not connect to Jenkins or Git. Run it from the repository root after building the fixture package and LSP:

```sh
mkdir -p target/vscode-acceptance-fixture
cp crates/jenkins-contract-tests/tests/fixtures/primary/{profile.yml,catalog.json,manifest.json} target/vscode-acceptance-fixture/
sed -i 's#https://example.test/fixture-library.git#https://github.com/example/fixture-library.git#' target/vscode-acceptance-fixture/catalog.json
rm -rf target/vscode-acceptance-package
cargo --locked run -p knowledge-builder -- build target/vscode-acceptance-fixture/profile.yml target/vscode-acceptance-package
cargo --locked build -p jenkins-runtime --bin jenkins-knowledge
cargo --locked build -p jenkins-lsp
JENKINS_KNOWLEDGE_PATH="$PWD/target/debug/jenkins-knowledge" \
JENKINS_KNOWLEDGE_PACKAGE="$PWD/target/vscode-acceptance-package" \
xvfb-run -a npm --prefix editors/vscode test
```

## Groovy and Pipeline snippets

The extension contributes package-independent Groovy language and Jenkins Pipeline snippets. See the [snippet reference](../../docs/editor-snippets.md) for trigger prefixes and the shared VS Code/Neovim set.
