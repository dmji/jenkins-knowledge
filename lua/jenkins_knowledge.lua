local M = {}

local function shared_library_root(filename)
  local directory = vim.fs.dirname(filename)
  while directory and directory ~= "" do
    local name = vim.fs.basename(directory)
    if name == "vars" or name == "src" or name == "resources" then
      return vim.fs.dirname(directory)
    end
    local parent = vim.fs.dirname(directory)
    if parent == directory then
      break
    end
    directory = parent
  end
end

---@class JenkinsKnowledgeOptions
---@field server_path? string Path or executable name for jenkins-lsp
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
  local server_path = opts.server_path or "jenkins-lsp"

  vim.lsp.config("jenkins_knowledge", {
    cmd = { server_path },
    filetypes = { "groovy" },
    init_options = {
      packagePath = package_path,
      profile = opts.profile,
    },
    root_dir = function(bufnr, on_dir)
      local filename = vim.api.nvim_buf_get_name(bufnr)
      local root = vim.fs.root(bufnr, { ".git" }) or shared_library_root(filename) or vim.fs.dirname(filename)
      on_dir(root)
    end,
  })

  vim.lsp.enable("jenkins_knowledge")
end

return M
