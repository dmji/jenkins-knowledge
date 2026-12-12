local M = {}

---@class JenkinsKnowledgeOptions
---@field server_path? string Path or executable name for jenkins-knowledge
---@field package_path string Absolute path to a built Knowledge Package directory
---@field profile? string Expected package profile

---@param opts JenkinsKnowledgeOptions
function M.setup(opts)
  opts = opts or {}
  assert(type(opts.package_path) == "string" and opts.package_path ~= "",
    "jenkins_knowledge.setup: package_path is required")

  vim.filetype.add({
    filename = { Jenkinsfile = "groovy" },
    pattern = {
      ["Jenkinsfile%..+"] = "groovy",
      [".*%.jenkinsfile"] = "groovy",
    },
  })

  local package_path = vim.fn.fnamemodify(opts.package_path, ":p")
  local server_path = opts.server_path or "jenkins-knowledge"
  local executable = vim.fn.exepath(server_path)
  if executable == "" then
    vim.notify(
      ("Jenkins Knowledge LSP executable not found: %s. Install jenkins-knowledge or set server_path."):format(server_path),
      vim.log.levels.ERROR
    )
    return
  end

  vim.lsp.config("jenkins_knowledge", {
    cmd = { executable, "lsp", "start" },
    on_error = function(_, err)
      vim.notify(
        ("Jenkins Knowledge LSP process failed (%s): %s"):format(executable, tostring(err)),
        vim.log.levels.ERROR
      )
    end,
    on_exit = function(code, signal)
      if code ~= 0 or signal ~= 0 then
        vim.notify(
          ("Jenkins Knowledge LSP exited unexpectedly (%s): exit code %d, signal %d"):format(executable, code, signal),
          vim.log.levels.ERROR
        )
      end
    end,
    filetypes = { "groovy" },
    init_options = {
      packagePath = package_path,
      profile = opts.profile,
    },
    root_dir = function(bufnr, on_dir)
      local filename = vim.api.nvim_buf_get_name(bufnr)
      local root = vim.fs.root(bufnr, { ".git" }) or vim.fs.dirname(filename)
      on_dir(root)
    end,
  })

  vim.lsp.enable("jenkins_knowledge")
end

return M
