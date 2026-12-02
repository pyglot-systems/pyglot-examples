local root = vim.fn.getcwd()
vim.env.XDG_STATE_HOME = root .. "/target/pyglot-nvim-ordinary-state"
vim.lsp.log.set_level("off")
vim.opt.runtimepath:append(root .. "/editors/neovim")
local plugin = require("pyglot-lsp")
assert(plugin.setup({
  definition_root = root,
  server = vim.env.PYGLOT_LSP_BIN or (root .. "/target/debug/pyglot-lsp"),
}))
assert(vim.filetype.match({ filename = "outside.json" }) == "json")
assert(vim.filetype.match({ filename = "outside.paren" }) == "paren")
local absent = vim.api.nvim_create_buf(false, true)
local started, message = plugin.attach(absent, {
  definition_root = root,
  server = root .. "/target/pyglot-nvim-build/missing-server",
})
assert(not started and message:find("cargo build --locked", 1, true),
  "missing LSP binary did not provide build guidance")

local function wait_for(predicate, message)
  assert(vim.wait(5000, predicate, 10), message)
end

local function ordinary_buffer(name, text)
  local buffer = vim.api.nvim_create_buf(true, false)
  vim.api.nvim_buf_set_name(buffer, name)
  vim.api.nvim_buf_set_lines(buffer, 0, -1, false, { text })
  vim.api.nvim_set_option_value("filetype", "json", { buf = buffer })
  return buffer
end

local path = vim.fn.tempname() .. ".json"
local first = ordinary_buffer(path, '{"item":1}')
local second = ordinary_buffer(vim.fn.tempname() .. ".json", '{"item":2}')
wait_for(function()
  local clients = vim.lsp.get_clients({ name = "pyglot-lsp" })
  return #clients == 1 and clients[1].initialized
    and #vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = first }) == 1
    and #vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = second }) == 1
end, "ordinary buffers did not attach to one initialized project LSP client")
local client = vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = first })[1]
local response = client:request_sync("textDocument/documentSymbol", {
  textDocument = { uri = vim.uri_from_bufnr(first) },
}, 4000, first)
assert(response and not response.err and #response.result > 0,
  "ordinary file did not receive generated document symbols")

vim.api.nvim_buf_delete(first, { force = true })
local reopened = ordinary_buffer(path, '{"again":3}')
wait_for(function()
  return #vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = reopened }) == 1
end, "reopened ordinary file did not reattach")
local check = client:request_sync("textDocument/documentSymbol", {
  textDocument = { uri = vim.uri_from_bufnr(reopened) },
}, 4000, reopened)
assert(check and not check.err and #check.result > 0,
  "reopened ordinary file did not receive generated analysis")

print("Pyglot ordinary-buffer LSP smoke test passed")
vim.cmd("qa!")
