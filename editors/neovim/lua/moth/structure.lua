local M = {}

local indentexpr = "v:lua.require'moth.structure'.indent()"

local function before(row, col, other_row, other_col)
  return row < other_row or row == other_row and col < other_col
end

function M.indent()
  local buf = vim.api.nvim_get_current_buf()
  local key = vim.b[buf].moth_indent_parser
  if not key or vim.bo[buf].indentexpr ~= indentexpr then
    return -1
  end

  local parser = vim.treesitter.get_parser(buf, key)
  local query = vim.treesitter.query.get(key, 'indents')
  local tree = parser and parser:parse()[1]
  if not query or not tree then
    return -1
  end

  local row = vim.v.lnum - 1
  local line = vim.api.nvim_buf_get_lines(buf, row, row + 1, false)[1]
  local col = (line:find('%S') or #line + 1) - 1
  local scope_row, scope_col = -1, 0
  local opaque_row, opaque_col = -1, 0
  local closed, align = false, false

  for _, match in query:iter_matches(tree:root(), buf, row, row + 1) do
    local nodes = {}
    for id, captures in pairs(match) do
      nodes[query.captures[id]] = captures[1]
    end
    if nodes.opaque then
      local start_row, start_col, end_row, end_col = nodes.opaque:range()
      if nodes.separator then
        start_row, start_col = nodes.separator:end_()
      end
      if not before(row, col, start_row, start_col) and before(row, col, end_row, end_col)
        and before(opaque_row, opaque_col, start_row, start_col) then
        opaque_row, opaque_col = start_row, start_col
      end
    elseif nodes.indent then
      local open_row, open_col = nodes.open:start()
      local end_row, end_col = nodes.indent:end_()
      if nodes.close then
        end_row, end_col = nodes.close:start()
      end
      if not nodes.open:missing() and open_row < row and not before(end_row, end_col, row, col)
        and before(scope_row, scope_col, open_row, open_col) then
        scope_row, scope_col = open_row, open_col
        closed = nodes.close ~= nil and not nodes.close:missing() and end_row == row and end_col == col
      end
    elseif nodes.align then
      local align_row, align_col = nodes.align:start()
      align = align or align_row == row and align_col == col
    end
  end

  -- A body owns its whitespace. Only an actual code delimiter inside that
  -- body can take back indentation, not a delimiter in an enclosing block.
  if opaque_row >= 0 and not before(opaque_row, opaque_col, scope_row, scope_col) then
    return -1
  end
  if scope_row < 0 then
    return key == 'moth_template' and -1 or 0
  end
  local base = vim.fn.indent(scope_row + 1)
  return base + ((closed or align) and 0 or vim.fn.shiftwidth())
end

function M.detach()
  if vim.bo.indentexpr == indentexpr then
    vim.bo.indentexpr = ''
  end
  vim.b.moth_indent_parser = nil
end

function M.attach(buf, parser_key)
  if vim.bo[buf].indentexpr ~= '' then
    return
  end
  vim.b[buf].moth_indent_parser = parser_key
  vim.bo[buf].indentexpr = indentexpr
  local undo = vim.b[buf].undo_ftplugin
  local cleanup = "call v:lua.require'moth.structure'.detach()"
  vim.b[buf].undo_ftplugin = undo and undo ~= '' and (undo .. ' | ' .. cleanup) or cleanup
end

return M
