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
  local default_server = vim.fn.has("win32") == 1 and "jenkins-knowledge.exe" or "jenkins-knowledge"
  local server_path = opts.server_path or default_server

  if vim.fn.executable(server_path) ~= 1 then
    vim.notify(
      string.format("Jenkins Knowledge LSP executable '%s' was not found or is not executable; install jenkins-knowledge and check server_path", server_path),
      vim.log.levels.ERROR
    )
  end

  vim.lsp.config("jenkins_knowledge", {
    cmd = { server_path, "lsp", "start" },
    on_exit = function(code, signal)
      if code ~= 0 then
        vim.schedule(function()
          vim.notify(
            string.format("Jenkins Knowledge LSP '%s lsp start' exited with code %d (signal %d)", server_path, code, signal),
            vim.log.levels.ERROR
          )
        end)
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
