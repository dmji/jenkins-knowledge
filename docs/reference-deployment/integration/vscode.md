# Configure the VS Code extension

The repository's VS Code extension is a thin client for the unified **jenkins-knowledge** CLI executable. It uses the Language Server Protocol over stdio and reads a selected local Knowledge Package through Runtime. It does not start Builder, contact Jenkins or remote Git, or run Git operations. For Shared Library Groovy-file scoping, the LSP reads local `.git/config` metadata only.

Install the platform-independent VS Code extension from a GitHub Release using **Extensions: Install from VSIX...**. The VSIX is shared by all supported platforms and does not include `jenkins-knowledge` or a Knowledge Package. Download the matching platform tool bundle and select a valid Knowledge Package (either the reference package or one collected from your own Jenkins). Configure `jenkinsKnowledge.serverPath` to the extracted `jenkins-knowledge` executable and `jenkinsKnowledge.packagePath` to the package directory.

To build the extension from source instead, use the following commands:

~~~sh
cd editors/vscode
npm ci
npm run compile
~~~

Configure the workspace:

~~~json
{
  "jenkinsKnowledge.serverPath": "/opt/jenkins-knowledge/tools/bin/jenkins-knowledge",
  "jenkinsKnowledge.packagePath": "/srv/jenkins-knowledge/production-pipelines",
  "jenkinsKnowledge.profile": "production-pipelines",
  "files.associations": {
    "Jenkinsfile": "groovy",
    "Jenkinsfile.*": "groovy",
    "*.jenkinsfile": "groovy"
  }
}
~~~

The package path can be absolute or relative to the workspace root. The optional profile must match the package manifest. The extension passes these settings to the LSP during initialization and synchronizes later configuration changes. Use **Jenkins Knowledge: Reload Knowledge Package** after publishing a new package. A failed reload clears old catalog results and diagnostics rather than retaining stale symbols.

## What users see

- **Completion:** Scripted Pipeline steps, globals, Shared Library symbols, and context-supported Core/plugin types. Declarative directives appear outside steps; script blocks use Scripted/Groovy scope. Matched Shared Library `.groovy` sources receive library-scoped symbols.
- **Signature Help:** known method/constructor overloads, active parameter, explicit parameter names/types, and evidence-backed inferred types. Calls to a `vars/foo.groovy` global such as `foo(...)` resolve through its `call(...)` method. Unknown types remain absent.
- **Hover:** exact-name overloads, parameter/return details, plugin availability, source revision/provenance, execution constraints, confidence, and selected profile.
- **Go to Definition:** a revision-pinned GitHub source link only when safe source-path evidence exists. No source link is invented when provenance is incomplete.
- **Diagnostics:** verified invalid Declarative contexts, unavailable plugin symbols, CPS incompatibility, and Script Security Sandbox rejection. Unknown or uninspected evidence is not reported as an error.

Jenkinsfile documents receive Pipeline catalog features. A `.groovy` document receives Shared Library features only when the local Git remote and repository-relative path match a source snapshot in the selected Knowledge Package. Other Groovy files continue to use installed Groovy tooling without Jenkins-specific catalog suggestions. This is a bounded catalog-backed assistant, not a complete Groovy parser or Pipeline execution validator.

For the full feature reference, direct LSP initialization/configuration contract, custom requests, and LSP-versus-MCP comparison, see the [AI agent and IDE interface guide]({{ '/interfaces.html' | relative_url }}). For the extension-host acceptance procedure, see the [VS Code extension README](https://github.com/dmji/jenkins-knowledge/blob/master/editors/vscode/README.md).
