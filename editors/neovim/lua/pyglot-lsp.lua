-- Plugin-manager entry point; retain the standalone module for direct examples/tests.
local source = debug.getinfo(1, "S").source:sub(2)
local plugin_root = vim.fn.fnamemodify(source, ":h:h")
return dofile(plugin_root .. "/pyglot-lsp.lua")
