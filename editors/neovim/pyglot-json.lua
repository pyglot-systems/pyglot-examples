local M = {}
local namespace = vim.api.nvim_create_namespace("pyglot-json")
local generation = {}
local timers = {}

local function position(buffer, source, byte_offset)
  local lines = vim.api.nvim_buf_get_lines(buffer, 0, -1, false)
  -- The final EOL is in the parser input, but Neovim represents it as an option.
  if byte_offset == #source and vim.api.nvim_get_option_value("endofline", { buf = buffer }) then
    return #lines - 1, #lines[#lines]
  end
  local prefix = source:sub(1, byte_offset)
  local _, line_count = prefix:gsub("\n", "")
  local last_newline = prefix:match("()\n[^\n]*$")
  return line_count, byte_offset - (last_newline or 0)
end

local function current_source(buffer)
  local lines = vim.api.nvim_buf_get_lines(buffer, 0, -1, false)
  local source = table.concat(lines, "\n")
  if vim.api.nvim_get_option_value("endofline", { buf = buffer }) then
    source = source .. "\n"
  end
  return source
end

-- Run the authored lexer and grammar through pyglot-lab's generated scanner/parser.
function M.check(buffer)
  buffer = buffer == 0 and vim.api.nvim_get_current_buf() or buffer
  if not vim.api.nvim_buf_is_valid(buffer) then
    return
  end

  -- A manual check also invalidates the previous diagnostic while parsing.
  vim.diagnostic.reset(namespace, buffer)
  generation[buffer] = (generation[buffer] or 0) + 1
  local run = generation[buffer]
  local changedtick = vim.api.nvim_buf_get_changedtick(buffer)
  local source = current_source(buffer)
  local command = vim.g.pyglot_lab_command or "pyglot-lab"
  local grammar = vim.g.pyglot_json_grammar or "crates/pyglot-lab/grammars/json.pyglot"
  local lexer = vim.g.pyglot_json_lexer or "crates/pyglot-lab/grammars/json.lex"
  local argv = {
    command, "parse", grammar, "--lexer", lexer, "--input", "-", "--format", "json",
  }

  vim.system(argv, { stdin = source, text = true }, function(result)
    vim.schedule(function()
      -- Buffer identity and changedtick guard against late results for edited text.
      if not vim.api.nvim_buf_is_valid(buffer)
        or generation[buffer] ~= run
        or vim.api.nvim_buf_get_changedtick(buffer) ~= changedtick then
        return
      end
      local decoded, response = pcall(vim.json.decode, result.stdout or "")
      if not decoded or type(response) ~= "table" or response.protocol ~= 1 then
        local detail = (result.stderr or ""):gsub("%s+$", "")
        vim.notify("Pyglot lab returned an invalid response: " .. detail, vim.log.levels.ERROR)
        return
      end
      if response.ok then
        vim.diagnostic.set(namespace, buffer, {})
        return
      end
      local span = response.span or { start = 0, ["end"] = 0 }
      local start_line, start_col = position(buffer, source, span.start)
      local end_line, end_col = position(buffer, source, span["end"])
      vim.diagnostic.set(namespace, buffer, {
        {
          lnum = start_line,
          col = start_col,
          end_lnum = end_line,
          end_col = end_col,
          severity = vim.diagnostic.severity.ERROR,
          message = response.kind .. ": " .. response.message,
          source = "Pyglot generated JSON grammar",
        },
      })
    end)
  end)
end

local function schedule_check(buffer)
  vim.diagnostic.reset(namespace, buffer)
  if timers[buffer] then
    timers[buffer]:stop()
    timers[buffer]:close()
  end
  timers[buffer] = vim.defer_fn(function()
    timers[buffer] = nil
    M.check(buffer)
  end, 80)
end

function M.attach(buffer)
  buffer = buffer == 0 and vim.api.nvim_get_current_buf() or buffer
  vim.api.nvim_create_autocmd({ "TextChanged", "TextChangedI" }, {
    buffer = buffer,
    callback = function()
      schedule_check(buffer)
    end,
  })
  M.check(buffer)
end

vim.api.nvim_create_user_command("PyglotJsonCheck", function()
  M.check(0)
end, { desc = "Parse the current JSON buffer with generated Pyglot plans" })

vim.api.nvim_create_autocmd("FileType", {
  pattern = "json",
  callback = function(event)
    M.attach(event.buf)
  end,
})

return M
