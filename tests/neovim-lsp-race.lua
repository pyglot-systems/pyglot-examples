local root = vim.fn.getcwd()
local plugin = dofile(root .. "/editors/neovim/pyglot-lsp.lua")

local requests = {}
local client = {
  id = 71,
  initialized = true,
  server_capabilities = {
    semanticTokensProvider = { legend = { tokenTypes = { "keyword", "string", "number", "operator" } } },
  },
}
function client:request(method, _, callback)
  table.insert(requests, { method = method, callback = callback })
  return true
end
vim.lsp = {
  get_clients = function()
    return { client }
  end,
}

local input = vim.api.nvim_create_buf(false, true)
local grammar = vim.api.nvim_create_buf(false, true)
local lexer = vim.api.nvim_create_buf(false, true)
local panel = vim.api.nvim_create_buf(false, true)
vim.api.nvim_buf_set_name(input, root .. "/target/lsp-race.json")
vim.api.nvim_buf_set_lines(input, 0, -1, false, { "{\"x\":1}" })
vim.bo[panel].buftype = "nofile"
vim.bo[panel].modifiable = true
vim.api.nvim_buf_set_lines(panel, 0, -1, false, { "unchanged" })
vim.bo[panel].modifiable = false

local state = {
  language = "json",
  input_filetype = "json",
  input_buf = input,
  grammar_buf = grammar,
  lexer_buf = lexer,
  panel_buf = panel,
}

assert(plugin.inspect(state))
assert(#requests == 2, "inspection did not request both standard LSP views")
vim.api.nvim_buf_set_lines(input, 0, -1, false, { "{\"x\":2}" })
requests[1].callback(nil, { { name = "STALE" } })
requests[2].callback(nil, { data = { 0, 0, 1, 1, 0 } })
assert(vim.api.nvim_buf_get_lines(panel, 0, -1, false)[1] == "unchanged", "stale async results overwrote the current panel")

requests = {}
assert(plugin.inspect(state))
requests[1].callback(nil, { { name = "Value", kind = 19, range = {}, selectionRange = {} } })
requests[2].callback(nil, { data = { 0, 0, 1, 1, 0 } })
local rendered = table.concat(vim.api.nvim_buf_get_lines(panel, 0, -1, false), "\n")
assert(rendered:find("Value", 1, true), "current document symbols were not rendered")
assert(rendered:find("string", 1, true), "current semantic tokens were not rendered")

print("Pyglot LSP panel stale-result guard smoke test passed")
vim.cmd("qa!")
