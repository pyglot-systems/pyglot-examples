local M = {}
local workbenches = {}

local function root_path(root, relative)
  return root .. "/" .. relative
end

local function server_config(root, options)
  return {
    name = "pyglot-lsp",
    cmd = {
      options.server or (root .. "/target/debug/pyglot-lsp"),
      "--root", root,
      "--manifest", options.manifest or "crates/pyglot-lab/languages.json",
    },
    root_dir = root,
    cmd_cwd = root,
    filetypes = options.filetypes or { "pyglot", "pyglotlex" },
    flags = { debounce_text_changes = 0 },
    on_attach = options.on_attach,
  }
end

local function setup_filetypes()
  if vim.filetype and vim.filetype.add then
    -- `pgq` is the proposed structural-query file dialect; registering it here
    -- keeps filetype detection independent of the manifest entry, which the
    -- LSP server currently routes without definition-driven analysis.
    vim.filetype.add({ extension = { pyglot = "pyglot", lex = "pyglotlex", pgq = "pyglot-query" } })
  end
end

local function set_winbar(window, label)
  if window and vim.api.nvim_win_is_valid(window) then
    vim.api.nvim_set_option_value("winbar", "Pyglot: " .. label, { win = window })
  end
end

local function manifest_filetypes(manifest)
  local seen = { pyglot = true, pyglotlex = true }
  for _, language in ipairs(manifest.languages or {}) do
    seen[language.filetype or language.id] = true
  end
  if manifest.csharp then
    seen[manifest.csharp.filetype or "cs"] = true
  end
  local filetypes = {}
  for filetype in pairs(seen) do table.insert(filetypes, filetype) end
  table.sort(filetypes)
  return filetypes
end

function M.attach(buffer, options)
  options = options or {}
  local root = options.definition_root or options.root or vim.fn.getcwd()
  local clients = vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = buffer })
  for _, client in ipairs(clients) do
    if client.config.root_dir == root then
      return client.id
    end
    vim.lsp.buf_detach_client(buffer, client.id)
  end
  local client_options = vim.tbl_extend("force", {}, options)
  client_options.root = root
  local command = client_options.server or (root .. "/target/debug/pyglot-lsp")
  if vim.fn.executable(command) ~= 1 then
    local message = "Pyglot LSP executable not found: " .. command
      .. "; build it with: cargo build --locked -p pyglot-lab --features lsp --bin pyglot-lsp"
    vim.notify(message, vim.log.levels.ERROR)
    return nil, message
  end
  if not client_options.filetypes then
    client_options.filetypes = { "pyglot", "pyglotlex" }
    local buffer_filetype = vim.bo[buffer].filetype
    if buffer_filetype ~= "" then
      table.insert(client_options.filetypes, buffer_filetype)
    end
  end
  local id = vim.lsp.start(server_config(root, client_options), { bufnr = buffer })
  assert(id, "Neovim did not start pyglot-lsp")
  return id
end

-- Register manifest filetypes and attach ordinary buffers without creating workbench panes.
-- `definition_root` is the project supplying languages.json and authored definitions; the
-- edited file may live elsewhere and still shares the definition-root LSP process.
local function enable_semantic_tokens(client, buffer)
  local semantic_tokens = vim.lsp.semantic_tokens
  if semantic_tokens and semantic_tokens.enable then
    pcall(semantic_tokens.enable, true, { bufnr = buffer, client_id = client.id })
  elseif semantic_tokens and semantic_tokens.start then
    pcall(semantic_tokens.start, buffer, client.id)
  end
end

function M.setup(options)
  options = options or {}
  local root = options.definition_root or options.root or vim.fn.getcwd()
  local manifest_path = options.manifest or (root .. "/crates/pyglot-lab/languages.json")
  local ok, contents = pcall(vim.fn.readfile, manifest_path)
  if not ok or not contents or #contents == 0 then
    local message = "Pyglot language manifest not readable: " .. manifest_path
    vim.notify(message, vim.log.levels.ERROR)
    return false, message
  end
  local decoded, manifest = pcall(vim.json.decode, table.concat(contents, "\n"))
  if not decoded or type(manifest) ~= "table" or type(manifest.languages) ~= "table" then
    local message = "Invalid Pyglot language manifest: " .. manifest_path
    vim.notify(message, vim.log.levels.ERROR)
    return false, message
  end

  setup_filetypes()
  local filetypes = manifest_filetypes(manifest)
  for _, language in ipairs(manifest.languages) do
    local filetype = language.filetype or language.id
    if language.extensions then
      for _, extension in ipairs(language.extensions) do
        vim.filetype.add({ extension = { [extension] = filetype } })
      end
    end
  end
  if manifest.csharp and manifest.csharp.extensions then
    local filetype = manifest.csharp.filetype or "cs"
    for _, extension in ipairs(manifest.csharp.extensions) do
      vim.filetype.add({ extension = { [extension] = filetype } })
    end
  end

  local group = vim.api.nvim_create_augroup("PyglotLspOrdinaryBuffers", { clear = true })
  local function attach_buffer(buffer)
    if not vim.api.nvim_buf_is_valid(buffer) or not vim.api.nvim_buf_is_loaded(buffer) then
      return
    end
    local filetype = vim.api.nvim_get_option_value("filetype", { buf = buffer })
    if not vim.tbl_contains(filetypes, filetype) then
      return
    end
    local client_options = vim.tbl_extend("force", {}, options)
    client_options.definition_root = root
    client_options.manifest = options.manifest or manifest_path
    local user_on_attach = options.on_attach
    client_options.on_attach = function(client, attached_buffer)
      enable_semantic_tokens(client, attached_buffer)
      if user_on_attach then
        user_on_attach(client, attached_buffer)
      end
    end
    M.attach(buffer, client_options)
  end

  vim.api.nvim_create_autocmd("FileType", {
    group = group,
    pattern = filetypes,
    callback = function(event)
      attach_buffer(event.buf)
    end,
  })
  -- FileType may have fired before setup (e.g. a plugin manager loads late).
  -- M.attach is idempotent for a buffer already served by this definition root.
  for _, buffer in ipairs(vim.api.nvim_list_bufs()) do
    attach_buffer(buffer)
  end
  return true
end

local function render(state, symbols, token_data, token_types, token_modifiers)
  if not vim.api.nvim_buf_is_valid(state.panel_buf) then
    return
  end
  local lines = {
    "Pyglot workbench — persistent Rust LSP, isolated from Neovim",
    "Language: " .. state.language .. " (input filetype: " .. state.input_filetype .. ")",
    "Server client id: " .. tostring(state.client_id),
    "Position encoding: " .. (state.position_encoding or "utf-16"),
    "Panes: Grammar (.pyglot) | Lexer (.lex) | Input | Inspector",
    "Commands: :PyglotInspectLsp refreshes; semantic highlights update on edits",
    "",
    "Semantic highlights (line, negotiated column, length, type, structural modifiers):",
  }
  local line, start = 0, 0
  local data = token_data or {}
  for index = 1, #data, 5 do
    local delta_line, delta_start = data[index], data[index + 1]
    line = line + delta_line
    start = delta_line == 0 and (start + delta_start) or delta_start
    local token_type = (token_types or {})[data[index + 3] + 1] or tostring(data[index + 3])
    local bits = data[index + 4] or 0
    local modifiers = {}
    for modifier_index, modifier in ipairs(token_modifiers or {}) do
      if math.floor(bits / (2 ^ (modifier_index - 1))) % 2 == 1 then
        table.insert(modifiers, modifier)
      end
    end
    local suffix = #modifiers > 0 and (" [" .. table.concat(modifiers, ", ") .. "]") or ""
    table.insert(lines, string.format("  %d:%d +%d %s%s", line, start, data[index + 2], token_type, suffix))
  end
  if #data == 0 then
    table.insert(lines, "  <no scanner-backed tokens>")
  end
  table.insert(lines, "")
  table.insert(lines, "Component-collapsed document structure (withheld on partial parses):")
  local function append_symbol(symbol, depth)
    table.insert(lines, string.rep("  ", depth) .. tostring(symbol.name or "<unnamed>")
      .. " (kind " .. tostring(symbol.kind or "?") .. ")")
    for _, child in ipairs(symbol.children or {}) do
      append_symbol(child, depth + 1)
    end
  end
  if #(symbols or {}) == 0 then
    table.insert(lines, "  <no committed component symbols>")
  else
    for _, symbol in ipairs(symbols) do append_symbol(symbol, 1) end
  end
  vim.bo[state.panel_buf].modifiable = true
  vim.api.nvim_buf_set_lines(state.panel_buf, 0, -1, false, lines)
  vim.bo[state.panel_buf].modifiable = false
end

function M.inspect(state)
  local tracked = { state.input_buf, state.grammar_buf, state.lexer_buf }
  for _, buffer in ipairs(tracked) do
    if not vim.api.nvim_buf_is_valid(buffer) then
      return false
    end
  end
  local clients = vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = state.input_buf })
  local client = clients[1]
  if not client or not client.initialized then
    return false
  end

  state.inspect_generation = (state.inspect_generation or 0) + 1
  local generation = state.inspect_generation
  local ticks = {}
  for _, buffer in ipairs(tracked) do
    ticks[buffer] = vim.api.nvim_buf_get_changedtick(buffer)
  end
  local function snapshot_is_current()
    if state.inspect_generation ~= generation then
      return false
    end
    for _, buffer in ipairs(tracked) do
      if not vim.api.nvim_buf_is_valid(buffer)
        or vim.api.nvim_buf_get_changedtick(buffer) ~= ticks[buffer] then
        return false
      end
    end
    return true
  end

  local params = { textDocument = { uri = vim.uri_from_bufnr(state.input_buf) } }
  local symbols, tokens, token_types, token_modifiers
  local pending = 2
  local function complete()
    pending = pending - 1
    if pending == 0 and snapshot_is_current() then
      render(state, symbols, tokens, token_types, token_modifiers)
    end
  end
  local symbols_sent = client:request("textDocument/documentSymbol", params, function(error, result)
    if not error then
      symbols = result
    end
    complete()
  end, state.input_buf)
  if not symbols_sent then
    complete()
  end
  local tokens_sent = client:request("textDocument/semanticTokens/full", params, function(error, result)
    if not error then
      tokens = result.data
      local legend = client.server_capabilities.semanticTokensProvider.legend
      token_types = legend.tokenTypes
      token_modifiers = legend.tokenModifiers
    end
    complete()
  end, state.input_buf)
  if not tokens_sent then
    complete()
  end
  return true
end

local function set_filetype(buffer, filetype)
  vim.api.nvim_set_option_value("filetype", filetype, { buf = buffer })
end

local function refresh_semantic_tokens(state)
  local semantic_tokens = vim.lsp.semantic_tokens
  local client = state.client_id and vim.lsp.get_client_by_id(state.client_id)
  if semantic_tokens and semantic_tokens.force_refresh and client then
    pcall(semantic_tokens.force_refresh, state.input_buf)
  end
end

local function open_file(command, path)
  vim.cmd(command .. " " .. vim.fn.fnameescape(path))
  return vim.api.nvim_get_current_buf()
end

local function current_window_is_panel()
  return vim.bo[vim.api.nvim_get_current_buf()].buftype == "nofile"
end

-- Opening a further workbench from inside a previous panel window must not edit
-- that window: the nofile panel has bufhidden=wipe, so reusing it would silently
-- wipe the buffer. A vertical tab keeps the previous column's windows (and panel
-- buffer) alive while giving the new workbench the full terminal height.
local function enter_workbench_tab(grammar_path)
  if current_window_is_panel() then
    vim.cmd("topleft vnew " .. vim.fn.fnameescape(grammar_path))
    return
  end
  open_file("edit", grammar_path)
end

function M.open_workbench(language, options)
  options = options or {}
  local root = options.root or vim.fn.getcwd()
  local manifest_path = options.manifest or (root .. "/crates/pyglot-lab/languages.json")
  local manifest = vim.json.decode(table.concat(vim.fn.readfile(manifest_path), "\n"))
  local config
  for _, candidate in ipairs(manifest.languages) do
    if candidate.id == language then
      config = candidate
      break
    end
  end
  assert(config, "unknown Pyglot language: " .. language)
  setup_filetypes()

  enter_workbench_tab(root_path(root, config.grammar))
  local grammar_buf = vim.api.nvim_get_current_buf()
  local grammar_win = vim.api.nvim_get_current_win()
  set_filetype(grammar_buf, "pyglot")
  local lexer_buf = open_file("vsplit", root_path(root, config.lexer))
  local lexer_win = vim.api.nvim_get_current_win()
  set_filetype(lexer_buf, "pyglotlex")
  local input_buf = open_file("split", root_path(root, config.example))
  local input_win = vim.api.nvim_get_current_win()
  local input_filetype = config.filetype or config.id
  set_filetype(input_buf, input_filetype)
  vim.cmd("botright 12new")
  local panel_buf = vim.api.nvim_get_current_buf()
  local panel_win = vim.api.nvim_get_current_win()
  vim.api.nvim_buf_set_name(panel_buf, "pyglot-lsp-" .. language .. "-inspector")
  vim.bo[panel_buf].buftype = "nofile"
  vim.bo[panel_buf].bufhidden = "wipe"
  vim.bo[panel_buf].swapfile = false
  vim.bo[panel_buf].filetype = "pyglotinspect"
  vim.bo[panel_buf].modifiable = false
  set_winbar(grammar_win, "Grammar (.pyglot)")
  set_winbar(lexer_win, "Lexer (.lex)")
  set_winbar(input_win, "Input (" .. input_filetype .. ")")
  set_winbar(panel_win, "LSP Inspector")

  local state = {
    language = language,
    input_filetype = input_filetype,
    grammar_buf = grammar_buf,
    lexer_buf = lexer_buf,
    input_buf = input_buf,
    panel_buf = panel_buf,
    grammar_win = grammar_win,
    lexer_win = lexer_win,
    input_win = input_win,
    panel_win = panel_win,
    root = root,
    timer = nil,
  }
  workbenches[language] = state
  local client_options = vim.tbl_extend("force", {}, options)
  client_options.filetypes = manifest_filetypes(manifest)
  local user_on_attach = options.on_attach
  client_options.on_attach = function(client, buffer)
    if user_on_attach then
      user_on_attach(client, buffer)
    end
    state.client_id = client.id
    state.position_encoding = client.offset_encoding or "utf-16"
    enable_semantic_tokens(client, buffer)
    M.inspect(state)
  end
  state.client_id = M.attach(grammar_buf, client_options)
  local client = vim.lsp.get_client_by_id(state.client_id)
  if client then
    state.position_encoding = client.offset_encoding or "utf-16"
  end
  M.attach(lexer_buf, client_options)
  M.attach(input_buf, client_options)
  for _, buffer in ipairs({ grammar_buf, lexer_buf, input_buf }) do
    vim.api.nvim_create_autocmd({ "TextChanged", "TextChangedI" }, {
      buffer = buffer,
      callback = function()
        if state.timer then
          state.timer:stop()
          state.timer:close()
        end
        state.timer = vim.defer_fn(function()
          state.timer = nil
          M.inspect(state)
          refresh_semantic_tokens(state)
        end, 75)
      end,
    })
  end
  M.inspect(state)
  return state
end

function M.inspect_csharp(buffer)
  buffer = buffer or vim.api.nvim_get_current_buf()
  local client = vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = buffer })[1]
  if not client or not client.initialized then
    vim.notify("No initialized Pyglot LSP client for this buffer", vim.log.levels.WARN)
    return false
  end
  client:request("pyglot/csharpStatus", {
    textDocument = { uri = vim.uri_from_bufnr(buffer) },
  }, function(error, result)
    if error or not result then
      vim.notify("C# frontend status unavailable", vim.log.levels.WARN)
      return
    end
    vim.notify(string.format(
      "C# frontend: lex=%s, parse=%s; C# validity not checked; semantic analysis not performed",
      result.lexStatus,
      result.parseStatus
    ), vim.log.levels.INFO)
  end, buffer)
  return true
end

function M.navigate_syntax(buffer)
  buffer = buffer or vim.api.nvim_get_current_buf()
  local client = vim.lsp.get_clients({ name = "pyglot-lsp", bufnr = buffer })[1]
  if not client or not client.initialized then
    vim.notify("No initialized Pyglot LSP client for this buffer", vim.log.levels.WARN)
    return false
  end
  local params = vim.lsp.util.make_position_params(0, client.offset_encoding or "utf-16")
  client:request("pyglot/syntaxNavigation", params, function(error, result)
    if error then
      vim.notify("C# syntax navigation unavailable", vim.log.levels.WARN)
    elseif not result then
      vim.notify("No accepted C# syntax node at the cursor", vim.log.levels.INFO)
    else
      vim.lsp.util.show_document({ uri = result.uri, range = result.range },
        client.offset_encoding or "utf-16", { focus = true })
      vim.notify("Syntax-only component: " .. result.component, vim.log.levels.INFO)
    end
  end, buffer)
  return true
end

vim.api.nvim_create_user_command("PyglotCSharpStatus", function()
  M.inspect_csharp()
end, { desc = "Show C# subset status without claiming compiler validity" })

vim.api.nvim_create_user_command("PyglotNavigateSyntax", function()
  M.navigate_syntax()
end, { desc = "Navigate to the smallest accepted C# syntax component" })

vim.api.nvim_create_user_command("PyglotWorkbenchLsp", function(command)
  M.open_workbench(command.args ~= "" and command.args or "json")
end, { nargs = "?", desc = "Open the Pyglot workbench using the built-in LSP client" })

vim.api.nvim_create_user_command("PyglotInspectLsp", function()
  local buffer = vim.api.nvim_get_current_buf()
  for _, state in pairs(workbenches) do
    if state.input_buf == buffer then
      M.inspect(state)
      return
    end
  end
  vim.notify("Current buffer is not an open Pyglot input", vim.log.levels.WARN)
end, { desc = "Request generated token and structure inspection" })

return M
