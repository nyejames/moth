local api, ts = vim.api, vim.treesitter
local parsers = require('moth.parsers')
local injections = require('moth.injections')
local M = {}
local attached = {}
local unloads = {}
local observed_parsers = setmetatable({}, { __mode = 'k' })
local root_languages = { moth = 'moth', mtf = 'moth_template', mon = 'mon' }

local function current_buf(buf)
  return buf == 0 and api.nvim_get_current_buf() or buf
end

local function root_language(filetype, actual_filetype)
  local default = root_languages[filetype]
  if filetype == 'mtf' and ts.language.get_lang(filetype) == filetype then
    -- get_filetypes puts the implicit mapping first. A second mtf means
    -- the user deliberately registered a parser under the filetype's own key.
    local filetypes = ts.language.get_filetypes(filetype)
    for i = 2, #filetypes do
      if filetypes[i] == filetype then
        return
      end
    end
    if api.nvim_get_runtime_file('parser/mtf.*', false)[1] then
      return
    end
    local ok, loaded = pcall(ts.language.add, filetype)
    if ok and loaded then
      return
    end
    ts.language.register(default, filetype)
  end
  if ts.language.get_lang(actual_filetype) == default then
    return default
  end
end

local function snapshot_options(buf, state)
  local options = vim.bo[buf]
  local syntax = options.syntax
  local spelloptions = options.spelloptions
  if state and state.added_spell_flag then
    local flags = vim.split(spelloptions, ',', { plain = true, trimempty = true })
    spelloptions = table.concat(vim.tbl_filter(function(flag) return flag ~= 'noplainbuffer' end, flags), ',')
  end
  return {
    syntax = (not state or syntax ~= '' or syntax ~= state.syntax) and syntax or nil,
    spelloptions = spelloptions,
  }
end

local function restore_options(buf, snapshot)
  if snapshot.syntax ~= nil then
    vim.bo[buf].syntax = snapshot.syntax
  end
  vim.bo[buf].spelloptions = snapshot.spelloptions
end

local function observe_detach(buf, parser)
  if observed_parsers[parser] then
    return
  end
  observed_parsers[parser] = true
  parser:register_cbs({
    on_detach = function()
      local unload = unloads[buf]
      if unload and not unload.snapshot then
        local state = attached[buf]
        if not state or not state.highlighter or ts.highlighter.active[buf] ~= state.highlighter then
          state = nil
        end
        -- Even stopped native highlighters retain their detach callbacks.
        -- Save current options before the first of those callbacks runs.
        unload.snapshot = snapshot_options(buf, state)
      end
    end,
  })
end

function M.detach(buf, unloading)
  buf = current_buf(buf)
  local state = attached[buf]
  if not state then
    return
  end
  attached[buf] = nil
  if not unloading and state.highlighter and ts.highlighter.active[buf] == state.highlighter then
    local previous_options = snapshot_options(buf, state)
    ts.stop(buf)
    restore_options(buf, previous_options)
  end
  local options = vim.bo[buf]
  if state.commentstring and options.commentstring == state.commentstring then
    options.commentstring = state.previous_commentstring
  end
end

function M.undo(buf, next_filetype)
  local state = attached[buf]
  if state and state.highlighter and state.filetype == next_filetype
    and vim.bo[buf].filetype == next_filetype
    and ts.highlighter.active[buf] == state.highlighter
    and vim.g.syntax_on == 1
    and not vim.b[buf].moth_disable_treesitter
    and root_language(next_filetype, next_filetype) == state.highlighter.tree:lang()
  then
    return
  end
  M.detach(buf)
end

function M.attach(buf, filetype)
  injections.register()
  buf = current_buf(buf)
  local vars, options = vim.b[buf], vim.bo[buf]
  if vars.did_ftplugin then
    return
  end
  vars.did_ftplugin = true
  local undo = "call v:lua.require'moth'.undo(bufnr(), expand('<amatch>'))"
  local previous_undo = vars.undo_ftplugin
  vars.undo_ftplugin = previous_undo and previous_undo ~= '' and (previous_undo .. ' | ' .. undo) or undo

  local state = attached[buf]
  if state then
    -- The unchanged FileType event ran structural undo and cleared the old
    -- ftplugin bookkeeping. Refresh both without starting another highlighter.
    require('moth.structure').attach(buf, state.highlighter.tree:lang())
    return
  end
  state = { filetype = filetype }
  attached[buf] = state
  if not unloads[buf] then
    local unload = {}
    unloads[buf] = unload
    api.nvim_create_autocmd('BufUnload', {
      buffer = buf,
      once = true,
      callback = function()
        unloads[buf] = nil
        M.detach(buf, true)
        if unload.snapshot then
          restore_options(buf, unload.snapshot)
        end
      end,
    })
  end

  local comment_info = api.nvim_get_option_info2('commentstring', { buf = buf })
  if options.commentstring == comment_info.default then
    state.previous_commentstring = options.commentstring
    -- Moth templates can contain literal text where -- is not a comment.
    state.commentstring = filetype == 'mon' and '-- %s' or ''
    options.commentstring = state.commentstring
  end

  local lang = root_language(filetype, options.filetype)
  if not lang or vars.moth_disable_treesitter or ts.highlighter.active[buf] then
    return
  end
  local loaded, error_message = parsers.load(lang)
  if not loaded then
    parsers.warn(lang, 'Root Tree-sitter parser', error_message)
    return
  end
  local parser, parser_error = ts.get_parser(buf, lang)
  if not parser then
    parsers.warn(lang, 'Root Tree-sitter parser', parser_error)
    return
  end
  require('moth.structure').attach(buf, lang)

  -- Neovim otherwise sources syntax/synload.vim in ts.start(), enabling
  -- global syntax and replacing Syntax hooks even in a syntax-off session.
  if vim.g.syntax_on ~= 1 then
    return
  end

  local syntax, spelloptions = options.syntax, options.spelloptions
  observe_detach(buf, parser)
  ts.start(buf, lang)
  if syntax ~= '' then
    options.syntax = syntax
  end
  state.highlighter = ts.highlighter.active[buf]
  state.syntax = options.syntax
  state.added_spell_flag = not vim.tbl_contains(vim.split(spelloptions, ',', { plain = true }), 'noplainbuffer')
end

local function language_at(parser, row, col, host_tree)
  local lang = parser:lang()
  for _, tree in pairs(parser:trees()) do
    for _, range in ipairs(tree:included_ranges(true)) do
      local after_start = row > range[1] or (row == range[1] and col >= range[2])
      local before_end = row < range[4] or (row == range[4] and col < range[5])
      if after_start and before_end then
        if host_tree and injections.is_markdown_marker(lang, host_tree, range) then
          return
        end
        for _, child in pairs(parser:children()) do
          local guest = language_at(child, row, col, tree)
          if guest then
            return guest
          end
        end
        return lang
      end
    end
  end
end

function M.active_language(buf, row, col)
  buf = current_buf(buf)
  local highlighter = attached[buf] and ts.highlighter.active[buf]
  if not highlighter or not api.nvim_buf_is_loaded(buf)
    or row < 0 or row >= api.nvim_buf_line_count(buf) or col < 0
  then
    return
  end
  local line = api.nvim_buf_get_lines(buf, row, row + 1, false)[1]
  if col > #line then
    return
  end

  local parser = highlighter.tree
  parser:parse({ row, col, row, col + 1 })
  return language_at(parser, row, col)
end

return M
