-- Run with: nvim --headless -u NONE -l tests/neovim/config-smoke.lua
package.path = "editors/neovim/lua/?.lua;" .. package.path

local setup = require("jenkins_knowledge").setup
setup({
  server_path = "/tmp/jenkins-knowledge",
  package_path = "/tmp/jenkins-knowledge-package",
  profile = "smoke-test",
})

local config = vim.lsp.config.jenkins_knowledge
assert(config, "LSP config was not registered")
assert(config.cmd[1] == "/tmp/jenkins-knowledge", "server executable was not configured")
assert(config.cmd[2] == "lsp" and config.cmd[3] == "start", "unified LSP command arguments were not configured")
assert(config.init_options.packagePath == vim.fn.fnamemodify(
  "/tmp/jenkins-knowledge-package", ":p"
), "package path was not passed to initialize")
assert(config.init_options.profile == "smoke-test", "profile was not passed to initialize")
assert(vim.lsp.is_enabled("jenkins_knowledge"), "LSP config was not enabled")
assert(vim.tbl_contains(config.filetypes, "groovy"), "Groovy filetype is not enabled")

assert(vim.filetype.match({ filename = "Jenkinsfile" }) == "groovy")
assert(vim.filetype.match({ filename = "Jenkinsfile.ci" }) == "groovy")
assert(vim.filetype.match({ filename = "build.jenkinsfile" }) == "groovy")

local workspace = vim.fn.tempname()
vim.fn.mkdir(workspace, "p")
local buffer = vim.api.nvim_create_buf(false, true)
vim.api.nvim_buf_set_name(buffer, workspace .. "/vars/build.groovy")
local started = false
config.root_dir(buffer, function()
  started = true
end)
assert(started, "Groovy files should attach so the LSP can verify pinned Shared Library provenance")

started = false
vim.api.nvim_buf_set_name(buffer, workspace .. "/Jenkinsfile")
config.root_dir(buffer, function(root)
  assert(type(root) == "string" and root ~= "", "Jenkinsfile should resolve a workspace root")
  started = true
end)
assert(started, "Jenkinsfile should start Jenkins Knowledge")

require("jenkins_knowledge_snippets").setup()
local snippet_autocmds = vim.api.nvim_get_autocmds({ group = "JenkinsKnowledgeSnippets", event = "FileType" })
assert(#snippet_autocmds > 0, "Groovy snippet autocmd was not registered")
vim.api.nvim_set_current_buf(buffer)
vim.bo[buffer].filetype = "groovy"
vim.api.nvim_exec_autocmds("FileType", { pattern = "groovy", modeline = false })
local groovy_map = vim.fn.maparg("g-if", "i", false, true)
assert(groovy_map.buffer == 1, "Groovy snippets should be buffer-local")
assert(groovy_map.desc == "Expand g-if snippet", "Groovy snippet mapping is missing")
local plain_buffer = vim.api.nvim_create_buf(false, true)
vim.api.nvim_buf_set_name(plain_buffer, workspace .. "/notes.txt")
vim.api.nvim_set_current_buf(plain_buffer)
vim.bo[plain_buffer].filetype = "text"
vim.api.nvim_exec_autocmds("FileType", { pattern = "text", modeline = false })
local plain_map = vim.fn.maparg("j-pipeline", "i", false, true)
assert(plain_map.buffer ~= 1, "Jenkins snippets must not be installed for unrelated filetypes")
vim.api.nvim_buf_delete(plain_buffer, { force = true })
vim.api.nvim_buf_delete(buffer, { force = true })
vim.fn.delete(workspace, "rf")
print("Neovim Jenkins Knowledge configuration and snippets smoke test passed")
vim.cmd("qa!")
