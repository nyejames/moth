local api, ts = vim.api, vim.treesitter
local M = {}
local manifest_name = 'lua/moth/parsers.json'
local assets, parser_dir, manifest_error
local guest_available = {}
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

function M.warn(lang, kind, detail)
  if warned[lang] then
    return
  end
  warned[lang] = true
  vim.schedule(function()
    vim.notify(('Moth: %s Tree-sitter parser %q is unavailable (%s). Reinstall the parser assets with '
      .. '`node editors/neovim/scripts/install.cjs <new-absolute-runtime>`, use that runtime on runtimepath, '
      .. 'and restart Neovim. See editors/neovim/README.md.'):format(kind, lang, detail or 'no parser found'), vim.log.levels.WARN)
  end)
end

function M.need_guest(lang)
  if guest_available[lang] == nil then
    local loaded, error_message = M.load(lang)
    guest_available[lang] = loaded == true
    if not loaded then
      M.warn(lang, 'Guest', error_message)
    end
  end
  return guest_available[lang]
end

return M
