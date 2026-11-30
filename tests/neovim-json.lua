local root = vim.fn.getcwd()
vim.g.pyglot_lab_command = root .. "/target/debug/pyglot-lab"
vim.g.pyglot_json_grammar = root .. "/crates/pyglot-lab/grammars/json.pyglot"
vim.g.pyglot_json_lexer = root .. "/crates/pyglot-lab/grammars/json.lex"
local plugin = dofile(root .. "/editors/neovim/pyglot-json.lua")
local buffer = vim.api.nvim_create_buf(true, false)
vim.api.nvim_set_current_buf(buffer)
vim.bo[buffer].filetype = "json"

local function set_text(text)
  vim.api.nvim_buf_set_lines(buffer, 0, -1, false, vim.split(text, "\n", { plain = true }))
  plugin.check(buffer)
end

local function diagnostics()
  return vim.diagnostic.get(buffer)
end

set_text('"λ"@')
assert(vim.wait(3000, function() return #diagnostics() == 1 end, 10), "missing JSON lexical diagnostic")
local diagnostic = diagnostics()[1]
assert(diagnostic.col == 4 and diagnostic.end_col == 5, "UTF-8 byte span mapped incorrectly")

set_text('{"x":"λ"}')
assert(vim.wait(3000, function() return #diagnostics() == 0 end, 10), "valid edit did not clear diagnostics")

set_text("[\n1,]")
assert(vim.wait(3000, function() return #diagnostics() == 1 end, 10), "missing multiline syntax diagnostic")
local multiline = diagnostics()[1]
assert(multiline.lnum == 1 and multiline.col == 2 and multiline.end_col == 3, "multiline byte span mapped incorrectly")

set_text("[1,")
assert(vim.wait(3000, function() return #diagnostics() == 1 end, 10), "missing incomplete-input diagnostic")
local incomplete = diagnostics()[1]
assert(incomplete.message:find("early_eof", 1, true), "incomplete JSON did not report parser failure")
assert(incomplete.lnum == 0 and incomplete.col == 3, "EOF byte span mapped outside the Neovim buffer")

set_text("[1,")
set_text("[1,2]")
vim.wait(300, function() return false end, 10)
assert(#diagnostics() == 0, "stale incomplete-input diagnostic survived a later valid edit")

print("Pyglot Neovim JSON smoke test passed")
vim.cmd("qa!")
