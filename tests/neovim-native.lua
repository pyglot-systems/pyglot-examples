local root = vim.fn.getcwd()
package.cpath = root .. "/target/pyglot-native-test/lua/?.so;" .. package.cpath
local startup_started = vim.uv.hrtime()
local plugin = dofile(root .. "/editors/neovim/pyglot-native.lua")

local function text(buffer)
  return table.concat(vim.api.nvim_buf_get_lines(buffer, 0, -1, false), "\n")
end

local state = plugin.open_workbench("json", { root = root })
local native_startup = (vim.uv.hrtime() - startup_started) / 1000
print(string.format("native cold module+workbench startup: %.1fus", native_startup))
assert(text(state.panel_buf):find("Parse: accepted", 1, true), "native JSON workbench did not parse its sample")
assert(text(state.panel_buf):find("Description parsers (generated Pyglot): grammar=accepted, lexer=accepted", 1, true), "authored descriptions were not parsed by generated meta-languages")
assert(text(state.panel_buf):find("Grammar-description structure (component-collapsed observer summary)", 1, true), "generated grammar structure summary is missing")
assert(text(state.panel_buf):find("Plan builds/cache hits: 1/", 1, true), "initial language plan was not built once")
local namespaces = vim.api.nvim_get_namespaces()
local function marks(buffer, namespace)
  return vim.api.nvim_buf_get_extmarks(buffer, namespaces[namespace], 0, -1, {})
end
assert(#marks(state.grammar_buf, "pyglot-native-lexical") > 0, ".pyglot grammar buffer lacks generated lexical highlights")
assert(#marks(state.lexer_buf, "pyglot-native-lexical") > 0, ".lex buffer lacks generated lexical highlights")
assert(#marks(state.input_buf, "pyglot-native-structural") > 0, "JSON property keys lack parser-context highlights")
assert(vim.filetype.match({ filename = "example.pyglot" }) == "pyglot", ".pyglot filetype registration failed")
assert(vim.filetype.match({ filename = "example.lex" }) == "pyglotlex", ".lex filetype registration failed")

vim.api.nvim_buf_set_lines(state.input_buf, 0, -1, false, { '"λ"@' })
plugin.update("json")
local input_diagnostic = vim.diagnostic.get(state.input_buf)
assert(#input_diagnostic == 1, "native plugin did not publish the lexical error")
assert(input_diagnostic[1].col == 4 and input_diagnostic[1].end_col == 5, "native diagnostic lost UTF-8 byte coordinates")
assert(text(state.panel_buf):find("Parse: partial", 1, true), "failed parse did not retain partial token evidence")

vim.api.nvim_set_option_value("endofline", true, { buf = state.input_buf })
vim.api.nvim_buf_set_lines(state.input_buf, 0, -1, false, { "[1," })
plugin.update("json")
assert(text(state.panel_buf):find("early_eof", 1, true), "incomplete input did not expose a parser diagnostic")
local eof = vim.diagnostic.get(state.input_buf)[1]
assert(eof.lnum == 0 and eof.col == 3 and eof.end_col == 3, "native EOF span did not map to the buffer's final byte")

vim.api.nvim_buf_set_lines(state.grammar_buf, 0, -1, false, { "axiom Value", "Value =" })
plugin.update("json")
local grammar_diagnostics = vim.diagnostic.get(state.grammar_buf)
local has_grammar_source_error = false
for _, diagnostic in ipairs(grammar_diagnostics) do
  if diagnostic.message:find("grammar_source:", 1, true) then
    has_grammar_source_error = true
    break
  end
end
assert(has_grammar_source_error, "invalid grammar edit did not get a source diagnostic")
assert(text(state.panel_buf):find("Parse: unavailable", 1, true), "invalid description reused the stale plan")
assert(#marks(state.input_buf, "pyglot-native-lexical") > 0, "current lexer stopped highlighting after a grammar error")

vim.api.nvim_buf_set_lines(
  state.grammar_buf,
  0,
  -1,
  false,
  vim.fn.readfile(root .. "/crates/pyglot-lab/grammars/json.pyglot")
)
vim.api.nvim_buf_set_lines(state.input_buf, 0, -1, false, { "{\"name\":\"λ\"}" })
plugin.update("json")
assert(text(state.panel_buf):find("Parse: accepted", 1, true), "restored definition did not reactivate its cached plan: " .. text(state.panel_buf))
assert(text(state.panel_buf):find("Plan reused: true", 1, true), "restored source failed to reuse the last-good plan")

local values = {}
for value = 0, 39 do
  table.insert(values, tostring(value))
end
local benchmark_input = '{"items":[' .. table.concat(values, ",") .. '],"valid":true}'
vim.api.nvim_buf_set_lines(state.input_buf, 0, -1, false, { benchmark_input })
vim.api.nvim_set_option_value("endofline", false, { buf = state.input_buf })
plugin.update("json")
local native_samples = {}
for sample = 1, 25 do
  local started = vim.uv.hrtime()
  plugin.update("json")
  native_samples[sample] = (vim.uv.hrtime() - started) / 1000
end
table.sort(native_samples)
local median = native_samples[math.floor(#native_samples / 2) + 1]
local p95 = native_samples[math.ceil(#native_samples * 0.95)]
print(string.format(
  "native latency sample: input_bytes=%d JSON items=40; warm full-buffer analyze+render median/p95=%.1fus/%.1fus (n=%d)",
  #benchmark_input,
  median,
  p95,
  #native_samples
))

local parens = plugin.open_workbench("parentheses", { root = root })
assert(text(parens.panel_buf):find("Parse: accepted", 1, true), "second authored language failed in the native workbench")
assert(text(parens.panel_buf):find("Group", 1, true), "generated component structure was not shown")

local meta = plugin.open_workbench("pyglot-grammar", { root = root })
vim.api.nvim_buf_set_lines(meta.grammar_buf, 0, -1, false, { "axiom Grammar", "Grammar =" })
plugin.update("pyglot-grammar")
assert(vim.wait(3000, function()
  return text(state.panel_buf):find(
    "Description parsers (generated Pyglot): grammar=unavailable",
    1,
    true
  ) ~= nil
end, 10), "peer workbench reused a stale description report after meta-grammar change")
assert(#marks(state.grammar_buf, "pyglot-native-lexical") > 0, "peer lost lexical highlights when meta parser became invalid")

vim.api.nvim_buf_set_lines(
  meta.grammar_buf,
  0,
  -1,
  false,
  vim.fn.readfile(root .. "/crates/pyglot-lab/grammars/pyglot-grammar.pyglot")
)
plugin.update("pyglot-grammar")
assert(vim.wait(3000, function()
  return text(state.panel_buf):find(
    "Description parsers (generated Pyglot): grammar=accepted",
    1,
    true
  ) ~= nil
end, 10), "peer workbench did not restore description analysis after meta-grammar repair")

print("Pyglot native Neovim workbench smoke test passed")
vim.cmd("qa!")
