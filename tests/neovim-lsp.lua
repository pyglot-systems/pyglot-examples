local root = vim.fn.getcwd()
local state_home = root .. "/target/pyglot-nvim-state"
assert(vim.env.XDG_STATE_HOME == state_home,
  "launch Neovim with XDG_STATE_HOME set in the parent shell to " .. state_home)
assert(vim.fn.stdpath("state") == state_home .. "/nvim",
  "Neovim state path did not use the isolated parent XDG_STATE_HOME")
vim.lsp.log.set_level("off")
local plugin = dofile(root .. "/editors/neovim/pyglot-lsp.lua")
local state = plugin.open_workbench("json", {
  root = root,
  server = vim.env.PYGLOT_LSP_BIN or (root .. "/target/debug/pyglot-lsp"),
})
assert(vim.filetype.match({ filename = "example.pyglot" }) == "pyglot", ".pyglot filetype registration failed")
assert(vim.filetype.match({ filename = "example.lex" }) == "pyglotlex", ".lex filetype registration failed")

local function wait_for(predicate, message)
  assert(vim.wait(5000, predicate, 10), message)
end

wait_for(function()
  local clients = vim.lsp.get_clients({ name = "pyglot-lsp" })
  return #clients == 1 and clients[1].initialized
end, "Neovim did not initialize the persistent Pyglot LSP client")

local function client_for(buffer)
  local clients = vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = buffer })
  assert(#clients == 1, "document did not attach to the project LSP client")
  return clients[1]
end

local client = client_for(state.input_buf)
local function request(buffer, method)
  local response, error = client:request_sync(method, {
    textDocument = { uri = vim.uri_from_bufnr(buffer) },
  }, 4000, buffer)
  assert(response and not response.err and not error, "LSP request failed: " .. method)
  return response.result
end

local symbols = request(state.input_buf, "textDocument/documentSymbol")
assert(#symbols > 0 and symbols[1].name == "Value", "LSP did not expose generated component structure")
local tokens = request(state.input_buf, "textDocument/semanticTokens/full")
assert(#tokens.data > 0, "LSP did not expose generated token spans")
local semantic_namespace = "nvim.lsp.semantic_tokens:" .. client.id
local function semantic_marks(buffer)
  local namespace = vim.api.nvim_get_namespaces()[semantic_namespace]
  if not namespace then return {} end
  return vim.api.nvim_buf_get_extmarks(buffer, namespace, 0, -1, {})
end
wait_for(function()
  return #semantic_marks(state.input_buf) > 0
    and #semantic_marks(state.grammar_buf) > 0
    and #semantic_marks(state.lexer_buf) > 0
end, "generated semantic highlights were not applied to descriptions and input")

vim.api.nvim_buf_set_lines(state.input_buf, 0, -1, false, { '"λ"@' })
wait_for(function()
  return #vim.diagnostic.get(state.input_buf) > 0
end, "LSP did not publish a lexical diagnostic")
local lexical = vim.diagnostic.get(state.input_buf)[1]
assert(lexical.message:find("lexical_failure", 1, true), "LSP diagnostic lost its classification: " .. lexical.message)
assert(lexical.col == 4 and lexical.end_col == 5, "LSP UTF-16 position mapping disagreed with the byte span")

vim.api.nvim_buf_set_lines(state.grammar_buf, 0, -1, false, { "axiom Value", "Value =" })
wait_for(function()
  return #vim.diagnostic.get(state.grammar_buf) > 0
end, "LSP did not diagnose an invalid .pyglot grammar buffer")
assert(vim.diagnostic.get(state.grammar_buf)[1].message:find("grammar_source", 1, true))

vim.api.nvim_buf_set_lines(
  state.grammar_buf,
  0,
  -1,
  false,
  vim.fn.readfile(root .. "/crates/pyglot-lab/grammars/json.pyglot")
)
vim.api.nvim_buf_set_lines(state.input_buf, 0, -1, false, { "{\"name\":\"λ\"}" })
wait_for(function()
  return #vim.diagnostic.get(state.grammar_buf) == 0 and #vim.diagnostic.get(state.input_buf) == 0
end, "corrected grammar/input revisions did not clear diagnostics")

local parens = plugin.open_workbench("parentheses", {
  root = root,
  server = vim.env.PYGLOT_LSP_BIN or (root .. "/target/debug/pyglot-lsp"),
})
wait_for(function()
  local clients = vim.lsp.get_clients({ name = "pyglot-lsp" })
  return #clients == 1 and #vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = parens.input_buf }) == 1
end, "second language did not reuse the existing project LSP process")
client = client_for(parens.input_buf)
local paren_symbols = request(parens.input_buf, "textDocument/documentSymbol")
assert(#paren_symbols > 0 and paren_symbols[1].name == "Document", "parentheses parse tree was not returned")

assert(vim.fn.filereadable(root .. "/nvim.log") == 0,
  "Neovim wrote a fallback nvim.log into the checkout")
print("Pyglot persistent LSP Neovim smoke test passed")
vim.cmd("qa!")
