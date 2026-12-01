local M = {}
local registered = false

local function field(node, name)
  return node:field(name)[1]
end

local function delimiter(node, kind)
  return node and node:type() == kind and not node:missing()
end

-- A dirty body can still contain useful authored text. Reject recovery only
-- where it would have had to choose the formatter or its operand.
local function clean_prefix(construction, boundary)
  if not construction:has_error() then
    return true
  end
  for child in construction:iter_children() do
    if child == boundary then
      return true
    end
    if child:missing() or child:has_error() then
      return false
    end
  end
  return false
end

local function is_doc_operand(node)
  local parent = node:parent()
  while parent and parent:type() == 'grouped_expression' and field(parent, 'value') == node do
    node, parent = parent, parent:parent()
  end
  return parent and parent:type() == 'documentation' and field(parent, 'operand') == node
end

local function body_allowed(body, mode)
  local owner = body:parent()
  local separator = field(owner, 'separator')
  if not delimiter(field(owner, 'open'), '[') or not delimiter(separator, ':')
    or not clean_prefix(owner, separator)
  then
    return false
  end
  if mode == 'explicit' then
    return true
  end
  local head = field(owner, 'head')
  if head then
    if head:type() ~= 'construction_head' or field(head, 'formatter') then
      return false
    end
    -- Supplied guards and fresh children change composition, not formatting.
    for child in head:iter_children() do
      local kind = child:type()
      if kind:match('_directive$') and kind ~= 'supplied_directive' and kind ~= 'fresh_directive' then
        return false
      end
    end
  end
  return mode == 'implicit' or is_doc_operand(owner)
end

local function expression_close(node)
  local pending = { node }
  local first_close
  -- Authored head-only constructions can nest past the host call stack.
  while #pending > 0 do
    node = pending[#pending]
    pending[#pending] = nil
    local close = field(node, 'close')
    local head = field(node, 'head')
    if not delimiter(field(node, 'open'), '[') or not delimiter(close, ']')
      or field(node, 'separator') or field(node, 'body')
      or not head or head:type() ~= 'construction_head' or not clean_prefix(node, close)
    then
      return nil
    end
    first_close = first_close or close
    local has_expression = false
    for child in head:iter_children() do
      if child:named() and not child:extra() then
        local kind = child:type()
        if kind:match('_directive$') or kind == 'if_header' or kind == 'loop_header' then
          return nil
        end
        while child and child:type() == 'grouped_expression' do
          child = field(child, 'value')
        end
        if not child then
          return nil
        end
        if child:type() == 'construction' then
          pending[#pending + 1] = child
        end
        has_expression = true
      end
    end
    if not has_expression then
      return nil
    end
  end
  return first_close
end

local function projected_nodes(body, mode)
  local nodes = {}
  for child in body:iter_children() do
    local kind = child:type()
    if kind == 'template_text' and not child:missing() then
      nodes[#nodes + 1] = child
    elseif mode == 'markdown' then
      local open, close
      if kind == 'construction' then
        open = field(child, 'open')
        close = expression_close(child)
      elseif kind == 'ERROR' then
        open = child:child(0)
        if open and open:type() == 'construction' then
          open = field(open, 'open')
        end
        if open and select(3, open:start()) ~= select(3, child:start()) then
          open = nil
        end
      end
      -- An unrepresentable recovery node is a hard boundary. Keep only the
      -- safe prefix rather than joining the Markdown on either side of it.
      if not delimiter(open, '[') then
        break
      end
      nodes[#nodes + 1] = open
      if close then
        nodes[#nodes + 1] = close
      end
    end
  end
  return nodes
end

function M.is_markdown_marker(lang, host_tree, range)
  if lang ~= 'moth_guest_moth_markdown' or range[6] - range[3] ~= 1 then
    return false
  end
  -- A projected bracket is its own included range and remains a delimiter
  -- in the host CST. An authored bracket in text is part of template_text.
  local row, col = range[1], range[2]
  local node = host_tree:root():descendant_for_range(row, col, row, col + 1)
  return delimiter(node, '[') or delimiter(node, ']')
end

function M.register()
  if registered then
    return
  end
  vim.treesitter.query.add_predicate('moth-body?', function(match, _, _, args)
    return body_allowed(match[args[2]][1], args[3])
  end)
  vim.treesitter.query.add_directive('moth-project!', function(match, _, _, args)
    local content = args[2]
    -- Neovim 0.12.6 gives directives the same capture table that iter_matches
    -- later passes to LanguageTree. Replace one owner with its original CST
    -- text and delimiter nodes, in order, not synthetic ranges or text.
    match[content] = projected_nodes(match[content][1], args[3])
  end)
  vim.treesitter.query.add_directive('moth-guest!', function(match, _, _, args, metadata)
    local lang, content = args[2], match[args[3]]
    if content and #content > 0 and require('moth.parsers').need_guest(lang) then
      metadata['injection.language'] = lang
    end
  end)
  registered = true
end

return M
