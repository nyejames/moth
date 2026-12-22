local api, ts = vim.api, vim.treesitter
local M = {}
local manifest_name = 'lua/moth/parsers.json'
local assets, parser_dir, manifest_error
local guest_loaded = {}
local checked_highlights = setmetatable({}, { __mode = 'k' })
local highlights_asset = 'Guest Tree-sitter highlights query'
local warned = {}

local function read_assets()
  local manifest = api.nvim_get_runtime_file(manifest_name, false)[1]
  if not manifest then
    return nil, manifest_name .. ' is not on runtimepath'
  end
  local ok, entries = pcall(function()
    return vim.json.decode(table.concat(vim.fn.readfile(manifest), '\n'))
  end)
  if not ok or not vim.islist(entries) then
    return nil, 'invalid parser manifest: ' .. manifest
  end

  local indexed = {}
  for _, entry in ipairs(entries) do
    if type(entry) ~= 'table' or type(entry.lang) ~= 'string' or type(entry.symbol) ~= 'string'
      or type(entry.abi) ~= 'number' or type(entry.path) ~= 'string'
    then
      return nil, 'invalid parser entry in ' .. manifest
    end
    indexed[entry.lang] = entry
  end
  parser_dir = vim.fs.joinpath(vim.fs.dirname(vim.fs.dirname(vim.fs.dirname(manifest))), 'parser')
  return indexed
end

function M.load(lang)
  if not assets and not manifest_error then
    assets, manifest_error = read_assets()
  end
  local entry = assets and assets[lang]
  local options
  if entry then
    local asset_path = vim.fs.joinpath(parser_dir, entry.path)
    local preferred = api.nvim_get_runtime_file('parser/' .. lang .. '.*', false)[1]
    if not preferred or preferred == asset_path then
      if entry.abi < ts.minimum_language_version or entry.abi > ts.language_version then
        return nil, ('asset ABI %d is outside Neovim’s supported range %d–%d'):format(
          entry.abi, ts.minimum_language_version, ts.language_version)
      end
      options = { path = asset_path, symbol_name = entry.symbol }
    end
  end

  -- Neovim validates the library's actual ABI when loading it. Its registry also
  -- preserves a parser the user already loaded under this key.
  local ok, loaded, detail = pcall(ts.language.add, lang, options)
  if ok and loaded then
    return true
  end
  return nil, manifest_error or (ok and detail or loaded)
end

function M.warn(lang, asset, detail, reason)
  local key = reason or asset
  local failures = warned[lang]
  if not failures then
    failures = {}
    warned[lang] = failures
  elseif failures[key] then
    return
  end
  failures[key] = true
  vim.schedule(function()
    local remedy = asset == highlights_asset and ('Check user overrides for queries/%s/highlights.scm. '):format(lang)
    vim.notify(('Moth: %s for %q is unavailable (%s). %sProject a fresh runtime with '
      .. '`node editors/neovim/scripts/install.cjs <new-absolute-runtime>`, use that runtime on runtimepath, '
      .. 'and restart Neovim. See editors/neovim/README.md.'):format(
        asset, lang, detail or 'no parser found', remedy or ''), vim.log.levels.WARN)
  end)
end

local function unknown_handler(query)
  if checked_highlights[query] then
    return
  end
  local predicates, directives
  for _, pattern in pairs(query.info.patterns) do
    for _, operation in ipairs(pattern) do
      local name = operation[1]
      -- Match the pinned host's directive suffix and negated predicate lookup.
      if name:sub(-1) == '!' then
        directives = directives or ts.query.list_directives()
        if not vim.tbl_contains(directives, name) then
          return name
        end
      else
        predicates = predicates or ts.query.list_predicates()
        local predicate = name:match('^not%-(.*)$') or name
        if not vim.tbl_contains(predicates, predicate) then
          return name
        end
      end
    end
  end
  -- The host can add or replace handlers, not remove them. Retry failures
  -- because users may register a missing handler after the first parse.
  checked_highlights[query] = true
end

function M.need_guest(lang)
  if guest_loaded[lang] == nil then
    local loaded, detail = M.load(lang)
    guest_loaded[lang] = loaded == true
    if not loaded then
      M.warn(lang, 'Guest Tree-sitter parser', detail)
    end
  end
  if not guest_loaded[lang] then
    return false
  end

  -- Resolve the same query as Neovim's highlighter, including user overrides.
  -- Let Neovim cache it so query.set() and runtimepath changes retain precedence.
  local ok, highlights = pcall(ts.query.get, lang, 'highlights')
  if not ok then
    M.warn(lang, highlights_asset, highlights, 'invalid query')
    return false
  end
  if not highlights then
    -- An uncoloured tree can still have healthy child guests.
    M.warn(lang, highlights_asset, 'no effective query found', 'missing query')
    return true
  end
  local unknown = unknown_handler(highlights)
  if unknown then
    M.warn(lang, highlights_asset, 'no registered handler for #' .. unknown, 'unknown handler')
    return false
  end
  return true
end

return M
