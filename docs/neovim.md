---
title: Neovim integration
---

# Neovim 0.12.6 and LazyVim

The concise editor-facing installation and configuration entry point is [editors/neovim/README.md](../editors/neovim/README.md). This page retains the detailed setup walkthrough and manual acceptance checklist.

Jenkins Knowledge provides a small Lua setup module for the unified `jenkins-knowledge` executable. The module configures the native Neovim LSP client; opening a matching Groovy buffer makes Neovim start `jenkins-knowledge lsp start` automatically. Do not start the server manually. The module does not implement catalog lookup in Lua. The LSP reads a local Knowledge Package and does not connect to Jenkins.

## Prerequisites

- Neovim **0.12.6**.
- The `jenkins-knowledge` executable from the matching [Jenkins Knowledge tool bundle](https://github.com/dmji/jenkins-knowledge/releases).
- A built Knowledge Package directory containing `manifest.json`. Use a package collected from the target Jenkins controller for controller-specific assistance.
- An absolute path to the executable if it is not on `PATH`, and an absolute package path.

The server advertises text synchronization, completion, Signature Help, hover, and go-to-definition. The Neovim client attaches to Groovy buffers; the Rust LSP enables Jenkinsfile intelligence for Jenkinsfile names and Shared Library intelligence only when the local Git remote and repository-relative path match a Shared Library source snapshot in the selected package. Other Groovy files receive no Jenkins-specific catalog features.

## Stock Neovim with the built-in package manager

Install the repository with Neovim 0.12's native `vim.pack` manager and add the Neovim subdirectory to the runtime path. The plugin modules live under `editors/neovim/lua/`.

In `init.lua`:

```lua
vim.pack.add({
  { src = "https://github.com/dmji/jenkins-knowledge" },
}, {
  load = function(plugin)
    vim.opt.rtp:prepend(plugin.path .. "/editors/neovim")
  end,
})

require("jenkins_knowledge").setup({
  server_path = "/opt/jenkins-knowledge/bin/jenkins-knowledge",
  package_path = "/srv/jenkins-knowledge/production-pipelines",
  profile = "production-pipelines",
})
```

If `jenkins-knowledge` is available on `PATH`, `server_path` may be omitted. `profile` is optional; when supplied, it must match the profile recorded in the package.

The module registers Jenkinsfile filename patterns as the `groovy` filetype, configures `vim.lsp.config`, and enables the `jenkins_knowledge` client for Groovy buffers. The client attaches to ordinary Groovy files as well so the Rust LSP can check whether a file belongs to a pinned Shared Library source snapshot; unrelated files receive no Jenkins-specific catalog suggestions.

## LazyVim

Create `lua/plugins/jenkins-knowledge.lua` in your LazyVim configuration:

```lua
return {
  {
    "dmji/jenkins-knowledge",
    lazy = false,
    config = function(plugin)
      vim.opt.rtp:prepend(plugin.dir .. "/editors/neovim")
      require("jenkins_knowledge").setup({
        server_path = "/opt/jenkins-knowledge/bin/jenkins-knowledge",
        package_path = "/srv/jenkins-knowledge/production-pipelines",
        profile = "production-pipelines",
      })
    end,
  },
}
```

Both installation paths call the same `setup()` function and use the same Rust LSP server. LazyVim is not a prerequisite for stock Neovim.

## Verify the integration

Run the headless configuration smoke test from the repository root with Neovim 0.12.6:

```sh
nvim --headless -u NONE -l tests/neovim/config-smoke.lua
```

Then perform an end-to-end check against a real package:

1. Start Neovim 0.12.6 and open a Jenkinsfile.
2. Run `:set filetype?`; it should report `filetype=groovy`.
3. Run `:checkhealth vim.lsp` and confirm `jenkins_knowledge` is enabled.
4. Run `:lua =vim.lsp.get_clients({ name = "jenkins_knowledge", bufnr = 0 })` and confirm that a client is attached.
5. Type a known Pipeline step followed by a dot to trigger completion, request Signature Help inside a known method/global call, hover a known symbol, and use the editor's definition action on a symbol with source-location evidence.
6. Open the matching local Shared Library checkout at a file such as `vars/deployApp.groovy`. Confirm that its Git remote and repository-relative path match the selected package's `manifest.sourceFiles`; then verify Shared Library completion, hover, Signature Help, and definition.

Open an unrelated `.groovy` file and confirm that the LSP client may attach but Jenkins-specific catalog suggestions remain absent. Standard Groovy tooling and the package-independent snippets continue to work.

## Troubleshooting

- **No client starts:** run `jenkins-knowledge lsp start` from a terminal to verify that the executable can start; check `server_path` and execute permissions.
- **Package cannot be opened:** confirm that `package_path` is an absolute path to a built package directory containing `manifest.json`.
- **Profile mismatch:** remove the optional `profile` setting or set it to the exact package profile.
- **No completion or hover in a Groovy source file:** confirm its canonical path is listed in `manifest.sourceFiles`, its repository-relative path matches the entry, and a local Git remote matches the recorded repository URL. Confirm the selected package contains the requested symbol.
- **Wrong filetype:** inspect `:set filetype?`; the module registers the supported Jenkinsfile naming patterns as Groovy.

See [AI agent and IDE interfaces]({{ '/interfaces.html' | relative_url }}) for the server's implemented capabilities and protocol details.

## Groovy and Pipeline snippets

Install the standalone snippets independently of the LSP and Knowledge Package:

```lua
require("jenkins_knowledge_snippets").setup()
```

See the [snippet reference](editor-snippets.md) for the common Groovy and Pipeline prefixes. Snippets are available in ordinary Groovy buffers and do not imply that a Pipeline step or plugin exists on the selected controller.
