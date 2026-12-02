---
title: Editor snippets
---

# Groovy and Jenkins Pipeline snippets

Jenkins Knowledge ships native snippets for VS Code and Neovim. They are independent of the Knowledge Package and do not require a Jenkins connection. Both editors use the same trigger prefixes and placeholder intent.

## Groovy language snippets

| Prefix | Expansion |
| --- | --- |
| g-if, g-ife, g-switch | Conditions and switch |
| g-for, g-each | Loops and collection iteration |
| g-closure, g-def | Closures and methods |
| g-try | try/catch/finally |
| g-list, g-map | List and map literals |
| g-find, g-collect | Common collection operations |

## Jenkins Pipeline snippets

| Prefix | Expansion |
| --- | --- |
| j-pipeline | Declarative Pipeline skeleton with stages and post |
| j-stage | Declarative stage |
| j-post | Post-condition block |
| j-parallel | Parallel stages |
| j-node | Scripted Pipeline node block |
| j-credentials | withCredentials binding |

Pipeline snippets are templates, not proof that a step or plugin is installed on a controller. Replace credential IDs, variables, labels, and command placeholders with values appropriate to the target environment. No secret value is inserted.

## VS Code

The extension contributes native Groovy snippets. Type a prefix in a Groovy document and select the matching completion. The VSIX contains these snippets; no Knowledge Package or LSP process is required to expand them.

## Neovim

The repository exposes the standalone jenkins_knowledge_snippets Lua module. It uses Neovim's built-in vim.snippet.expand() and buffer-local insert-mode mappings; it adds no plugin dependency.

```lua
require("jenkins_knowledge_snippets").setup()
```

Call this independently of require("jenkins_knowledge").setup(). The mappings are installed for Groovy filetypes only, so they work in ordinary Groovy files without configuring a Jenkins Knowledge Package. Type the same prefix to expand it.

## Validation

The VS Code test suite validates the registered snippet files, required prefix set, descriptions, and tab stops. The Neovim 0.12.6 headless smoke test verifies that snippet mappings are installed for Groovy buffers and not installed for unrelated filetypes.
