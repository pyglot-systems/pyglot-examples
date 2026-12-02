local M = {}
local native_loaded, native = pcall(require, "pyglot_lab")
if not native_loaded then
  error("Pyglot native module 'pyglot_lab' is unavailable; build with "
    .. "cargo build --locked -p pyglot-lab --features native-nvim --lib, then add its lua/ directory to package.cpath. "
    .. tostring(native))
end
local diagnostic_namespace = vim.api.nvim_create_namespace("pyglot-native")
local lexical_namespace = vim.api.nvim_create_namespace("pyglot-native-lexical")
local structural_namespace = vim.api.nvim_create_namespace("pyglot-native-structural")
local workbenches = {}
local configured_languages = {}

local default_links = {
  namespace = "Include", type = "Type", class = "Type", enum = "Type", interface = "Type",
  struct = "Type", typeParameter = "Type", parameter = "Identifier", variable = "Identifier",
  property = "Identifier", enumMember = "Constant", event = "Identifier", ["function"] = "Function",
  method = "Function", macro = "Macro", keyword = "Keyword", modifier = "Keyword",
  comment = "Comment", string = "String", number = "Number", regexp = "String",
  operator = "Operator", decorator = "PreProc",
}

for token_type, group in pairs(default_links) do
  vim.api.nvim_set_hl(0, "@lsp.type." .. token_type, { default = true, link = group })
end

local function read_buffer(buffer)
  local lines = vim.api.nvim_buf_get_lines(buffer, 0, -1, false)
  local source = table.concat(lines, "\n")
  if vim.api.nvim_get_option_value("endofline", { buf = buffer }) then
    source = source .. "\n"
  end
  return source
end

local function read_path(path)
  local buffer = vim.fn.bufnr(path)
  if buffer > 0 and vim.api.nvim_buf_is_loaded(buffer) then
    return read_buffer(buffer)
  end
  return table.concat(vim.fn.readfile(path), "\n")
end

local function decode(value)
  local ok, result = pcall(vim.json.decode, value)
  if not ok or type(result) ~= "table" then
    error("Pyglot native module returned invalid JSON")
  end
  return result
end

local function configure_sources(language_id, grammar_source, lexer_source, refresh_report)
  local cached = configured_languages[language_id]
  local same_sources = cached
    and cached.grammar_source == grammar_source
    and cached.lexer_source == lexer_source
  if same_sources and not refresh_report then
    return cached.report, false
  end
  local report = decode(native.configure(language_id, grammar_source, lexer_source))
  configured_languages[language_id] = {
    grammar_source = grammar_source,
    lexer_source = lexer_source,
    report = report,
  }
  return report, not same_sources
end

local function position(buffer, source, byte_offset)
  local lines = vim.api.nvim_buf_get_lines(buffer, 0, -1, false)
  -- read_buffer appends the buffer's virtual final LF; expose its EOF at the last visible byte.
  if byte_offset == #source and vim.api.nvim_get_option_value("endofline", { buf = buffer }) then
    return #lines - 1, #lines[#lines]
  end
  local prefix = source:sub(1, byte_offset)
  local _, line = prefix:gsub("\n", "")
  local last_newline = prefix:match("()\n[^\n]*$")
  return line, byte_offset - (last_newline or 0)
end

local function diagnostics(buffer, source, values)
  local result = {}
  for _, item in ipairs(values or {}) do
    if type(item.span) == "table" then
      local start_line, start_col = position(buffer, source, item.span.start)
      local end_line, end_col = position(buffer, source, item.span["end"])
      table.insert(result, {
        lnum = start_line,
        col = start_col,
        end_lnum = end_line,
        end_col = end_col,
        severity = vim.diagnostic.severity.ERROR,
        message = item.category .. ": " .. item.message,
        source = "Pyglot native generated analysis",
      })
    end
  end
  vim.diagnostic.set(diagnostic_namespace, buffer, result)
end

local function apply_highlights(buffer, source, values)
  vim.api.nvim_buf_clear_namespace(buffer, lexical_namespace, 0, -1)
  vim.api.nvim_buf_clear_namespace(buffer, structural_namespace, 0, -1)
  for _, token in ipairs(values or {}) do
    local span = type(token.span) == "table" and token.span or nil
    if span then
      local start_line, start_col = position(buffer, source, span.start)
      local end_line, end_col = position(buffer, source, span["end"])
      local structural = token.structural == true
      vim.api.nvim_buf_set_extmark(
        buffer,
        structural and structural_namespace or lexical_namespace,
        start_line,
        start_col,
        {
          end_row = end_line,
          end_col = end_col,
          hl_group = token.group or ("@lsp.type." .. (token.token_type or "variable")),
          hl_mode = "combine",
          priority = structural and 200 or 100,
        }
      )
    end
  end
end

local function structure_summary(report)
  local counts = { components = 0, terminals = 0 }
  local function visit(node)
    if node.kind == "component" then
      counts.components = counts.components + 1
    elseif node.kind == "terminal" then
      counts.terminals = counts.terminals + 1
    end
    for _, child in ipairs(node.children or {}) do visit(child) end
  end
  for _, node in ipairs(report.structure or {}) do visit(node) end
  return counts
end

local function format_report(state, configure, inspection, description_reports)
  local function parse_state(report)
    if not report then return "unavailable" end
    return report.accepted and "accepted" or (report.partial and "partial" or "unavailable")
  end
  local grammar_report = description_reports.grammar and description_reports.grammar.inspection
  local lexer_report = description_reports.lexer and description_reports.lexer.inspection
  local lines = {
    "Pyglot native workbench — in-process nvim-oxi",
    "Language: " .. inspection.language .. " (input filetype: " .. state.filetype .. ")",
    "Plan revision: " .. tostring(inspection.plan_revision),
    "Plan reused: " .. tostring(configure.reused_plan),
    "Plan builds/cache hits: " .. configure.builds .. "/" .. configure.cache_hits,
    "Parse: " .. (inspection.accepted and "accepted" or (inspection.partial and "partial" or "unavailable")),
    "Parse time (us): " .. inspection.parse_micros .. " | full lexical scan (us): " .. (inspection.scan_micros or 0),
    "Description parsers (generated Pyglot): grammar=" .. parse_state(grammar_report)
      .. ", lexer=" .. parse_state(lexer_report),
    "Panes: Grammar (.pyglot) | Lexer (.lex) | Input | Inspector",
    "Commands: :PyglotInspectNative refreshes the current input",
    "",
    "Full-buffer lexical tokens (terminal, lexeme, byte range, effective style, parser context):",
  }
  for index, token in ipairs(inspection.lexical_tokens or {}) do
    local style = (inspection.highlighted_tokens or {})[index] or {}
    local span = type(token.span) == "table" and token.span or nil
    local range = span and ("[" .. span.start .. ", " .. span["end"] .. ")") or "<no span>"
    local context = table.concat(style.component_path or {}, " > ")
    if context == "" then context = "<no parser context>" end
    table.insert(lines, "  " .. string.format("%-12s ", token.terminal)
      .. vim.inspect(token.lexeme) .. " " .. range .. "  @" .. (style.token_type or "variable")
      .. "  " .. context)
  end

  table.insert(lines, "")
  table.insert(lines, "Parser-observed terminals (may stop before later scanner tokens):")
  for _, token in ipairs(inspection.tokens or {}) do
    local span = type(token.span) == "table" and token.span or nil
    local range = span and ("[" .. span.start .. ", " .. span["end"] .. ")") or "<no span>"
    table.insert(lines, "  " .. token.terminal .. " " .. vim.inspect(token.lexeme) .. " " .. range)
  end

  local function append_tree(title, report)
    table.insert(lines, "")
    table.insert(lines, title .. " (component-collapsed; not a concrete syntax tree):")
    local function append_node(node, depth)
      local span = type(node.span) == "table" and node.span or nil
      local range = span and (" [" .. span.start .. ", " .. span["end"] .. ")") or ""
      table.insert(lines, string.rep("  ", depth) .. node.kind .. " " .. node.name .. range)
      for _, child in ipairs(node.children or {}) do append_node(child, depth + 1) end
    end
    if not report or #(report.structure or {}) == 0 then
      table.insert(lines, "  <no committed component structure>")
    else
      for _, node in ipairs(report.structure) do append_node(node, 1) end
    end
  end
  append_tree("Target parse structure", inspection)
  local function append_description_summary(title, entry)
    table.insert(lines, "")
    table.insert(lines, title .. " (component-collapsed observer summary):")
    if not entry or #(entry.inspection.structure or {}) == 0 then
      table.insert(lines, "  <no committed component structure>")
      return
    end
    local root = entry.inspection.structure[1]
    local counts = entry.structure_summary or { components = 0, terminals = 0 }
    table.insert(lines, string.format("  root %s; %d components, %d terminals",
      root.name, counts.components, counts.terminals))
  end
  append_description_summary("Grammar-description structure", description_reports.grammar)
  append_description_summary("Lexer-description structure", description_reports.lexer)

  local function append_diagnostics(title, values)
    table.insert(lines, "")
    table.insert(lines, title)
    if #values == 0 then
      table.insert(lines, "  none")
      return
    end
    for _, item in ipairs(values) do
      local span = type(item.span) == "table" and item.span or nil
      local location = span and (" bytes [" .. span.start .. ", " .. span["end"] .. ")")
        or " (no exact range available)"
      table.insert(lines, "  " .. item.category .. location .. ": " .. item.message)
    end
  end
  append_diagnostics("Target definition diagnostics:", configure.diagnostics or {})
  append_diagnostics("Target parser diagnostics:", inspection.diagnostics or {})
  append_diagnostics("Target lexical diagnostics:", inspection.lexical_diagnostics or {})
  append_diagnostics("Grammar-description parser diagnostics", grammar_report and grammar_report.diagnostics or {})
  append_diagnostics("Lexer-description parser diagnostics", lexer_report and lexer_report.diagnostics or {})
  append_diagnostics("Grammar meta-language build diagnostics",
    description_reports.grammar and description_reports.grammar.configure.diagnostics or {})
  append_diagnostics("Lexer meta-language build diagnostics",
    description_reports.lexer and description_reports.lexer.configure.diagnostics or {})
  return lines
end

local function render(state, configure, inspection, description_reports)
  local grammar_source = read_buffer(state.grammar_buf)
  local lexer_source = read_buffer(state.lexer_buf)
  local input_source = read_buffer(state.input_buf)
  local grammar_diagnostics, lexer_diagnostics, input_diagnostics = {}, {}, {}
  local grammar_seen, lexer_seen, input_seen = {}, {}, {}
  local function append_unique(target, seen, values)
    for _, item in ipairs(values or {}) do
      local span = type(item.span) == "table" and item.span or {}
      local key = item.category .. ":" .. tostring(span.start) .. ":" .. tostring(span["end"])
      if not seen[key] then
        seen[key] = true
        table.insert(target, item)
      end
    end
  end

  for _, item in ipairs(configure.diagnostics or {}) do
    if item.category:match("^lexer_") or item.category:match("^scanner_") then
      append_unique(lexer_diagnostics, lexer_seen, { item })
    else
      append_unique(grammar_diagnostics, grammar_seen, { item })
    end
  end
  local grammar_meta = description_reports.grammar and description_reports.grammar.inspection
  local lexer_meta = description_reports.lexer and description_reports.lexer.inspection
  if grammar_meta then
    append_unique(grammar_diagnostics, grammar_seen, grammar_meta.diagnostics)
    append_unique(grammar_diagnostics, grammar_seen, grammar_meta.lexical_diagnostics)
  end
  if lexer_meta then
    append_unique(lexer_diagnostics, lexer_seen, lexer_meta.diagnostics)
    append_unique(lexer_diagnostics, lexer_seen, lexer_meta.lexical_diagnostics)
  end
  append_unique(input_diagnostics, input_seen, inspection.diagnostics)
  append_unique(input_diagnostics, input_seen, inspection.lexical_diagnostics)

  diagnostics(state.grammar_buf, grammar_source, grammar_diagnostics)
  diagnostics(state.lexer_buf, lexer_source, lexer_diagnostics)
  diagnostics(state.input_buf, input_source, input_diagnostics)
  apply_highlights(
    state.grammar_buf,
    grammar_source,
    grammar_meta and grammar_meta.highlighted_tokens or {}
  )
  apply_highlights(
    state.lexer_buf,
    lexer_source,
    lexer_meta and lexer_meta.highlighted_tokens or {}
  )
  apply_highlights(state.input_buf, input_source, inspection.highlighted_tokens)

  if vim.api.nvim_buf_is_valid(state.panel_buf) then
    vim.bo[state.panel_buf].modifiable = true
    vim.api.nvim_buf_set_lines(
      state.panel_buf,
      0,
      -1,
      false,
      format_report(state, configure, inspection, description_reports)
    )
    vim.bo[state.panel_buf].modifiable = false
  end
end

local function inspect_description(state, role, source)
  local language_id = state.description_languages and state.description_languages[role]
  local config = language_id and state.language_configs[language_id]
  if not language_id or not config then
    return nil, false
  end
  local grammar_source = read_path(state.root .. "/" .. config.grammar)
  local lexer_source = read_path(state.root .. "/" .. config.lexer)
  local configure, definition_changed = configure_sources(language_id, grammar_source, lexer_source)
  local cached = state.description_reports[role]
  if cached
    and cached.source == source
    and cached.definition_revision == configure.definition_revision then
    return cached.report, definition_changed
  end
  local inspection = decode(native.inspect_description(
    language_id,
    source,
    vim.json.encode(config.highlights or {})
  ))
  local report = {
    configure = configure,
    inspection = inspection,
    structure_summary = structure_summary(inspection),
  }
  state.description_reports[role] = {
    source = source,
    definition_revision = configure.definition_revision,
    report = report,
  }
  return report, definition_changed
end

local function update_dependent_workbenches(language_id, origin)
  -- Dependent reports are identified by both source text and plan revision; defer peer updates to avoid re-entering this render.
  for language, state in pairs(workbenches) do
    local descriptions = state.description_languages or {}
    if language ~= origin
      and (descriptions.grammar == language_id or descriptions.lexer == language_id) then
      vim.schedule(function()
        if workbenches[language] == state then
          M.update(language)
        end
      end)
    end
  end
end

function M.update(language)
  local state = workbenches[language]
  if not state then
    return
  end
  local grammar = read_buffer(state.grammar_buf)
  local lexer = read_buffer(state.lexer_buf)
  local input = read_buffer(state.input_buf)
  local configure, configuration_changed = configure_sources(language, grammar, lexer, true)
  local inspection = decode(native.inspect(language, input, state.highlights_json))
  local grammar_report, grammar_changed = inspect_description(state, "grammar", grammar)
  local lexer_report, lexer_changed = inspect_description(state, "lexer", lexer)
  local description_reports = { grammar = grammar_report, lexer = lexer_report }
  render(state, configure, inspection, description_reports)
  if configuration_changed then
    update_dependent_workbenches(language, language)
  end
  if grammar_changed then
    update_dependent_workbenches(state.description_languages.grammar, language)
  end
  if lexer_changed then
    update_dependent_workbenches(state.description_languages.lexer, language)
  end
end

local function schedule_update(language)
  local state = workbenches[language]
  if not state then
    return
  end
  if state.timer then
    state.timer:stop()
    state.timer:close()
  end
  state.timer = vim.defer_fn(function()
    state.timer = nil
    M.update(language)
  end, 50)
end

local function set_filetype(buffer, filetype)
  vim.api.nvim_set_option_value("filetype", filetype, { buf = buffer })
end

local function setup_filetypes()
  if vim.filetype and vim.filetype.add then
    vim.filetype.add({ extension = { pyglot = "pyglot", lex = "pyglotlex" } })
  end
end

local function set_winbar(window, label)
  if window and vim.api.nvim_win_is_valid(window) then
    vim.api.nvim_set_option_value("winbar", "Pyglot: " .. label, { win = window })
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
  local manifest = decode(table.concat(vim.fn.readfile(manifest_path), "\n"))
  local config
  local language_configs = {}
  for _, candidate in ipairs(manifest.languages) do
    language_configs[candidate.id] = candidate
    if candidate.id == language then
      config = candidate
    end
  end
  assert(config, "unknown Pyglot language: " .. language)
  setup_filetypes()

  local grammar_path = root .. "/" .. config.grammar
  local lexer_path = root .. "/" .. config.lexer
  local example_path = root .. "/" .. config.example
  enter_workbench_tab(grammar_path)
  local grammar_buf = vim.api.nvim_get_current_buf()
  local grammar_win = vim.api.nvim_get_current_win()
  set_filetype(grammar_buf, "pyglot")
  local lexer_buf = open_file("vsplit", lexer_path)
  local lexer_win = vim.api.nvim_get_current_win()
  set_filetype(lexer_buf, "pyglotlex")
  local input_buf = open_file("split", example_path)
  local input_win = vim.api.nvim_get_current_win()
  local input_filetype = config.filetype or config.id
  set_filetype(input_buf, input_filetype)
  vim.cmd("botright 12new")
  local panel_buf = vim.api.nvim_get_current_buf()
  local panel_win = vim.api.nvim_get_current_win()
  vim.api.nvim_buf_set_name(panel_buf, "pyglot-native-" .. language .. "-inspector")
  vim.bo[panel_buf].buftype = "nofile"
  vim.bo[panel_buf].bufhidden = "wipe"
  vim.bo[panel_buf].swapfile = false
  vim.bo[panel_buf].filetype = "pyglotinspect"
  vim.bo[panel_buf].modifiable = false
  set_winbar(grammar_win, "Grammar (.pyglot)")
  set_winbar(lexer_win, "Lexer (.lex)")
  set_winbar(input_win, "Input (" .. input_filetype .. ")")
  set_winbar(panel_win, "Native Inspector")

  local state = {
    language = language,
    filetype = input_filetype,
    root = root,
    language_configs = language_configs,
    description_languages = manifest.description_languages or {},
    description_reports = {},
    highlights_json = vim.json.encode(config.highlights or {}),
    grammar_buf = grammar_buf,
    lexer_buf = lexer_buf,
    input_buf = input_buf,
    panel_buf = panel_buf,
    grammar_win = grammar_win,
    lexer_win = lexer_win,
    input_win = input_win,
    panel_win = panel_win,
  }
  workbenches[language] = state
  for _, buffer in ipairs({ grammar_buf, lexer_buf, input_buf }) do
    vim.api.nvim_create_autocmd({ "TextChanged", "TextChangedI" }, {
      buffer = buffer,
      callback = function()
        schedule_update(language)
      end,
    })
  end
  M.update(language)
  return state
end

function M.inspect_current()
  local buffer = vim.api.nvim_get_current_buf()
  for language, state in pairs(workbenches) do
    if state.input_buf == buffer then
      M.update(language)
      return true
    end
  end
  vim.notify("Current buffer is not an open Pyglot input", vim.log.levels.WARN)
  return false
end

vim.api.nvim_create_user_command("PyglotWorkbench", function(command)
  M.open_workbench(command.args ~= "" and command.args or "json")
end, { nargs = "?", desc = "Open synchronized Pyglot grammar, lexer, input, and inspector panes" })
vim.api.nvim_create_user_command("PyglotInspectNative", function()
  M.inspect_current()
end, { desc = "Refresh generated lexical and structural highlights in this Pyglot input" })

return M
