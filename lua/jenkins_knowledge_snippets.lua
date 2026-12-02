local M = {}
local snippets = {
  { "g-if", "if (\${1:condition}) {\n    \${0}\n}" },
  { "g-ife", "if (\${1:condition}) {\n    \${2:// true branch}\n} else {\n    \${0}\n}" },
  { "g-switch", "switch (\${1:value}) {\n    case \${2:caseValue}:\n        \${3:break}\n    default:\n        \${0}\n}" },
  { "g-for", "for (\${1:item} in \${2:items}) {\n    \${0}\n}" },
  { "g-each", "\${1:items}.each { \${2:item} ->\n    \${0}\n}" },
  { "g-closure", "\${1:name} = { \${2:args} ->\n    \${0}\n}" },
  { "g-def", "\${1:def} \${2:name}(\${3:args}) {\n    \${0}\n}" },
  { "g-try", "try {\n    \${1:// operation}\n} catch (\${2:Exception} \${3:error}) {\n    \${4:// handle error}\n} finally {\n    \${0:// cleanup}\n}" },
  { "g-list", "def \${1:items} = [\${2}]\${0}" },
  { "g-map", "def \${1:values} = [\${2:key}: \${3:value}]\${0}" },
  { "g-find", "\${1:items}.find { \${2:item} -> \${0:predicate} }" },
  { "g-collect", "\${1:items}.collect { \${2:item} -> \${0:expression} }" },
  { "j-pipeline", "pipeline {\n    agent \${1:any}\n\n    stages {\n        stage('\${2:Build}') {\n            steps {\n                \${0:echo 'Build'}\n            }\n        }\n    }\n\n    post {\n        always {\n            \${3:echo 'Finished'}\n        }\n    }\n}" },
  { "j-stage", "stage('\${1:Build}') {\n    steps {\n        \${0:echo 'Build'}\n    }\n}" },
  { "j-post", "post {\n    always {\n        \${0:echo 'Finished'}\n    }\n}" },
  { "j-parallel", "stage('\${1:Parallel}') {\n    parallel {\n        stage('\${2:Linux}') {\n            steps {\n                \${3:echo 'Linux'}\n            }\n        }\n        stage('\${4:Windows}') {\n            steps {\n                \${0:echo 'Windows'}\n            }\n        }\n    }\n}" },
  { "j-node", "node('\${1:label}') {\n    stage('\${2:Build}') {\n        \${0:echo 'Build'}\n    }\n}" },
  { "j-credentials", "withCredentials([\${1:string(credentialsId: 'credential-id', variable: 'SECRET')}]) {\n    \${0:sh 'command'}\n}" },
}
function M.setup()
  local group = vim.api.nvim_create_augroup("JenkinsKnowledgeSnippets", { clear = true })
  vim.api.nvim_create_autocmd("FileType", {
    group = group,
    pattern = "groovy",
    callback = function(args)
      for _, snippet in ipairs(snippets) do
        vim.keymap.set("i", snippet[1], function()
          vim.snippet.expand(snippet[2])
        end, { buffer = args.buf, desc = "Expand " .. snippet[1] .. " snippet" })
      end
    end,
  })
end
return M
