# Jenkins Knowledge for Neovim

The Neovim integration is a self-contained Lua plugin under this directory. It configures Neovim's built-in LSP client to start `jenkins-knowledge lsp start` automatically for Groovy buffers; do not start the server manually. It does not add a second language server, catalog implementation, or mandatory plugin dependency.

## Requirements

- Neovim **0.12.6** (the version used by the current integration and smoke test).
- The `jenkins-knowledge` executable from the matching [Jenkins Knowledge tool bundle](https://github.com/dmji/jenkins-knowledge/releases), or a locally built executable.
- A built Knowledge Package directory containing `manifest.json`.

## Install

The repository is a monorepo, so the Neovim plugin root is `editors/neovim/`, not the repository root. Plugin managers must add that subdirectory to Neovim's runtime path.

### Stock Neovim 0.12+

Use the native `vim.pack` manager. Its `load` callback receives the installed repository path, allowing the plugin subdirectory to be added to `runtimepath`:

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

### LazyVim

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

If `jenkins-knowledge` (or `jenkins-knowledge.exe` on Windows) is on `PATH`, omit `server_path`. `package_path` is required and must point to a built package; `profile` is optional and, when supplied, must match the package manifest. Use absolute paths to avoid ambiguity.

## Capabilities

The integration configures Neovim's native LSP client for Groovy buffers and registers common Jenkinsfile filename patterns as Groovy. The Rust server provides:

- Pipeline completion and Signature Help.
- Hover and go-to-definition where catalog evidence is available.
- Jenkins-specific intelligence for Jenkinsfiles.
- Shared Library intelligence in local Groovy files only when their Git remote and repository-relative path match a pinned source snapshot in the selected package.

Unrelated Groovy files do not receive Jenkins-specific catalog suggestions. The integration does not execute Groovy or Pipeline code and does not connect to Jenkins.

The standalone snippet module is available as `require("jenkins_knowledge_snippets").setup()`. It does not require the LSP or a Knowledge Package.

## Verify

From the repository root, run the configuration smoke test:

```sh
nvim --headless -u NONE -l tests/neovim/config-smoke.lua
```

This headless configuration test verifies module loading, LSP configuration/enablement, filetype registration, root resolution, and snippets. It does **not** launch `jenkins-knowledge` or prove end-to-end protocol communication.

For an end-to-end check, open a Jenkinsfile with a real package configured, verify `:checkhealth vim.lsp` and an attached `jenkins_knowledge` client, then exercise completion, Signature Help, hover, and definition. For Shared Library features, open a matching checkout and verify its remote and relative path are present in the selected package.

## Configuration and troubleshooting

The setup module accepts:

| Option | Required | Meaning |
| --- | --- | --- |
| `package_path` | Yes | Path to a built Knowledge Package directory |
| `server_path` | No | `jenkins-knowledge` path or executable name; defaults to `jenkins-knowledge` on `PATH` |
| `profile` | No | Expected package profile; must match the manifest when set |

- **No client starts:** check `server_path`, executable permissions, and whether `jenkins-knowledge lsp start` starts from a terminal.
- **Package fails to load:** verify that `package_path` points to a directory containing `manifest.json`.
- **No Jenkins suggestions in a Shared Library file:** verify the selected package contains the file and that its repository identity matches the local Git remote and relative path.
- **Wrong filetype:** inspect `:set filetype?`; supported Jenkinsfile naming patterns are registered as Groovy.

For the full setup walkthrough and detailed manual acceptance checklist, see [the Neovim integration guide](../../docs/neovim.md). For snippets, see [the shared editor snippet reference](../../docs/editor-snippets.md).
