local api, ts = vim.api, vim.treesitter
local runtime = vim.fn.fnamemodify(assert(arg[1], 'pass the installed runtime directory'), ':p')
local fixtures = vim.fs.joinpath(vim.fn.getcwd(), 'editors/tests/fixtures')
vim.opt.runtimepath = { runtime, vim.env.VIMRUNTIME }
vim.cmd('filetype plugin indent on')
vim.o.hidden = true

local function eq(want, got, label)
  if not vim.deep_equal(want, got) then
    error((label or 'value') .. ': expected ' .. vim.inspect(want) .. ', got ' .. vim.inspect(got), 2)
  end
end

local function has_capture(buf, row, col, lang, role)
  for _, capture in ipairs(ts.get_captures_at_pos(buf, row, col)) do
    if capture.lang == lang and (not role or capture.capture == role) then return true end
  end
  return false
end

local function open(path, ft)
  vim.cmd.edit({ args = { path } })
  local buf = api.nvim_get_current_buf()
  eq(ft, vim.bo[buf].filetype, path)
  return buf
end

local function scratch(suffix, lines, fileformat)
  local path = vim.fn.tempname() .. suffix
  vim.fn.writefile(lines, path, 'b')
  local buf = open(path, suffix:sub(2))
  if fileformat then eq(fileformat, vim.bo[buf].fileformat) end
  return buf
end

local function parse(buf, lang)
  local parser = ts.get_parser(buf)
  eq(lang, parser:lang(), 'loaded parser language')
  eq(14, ts.language.inspect(lang).abi_version, 'native source grammar ABI')
  local tree = assert(parser:parse(true)[1])
  assert(ts.highlighter.active[buf], 'ftplugin did not start the native highlighter')
  return parser, tree
end

local function language_for_byte(parser, row, col)
  return parser:language_for_range({ row, col, row, col + 1 }):lang()
end

local function ranges(buf, parser, lang)
  local child = assert(parser:children()[lang], 'missing active child ' .. lang)
  local sets = {}
  for _, tree in pairs(child:trees()) do
    local set = {}
    for _, r in ipairs(tree:included_ranges(true)) do
      assert(r[3] < r[6], 'zero-width guest range')
      eq({ api.nvim_buf_get_offset(buf, r[1]) + r[2], api.nvim_buf_get_offset(buf, r[4]) + r[5] }, { r[3], r[6] }, 'native byte offsets')
      set[#set + 1] = ('%d:%d–%d:%d'):format(r[1], r[2], r[4], r[5])
    end
    sets[#sets + 1] = table.concat(set, ' ')
  end
  table.sort(sets)
  return sets
end

local function projected(buf, child)
  -- Neovim's parser sees a final newline even when there is no content row
  -- after it. Use its byte offsets to extract ranges ending at that point.
  local source = table.concat(api.nvim_buf_get_lines(buf, 0, -1, false), '\n') .. '\n'
  local bodies = {}
  for _, tree in pairs(child:trees()) do
    local pieces = {}
    for _, r in ipairs(tree:included_ranges(true)) do pieces[#pieces + 1] = source:sub(r[3] + 1, r[6]) end
    bodies[table.concat(pieces)] = tree:root():sexpr()
  end
  return bodies
end

local html, css = 'moth_guest_html', 'moth_guest_css'
local markdown = 'moth_guest_moth_markdown'
local listing_markdown, listing_inline = 'moth_guest_markdown', 'moth_guest_markdown_inline'
local listings_fixture = vim.fs.joinpath(fixtures, 'code-listings.mtf')
local mixed_fixture = vim.fs.joinpath(fixtures, 'mixed-templates.mtf')
local missing = arg[2]
if missing == 'syntax-default' then
  eq(1, vim.g.syntax_on, 'normal startup enabled syntax')
  parse(open(mixed_fixture, 'mtf'), 'moth_template')
  return
elseif missing == 'syntax-off' then
  eq(nil, vim.g.syntax_on, 'startup honours syntax off')
  local hook_calls, loader_calls = 0, 0
  api.nvim_create_autocmd('Syntax', {
    pattern = 'moth_test_hook',
    callback = function() hook_calls = hook_calls + 1 end,
  })
  api.nvim_create_autocmd('SourcePre', {
    pattern = '*/syntax/synload.vim',
    callback = function() loader_calls = loader_calls + 1 end,
  })
  local buf = api.nvim_get_current_buf()
  vim.bo[buf].syntax = 'moth_test_hook'
  vim.bo[buf].spelloptions = 'camel'
  api.nvim_buf_set_lines(buf, 0, -1, false, { 'display {', 'this Label -> String', ':', 'return "x"', '}' })
  vim.bo[buf].shiftwidth = 2
  vim.bo[buf].filetype = 'moth'
  vim.cmd('normal! gg=G')
  eq('  return "x"', api.nvim_buf_get_lines(buf, 3, 4, false)[1], 'syntax off preserves native indentation')
  assert(not ts.highlighter.active[buf], 'syntax off did not prevent automatic highlighting')
  eq(nil, vim.g.syntax_on, 'attach changed global syntax state')
  eq(0, loader_calls, 'attach sourced the global syntax loader')
  eq('moth_test_hook', vim.bo[buf].syntax, 'attach changed the local syntax option')
  eq('camel', vim.bo[buf].spelloptions, 'attach changed the local spell options')
  local before = hook_calls
  api.nvim_exec_autocmds('Syntax', { pattern = 'moth_test_hook' })
  eq(before + 1, hook_calls, 'attach removed the user Syntax hook')
  vim.bo[buf].filetype = 'text'
  eq('', vim.bo[buf].indentexpr, 'syntax-off filetype cleanup removes Moth indentation')
  return
end

-- The isolated -u NONE harness deliberately enables syntax for colour tests.
vim.cmd('syntax on')
if missing then
  local notified = {}
  vim.notify = function(message, level)
    eq(vim.log.levels.WARN, level, 'missing asset notification level')
    notified[#notified + 1] = message
  end
  if missing == 'guest' then
    assert(require('moth.parsers').load('moth_template'))
    local custom = api.nvim_create_buf(false, true)
    api.nvim_set_current_buf(custom)
    api.nvim_buf_set_lines(custom, 0, -1, false, { '[$html:<em>no configured injection</em>]' })
    local parser = ts.get_parser(custom, 'moth_template', { injections = { moth_template = '' } })
    vim.bo[custom].filetype = 'mtf'
    parser:parse(true)
    assert(not vim.wait(100, function() return #notified > 0 end), 'warned about a guest ignored by the active query')
  elseif missing == 'guest-query-invalid' then
    local healthy = scratch('.mtf', { '[$html:<p>healthy</p>]' })
    parse(healthy, 'moth_template')
    assert(has_capture(healthy, 0, 8, html), 'bundled HTML query was not healthy')
    ts.query.set(html, 'highlights', '(moth_test_no_such_node) @tag')
  end
  local buf = open(mixed_fixture, 'mtf')
  if missing == 'root' then
    assert(not ts.highlighter.active[buf], 'missing root activated a highlighter')
  elseif missing == 'guest' or missing == 'guest-query-missing' or missing == 'guest-query-invalid' then
    local parser = parse(buf, 'moth_template')
    eq(missing == 'guest-query-missing', parser:children()[html] ~= nil,
      'only a load or query error prevents HTML injection')
    assert(not has_capture(buf, 1, 8, html), 'unavailable HTML query still colours a tag')
    assert(parser:children()[css] and parser:children()[markdown], 'unavailable HTML disabled another guest')
    assert(has_capture(buf, 1, 54, 'moth_template', 'variable'), 'unavailable HTML disabled root colour')
    assert(has_capture(buf, 3, 15, css), 'unavailable HTML disabled CSS colour')
  elseif missing == 'manifest' then
    local parser = parse(buf, 'moth_template')
    assert(not parser:children().moth_guest_html, 'private guest cannot load safely with no manifest')
  else
    error('unknown missing asset lane')
  end
  assert(vim.wait(1000, function() return #notified > 0 end), 'no missing asset warning')
  local message = table.concat(notified, '\n')
  local expected = { root = 'moth_template', guest = html, manifest = 'parsers.json',
    ['guest-query-missing'] = 'no effective query found', ['guest-query-invalid'] = 'moth_test_no_such_node' }
  assert(message:find(expected[missing], 1, true), message)
  if missing == 'guest' or missing:find('guest-query', 1, true) then
    eq(1, #notified, 'multiple HTML bodies warn once')
  end
  if missing:find('guest-query', 1, true) then
    assert(message:find('highlights query', 1, true), message)
    assert(message:find('queries/' .. html .. '/highlights.scm', 1, true), message)
  end
  assert(message:find('install', 1, true), 'missing remedy: ' .. message)
  if missing == 'guest-query-missing' then
    local html_rgb = 0x2c99ff
    api.nvim_set_hl(0, '@tag.' .. html, { fg = html_rgb })
    vim.cmd.redraw({ bang = true })
    api.nvim__inspect_cell(1, 1, 8)
    vim.cmd.redraw({ bang = true })
    local cell = api.nvim__inspect_cell(1, 1, 8)
    eq('a', cell[1], 'first rendered byte of article tag')
    assert(cell[2].foreground ~= html_rgb, 'missing HTML query still renders a tag colour')

    local listing = open(listings_fixture, 'mtf')
    local parser = parse(listing, 'moth_template')
    local block = assert(parser:children()[listing_markdown], 'missing query disabled Markdown block parsing')
    assert(block:children()[listing_inline], 'missing query disabled the healthy inline child')
    assert(not has_capture(listing, 3, 3, listing_markdown), 'missing query still colours a Markdown heading')
    assert(has_capture(listing, 6, 15, listing_inline, 'markup.raw'), 'missing block query disabled inline code colour')
    assert(vim.wait(1000, function() return #notified >= 2 end), 'no missing Markdown highlights warning')
    eq(2, #notified, 'one missing HTML and one missing Markdown highlights warning')
    assert(notified[2]:find('queries/' .. listing_markdown .. '/highlights.scm', 1, true), notified[2])

    local predicate = 'moth-test-unregistered?'
    ts.query.set(html, 'highlights', ('((tag_name) @test.html_override (#not-%s @test.html_override))'):format(predicate))
    local invalid = scratch('.mtf', { '[$html:<p>invalid override</p>]' })
    local invalid_parser = parse(invalid, 'moth_template')
    assert(not invalid_parser:children()[html], 'query with an unregistered handler still injected')
    assert(vim.wait(1000, function() return #notified >= 3 end), 'missing-query warning hid invalid override warning')
    eq(3, #notified, 'unregistered handler warns once')
    assert(notified[3]:find('no registered handler for #not-' .. predicate, 1, true), notified[3])

    ts.query.add_predicate(predicate, function() return false end)
    local override = scratch('.mtf', { '[$html:<p>override</p>]' })
    parse(override, 'moth_template')
    assert(has_capture(override, 0, 8, html, 'test.html_override'), 'registering the handler did not restore HTML colour')
  end
  print('Neovim missing ' .. missing .. ': ' .. message)
  return
end

local buf = open(mixed_fixture, 'mtf')
local parser = parse(buf, 'moth_template')
eq({
  '1:7–1:23 1:35–1:53 1:60–1:69 1:76–1:81 1:142–1:152',
  '2:7–2:54',
  '5:68–5:103',
  '5:7–5:16 5:104–5:114',
  '6:7–6:10',
  '7:7–7:15 7:21–7:30',
}, ranges(buf, parser, html), 'multi-node HTML and separate sibling regions')
eq({ '3:6–3:22 3:30–3:42 3:49–3:72', '4:15–4:23 4:31–4:60 4:67–4:74' }, ranges(buf, parser, css))
assert(vim.tbl_contains(ranges(buf, parser, markdown), '1:86–1:141'), 'missing independent article Markdown child')
eq(html, language_for_byte(parser, 1, 52), 'last included UTF-8 byte of HTML string')
eq('moth_template', language_for_byte(parser, 1, 54), 'Moth-owned HTML hole')
eq(html, language_for_byte(parser, 1, 60), 'first HTML byte after interpolation')
eq(markdown, language_for_byte(parser, 1, 90), 'nested Markdown body')
eq('moth_template', language_for_byte(parser, 5, 52), 'opaque head comment stays with root')

local configured_path = vim.fn.tempname() .. '.mtf'
vim.fn.writefile({ '# User-selected plain text' }, configured_path)
api.nvim_create_autocmd('BufReadPre', {
  pattern = configured_path,
  once = true,
  callback = function(event) vim.bo[event.buf].filetype = 'text' end,
})
open(configured_path, 'text')
-- Restore the mixed fixture's window before inspecting its rendered cells.
api.nvim_set_current_buf(buf)

-- The HTML CST string crosses [theme]; only the renderer's cells prove clipping.
local guest_group = '@string.' .. html
local guest_rgb, host_rgb, bracket_rgb, variable_rgb = 0x2c99ff, 0xb967aa, 0x70d080, 0xe68c48
local module_rgb, function_rgb = 0xc0d8f0, 0x9fe28c
api.nvim_set_hl(0, guest_group, { fg = guest_rgb })
api.nvim_set_hl(0, '@string.moth_template', { fg = host_rgb })
api.nvim_set_hl(0, '@punctuation.bracket.moth_template', { fg = bracket_rgb })
api.nvim_set_hl(0, '@variable.moth_template', { fg = variable_rgb })
api.nvim_set_hl(0, '@module.moth_template', { fg = module_rgb })
api.nvim_set_hl(0, '@function.call.moth_template', { fg = function_rgb })
vim.wo.wrap = false
-- The pinned test API enables highlight inspection on its first call.
-- Redraw after that so the grid uses the resulting attribute table.
vim.cmd.redraw({ bang = true })
api.nvim__inspect_cell(1, 1, 0)
local function check_rendering(stage, incomplete, string_rgb, qualified)
  eq(incomplete, assert(parser:parse(true)[1]):root():has_error(), stage .. ': root recovery')
  vim.cmd.redraw({ bang = true })
  local line = api.nvim_buf_get_lines(buf, 1, 2, false)[1]
  local witness = qualified and 'pré[@site paint(theme)]fix' or 'pré[theme]fix'
  local start = assert(line:find(witness, 1, true)) - 1
  local column = vim.fn.strdisplaywidth(line:sub(1, start))
  local expression = qualified and {
    { '@site', module_rgb }, { ' ', nil }, { 'paint', function_rgb },
    { '(', bracket_rgb }, { 'theme', variable_rgb }, { ')', bracket_rgb },
  } or { { 'theme', variable_rgb } }
  local spans = { { 'pré', string_rgb }, { '[', bracket_rgb } }
  vim.list_extend(spans, expression)
  vim.list_extend(spans, { { ']', bracket_rgb }, { 'fix', string_rgb } })
  for _, span in ipairs(spans) do
    for _, glyph in ipairs(vim.fn.split(span[1], '\\zs')) do
      local cell = api.nvim__inspect_cell(1, 1, column)
      eq(glyph, cell[1], stage .. ': screen column ' .. (column + 1))
      if span[2] then
        eq(span[2], cell[2].foreground, stage .. ': foreground at column ' .. (column + 1))
      end
      column = column + vim.fn.strdisplaywidth(glyph)
    end
  end
  assert(has_capture(buf, 1, start, html, 'string'), stage .. ': missing HTML string capture')
  local reference = assert(line:find('theme', start + #'pré[' + 1, true)) - 1
  assert(has_capture(buf, 1, reference, 'moth_template', 'variable'), stage .. ': missing Moth variable capture')
end

local title_open = assert(api.nvim_buf_get_lines(buf, 1, 2, false)[1]:find('[title]', 1, true)) - 1
check_rendering('complete article', false, guest_rgb)
api.nvim_set_hl(0, guest_group, {})
check_rendering('HTML capture with host fallback colour', false, host_rgb)
api.nvim_set_hl(0, guest_group, { fg = guest_rgb })
api.nvim_buf_set_text(buf, 1, title_open, 1, title_open + 1, {})
check_rendering('article with an incomplete title interpolation', true, guest_rgb)
api.nvim_buf_set_text(buf, 1, title_open, 1, title_open, { '[' })
check_rendering('restored article', false, guest_rgb)
local theme_start = assert(api.nvim_buf_get_lines(buf, 1, 2, false)[1]:find('pré[theme]fix', 1, true)) - 1 + #'pré['
api.nvim_buf_set_text(buf, 1, theme_start, 1, theme_start + #'theme', { '@site paint(theme)' })
check_rendering('qualified call in the HTML attribute', false, guest_rgb, true)
for _, expression in ipairs({ '(theme)', '(theme' }) do
  local previous = expression == '(theme)' and '@site paint(theme)' or '(theme)'
  api.nvim_buf_set_text(buf, 1, theme_start, 1, theme_start + #previous, { expression })
  parser:parse(true)
  eq(expression == '(theme)', not not has_capture(buf, 1, theme_start + 1, 'moth_template', 'variable'),
    'grouped reference requires an authored closing parenthesis')
end
api.nvim_buf_set_text(buf, 1, theme_start, 1, theme_start + #'(theme', { 'theme' })

local listing = open(vim.fs.joinpath(fixtures, 'code-listings.mtf'), 'mtf')
local listings = parse(listing, 'moth_template')
for _, name in ipairs({ 'moth', 'html', 'markdown', 'toml', 'json', 'yaml', 'css', 'c', 'sql', 'javascript', 'typescript', 'python', 'rust', 'bash' }) do
  local child = assert(listings:children()['moth_guest_' .. name], 'unsupported installed listing ' .. name)
  eq(1, #child:trees(), 'one local body for ' .. name)
end
for _, literal in ipairs({ { 0, '[42]', 'moth_guest_moth' }, { 1, '[literal]', html } }) do
  local row, spelling, lang = unpack(literal)
  local line = api.nvim_buf_get_lines(listing, row, row + 1, false)[1]
  local start = assert(line:find(spelling, 1, true)) - 1
  eq(lang, language_for_byte(listings, row, start), 'literal listing opening bracket')
  eq(lang, language_for_byte(listings, row, start + #spelling - 1), 'literal listing closing bracket')
  eq('moth_template', language_for_byte(listings, row, #line - 1), 'listing construction closing bracket')
end
local listing_md = listings:children().moth_guest_markdown
local inline = assert(listing_md:children().moth_guest_markdown_inline)
local inline_bodies = projected(listing, inline)
assert(inline_bodies['café 🦋 first\ncontinued `inline` end.'], vim.inspect(inline_bodies))
assert(not listing_md:children().moth_guest_html and not listing_md:children().moth_guest_javascript, 'literal Markdown recursively injected a guest')
for row = 30, 33 do
  local body_start = assert(api.nvim_buf_get_lines(listing, row, row + 1, false)[1]:find(':', 1, true))
  eq('moth_template', language_for_byte(listings, row, body_start), 'plain, unknown and computed listings')
end

local aliases = {
  { 'js', 'javascript' }, { 'ts', 'typescript' }, { 'py', 'python' }, { 'rs', 'rust' },
  { 'sh', 'bash' }, { 'shell', 'bash' }, { 'md', 'markdown_inline' }, { 'yml', 'yaml' }, { 'txt', false },
}
local alias_buf = scratch('.mtf', vim.tbl_map(function(entry) return ('[$code "%s":sample]'):format(entry[1]) end, aliases))
local alias_parser = parse(alias_buf, 'moth_template')
for row, entry in ipairs(aliases) do
  local owner = entry[2] and 'moth_guest_' .. entry[2] or 'moth_template'
  eq(owner, language_for_byte(alias_parser, row - 1, #entry[1] + 11), 'listing alias ' .. entry[1])
end

local markup = open(vim.fs.joinpath(fixtures, 'moth-markdown.mtf'), 'mtf')
local markup_parser, markup_tree = parse(markup, 'moth_template')
local markup_ranges = ' ' .. table.concat(ranges(markup, markup_parser, markdown), ' ') .. ' '
for _, marker in ipairs({ { 45, 16, '[' }, { 45, 27, ']' }, { 47, 15, '[' } }) do
  local row, col, spelling = unpack(marker)
  local line = api.nvim_buf_get_lines(markup, row, row + 1, false)[1]
  eq(spelling, line:sub(col + 1, col + 1), 'original Markdown marker')
  local range = ('%d:%d–%d:%d'):format(row, col, row, col + 1)
  assert(markup_ranges:find(' ' .. range .. ' ', 1, true), 'Markdown parser lost original marker ' .. range)
  eq(spelling, markup_tree:root():descendant_for_range(row, col, row, col + 1):type(),
    'projected marker stays a Moth delimiter')
  assert(has_capture(markup, row, col, 'moth_template', 'punctuation.bracket'), 'missing original Moth bracket capture')
  assert(not has_capture(markup, row, col, markdown), 'Markdown coloured a projected marker')
end
eq(markdown, language_for_byte(markup_parser, 45, 14), 'authored Markdown before an expression')
eq(markdown, language_for_byte(markup_parser, 45, 28), 'authored Markdown after an expression')
eq('moth_template', language_for_byte(markup_parser, 45, 17), 'expression gap stays Moth-owned')
assert(has_capture(markup, 45, 14, markdown, 'markup.raw'), 'missing Markdown code span before marker')

-- Bare `[` markers survive a CRLF file; changing the head-only child updates
-- just the owning body, without merging its still-valid sibling.
local edit_rows = { '[$md:`before [title] after`] [$md:**Sibling**]', 'Café 🦋' }
local edit = scratch('.mtf', { edit_rows[1] .. '\r', edit_rows[2] .. '\r', '' }, 'dos')
local edit_parser = parse(edit, 'moth_template')
local function check_edit(kind)
  local edited_root = assert(edit_parser:parse(true)[1]):root()
  local md = assert(edit_parser:children()[markdown])
  local md_bodies = projected(edit, md)
  assert(md_bodies['**Sibling**']:find('(strong', 1, true), 'valid sibling lost its presentation')
  if kind == 'expression' then
    assert(md_bodies['`before [] after`']:find('(expression_anchor)', 1, true), vim.inspect(md_bodies))
  else
    assert(md_bodies['`before [ after`']:find('(opaque_child)', 1, true), vim.inspect(md_bodies))
  end
  local fresh = api.nvim_create_buf(false, true)
  api.nvim_buf_set_lines(fresh, 0, -1, false, api.nvim_buf_get_lines(edit, 0, -1, false))
  local fresh_parser = ts.get_parser(fresh, 'moth_template')
  eq(edited_root:sexpr(), fresh_parser:parse(true)[1]:root():sexpr(), 'incremental versus fresh root')
  eq(md_bodies, projected(fresh, fresh_parser:children()[markdown]), 'incremental versus fresh Markdown')
  api.nvim_buf_delete(fresh, { force = true })
end
check_edit('expression')
api.nvim_buf_set_text(edit, 0, 14, 0, 19, { ':child' })
check_edit('opaque')
api.nvim_buf_set_text(edit, 0, 14, 0, 20, { 'title' })
check_edit('expression')

local grouped = scratch('.mtf', { '[$md:`a [([:child])] z`] [$md:`b [show([:child])] z`]' })
local grouped_parser = parse(grouped, 'moth_template')
local grouped_bodies = projected(grouped, grouped_parser:children()[markdown])
assert(grouped_bodies['`a [ z`']:find('(opaque_child)', 1, true), 'grouped template must split inline code')
assert(grouped_bodies['`b [] z`']:find('(expression_anchor)', 1, true), 'call with a template argument is still an expression')

-- JavaScript and Emacs check the same half-open UTF-8 intervals. Look at the
-- host CST to distinguish Markdown parser markers from authored text.
local policy_languages = {
  moth_guest_html = 'html', moth_guest_css = 'css', moth_guest_moth_markdown = 'moth-markdown',
  moth_guest_moth = 'moth',
}
local function policy_sort(units)
  table.sort(units, function(a, b)
    local left, right = a.included[1], b.included[1]
    if left[1] ~= right[1] then return left[1] < right[1] end
    if left[2] ~= right[2] then return left[2] < right[2] end
    return a.language < b.language
  end)
  return units
end

local function policy_units(parser, host_tree)
  local units = {}
  local function collect(child)
    local language = policy_languages[child:lang()]
    if language then
      for _, tree in pairs(child:trees()) do
        local included, content = {}, {}
        for _, range in ipairs(tree:included_ranges(true)) do
          included[#included + 1] = { range[3], range[6] }
          local marker = false
          if language == 'moth-markdown' and range[6] - range[3] == 1 then
            local node = host_tree:root():descendant_for_range(range[1], range[2], range[4], range[5])
            local kind = node:type()
            marker = not node:missing() and (kind == '[' or kind == ']')
          end
          if not marker then
            content[#content + 1] = { range[3], range[6] }
          end
        end
        units[#units + 1] = { language = language, included = included, content = content }
      end
    end
    for _, nested in pairs(child:children()) do
      collect(nested)
    end
  end
  collect(parser)
  return policy_sort(units)
end

local policy = vim.json.decode(table.concat(
  vim.fn.readfile(vim.fs.joinpath(fixtures, 'formatter-policy.json')), '\n'))
for _, case in ipairs(policy) do
  local lines = case.file and vim.fn.readfile(vim.fs.joinpath(fixtures, case.file))
    or vim.split((case.source:gsub('\n$', '')), '\n', { plain = true })
  local policy_buf = scratch('.' .. case.language, lines)
  local policy_parser, policy_tree = parse(policy_buf, case.language == 'mtf' and 'moth_template' or 'moth')
  eq(case.error, policy_tree:root():has_error(), case.name .. ' root error state')
  eq(policy_sort(case.units), policy_units(policy_parser, policy_tree), case.name .. ' guest projection')
end

-- A head-only chain can nest far past the host call stack. The marker walk
-- must stay iterative: the valid anchor keeps both original brackets and the
-- malformed leaf stays opaque rather than joining the recovered suffix.
for _, case in ipairs({
  { 10000, 'title', false, { '`before ', '[', ']', ' after`' } },
  { 2000, '[$html !:<i>Broken</i>]', true, { '`before ', '[', ' after`' } },
}) do
  local depth, leaf, has_error, expected = unpack(case)
  local line = '[$md:`before [' .. ('['):rep(depth) .. leaf .. (']'):rep(depth) .. '] after`] [$html:<b>Sibling</b>]'
  local buf = scratch('.mtf', { line })
  local parser, tree = parse(buf, 'moth_template')
  eq(has_error, tree:root():has_error(), 'deep nesting root error state')
  local body
  for _, guest in pairs(parser:children()[markdown]:trees()) do
    local included = guest:included_ranges(true)
    if included[1][3] == 5 then
      body = vim.tbl_map(function(range) return line:sub(range[3] + 1, range[6]) end, included)
    end
  end
  eq(expected, body, 'deep nesting Markdown projection')
  eq({ ['<b>Sibling</b>'] = true },
    vim.tbl_map(function() return true end, projected(buf, parser:children()[html])),
    'deep nesting HTML projection')
end

local source = open(vim.fs.joinpath(fixtures, 'source-structure.moth'), 'moth')
local source_parser = parse(source, 'moth')
assert(not source_parser:parse(true)[1]:root():has_error(), 'shared source fixture did not parse')
assert(has_capture(source, 34, 4, 'moth', 'function.builtin'), 'missing built-in source assert capture')
local function enable_folds()
  vim.wo.foldmethod, vim.wo.foldexpr = 'expr', 'v:lua.vim.treesitter.foldexpr()'
  vim.cmd('normal! zx')
  vim.cmd('normal! zM')
end

enable_folds()
eq(12, vim.fn.foldclosed(13), 'display function native fold')
eq(21, vim.fn.foldclosedend(13), 'display function ends at its authored brace')
eq(2, vim.fn.foldlevel(16), 'nested if inside display')
eq(0, vim.fn.foldlevel(22), 'fold does not swallow the following blank line')
vim.wo.foldmethod = 'manual'
local indented = scratch('.moth', { 'display {', 'this Label -> String', ':', '--[: shown]', 'text = "x"', 'return text', '}' })
vim.bo[indented].shiftwidth = 2
vim.cmd('normal! gg=G')
eq({ '  this Label -> String', ':', '  --[: shown]', '  text = "x"', '  return text', '}' },
  api.nvim_buf_get_lines(indented, 1, 7, false), 'indent a real source signature and body')

local docs = scratch('.moth', {
  '--[-- why', ':*documented*]', 'part = true',
  '--[$raw:**not markup**]', 'raw = true',
  'late = 1 --[:*not documentation*]',
  'page = [: **ordinary text** [$md:*nested*]]',
})
local docs_parser = parse(docs, 'moth')
local docs_bodies = projected(docs, assert(docs_parser:children()[markdown]))
eq({ ['*documented*'] = true, ['*nested*'] = true }, vim.tbl_map(function() return true end, docs_bodies),
  'only plain documentation and an explicit child select Markdown')

local docs_fold = scratch('.moth', { '--[:', '  *Documented*', ']', 'part = true' })
local _, docs_fold_tree = parse(docs_fold, 'moth')
local body_fold
for _, node in ts.query.get('moth', 'folds'):iter_captures(docs_fold_tree:root(), docs_fold) do
  if node:type() == 'construction' then body_fold = { node:range() } end
end
eq({ 0, 2, 2, 1 }, body_fold, 'the documentation template folds from its own bracket')
enable_folds()
eq(1, vim.fn.foldclosed(2), 'plain documentation folds as Markdown')
vim.wo.foldmethod = 'manual'

local mixed_indent = scratch('.mtf', {
  '[$html:<div>', '[:', '  # Header', '  [call(', 'value,', ')]', '  literal prose', ']', '</div>]',
})
parse(mixed_indent, 'moth_template')
enable_folds()
eq(-1, vim.fn.foldclosed(3), 'nested unformatted construction has no implicit Markdown fold')
eq(0, vim.fn.foldlevel(1), 'its HTML parent is not a Markdown fold')
vim.wo.foldmethod = 'manual'
vim.bo[mixed_indent].shiftwidth = 2
vim.cmd('normal! gg=G')
eq({ '  # Header', '  [call(', '    value,', '  )]', '  literal prose' },
  api.nvim_buf_get_lines(mixed_indent, 2, 7, false), 'only the embedded source expression gains indentation')

local many_holes = scratch('.mtf', { '[$html:<p>' .. ('content [value]'):rep(128) .. '</p>]' })
local many_parser = parse(many_holes, 'moth_template')
local many_trees = many_parser:children()[html]:trees()
eq(1, #many_trees, 'many chunks still create just one body')
eq(129, #many_trees[1]:included_ranges(true), 'every authored HTML fragment survived')

local mon = scratch('.mon', { 'settings = (', 'title = "Café 🦋",', 'values = [1, true],', '),', 'enabled = true' })
local _, mon_tree = parse(mon, 'mon')
assert(not mon_tree:root():has_error(), mon_tree:root():sexpr())
assert(has_capture(mon, 1, 0, 'mon', 'property'), 'missing MON record field capture')
vim.cmd('normal 2gggcc')
assert(api.nvim_buf_get_lines(mon, 1, 2, false)[1]:find('-- ', 1, true), 'stock gcc failed to comment a MON record field')
vim.cmd('normal gcc')
eq('title = "Café 🦋",', api.nvim_buf_get_lines(mon, 1, 2, false)[1], 'stock gcc uncomments the MON field')
local source_commentstring = vim.bo[indented].commentstring
assert(not source_commentstring:find('--', 1, true) and not vim.bo[buf].commentstring:find('--', 1, true), 'unsafe whole-selection Moth comment prefix')
vim.opt_local.spelloptions:append('camel')
vim.bo[mon].filetype = 'text'
assert(not ts.highlighter.active[mon], 'filetype change leaked the original highlighter')
eq('camel', vim.bo[mon].spelloptions, 'filetype cleanup preserves a later spell setting')
vim.bo[mon].syntax = 'vim'
vim.cmd.bunload({ args = { tostring(mon) }, bang = true })
assert(not api.nvim_buf_is_loaded(mon), 'fixture did not unload the switched buffer')
eq('camel', vim.bo[mon].spelloptions, 'a stale native detach callback must not reset spelloptions')
eq('vim', vim.bo[mon].syntax, 'a stale native detach callback must not reset syntax')
api.nvim_buf_delete(indented, { force = true })
assert(not ts.highlighter.active[indented], 'wiped buffer leaked a highlighter')
assert(ts.highlighter.active[buf], 'cleanup affected another loaded buffer')

local source_path = vim.fs.joinpath(fixtures, 'source-structure.moth')
vim.cmd.bdelete({ args = { tostring(source) }, bang = true })
assert(api.nvim_buf_is_valid(source) and not ts.highlighter.active[source], 'bdelete must detach without wiping the handle')
eq(source, open(source_path, 'moth'), 'same handle when reopening the deleted file')
parse(source, 'moth')
local owned = ts.highlighter.active[source]
local indentexpr = vim.bo[source].indentexpr
vim.cmd('doautocmd FileType moth')
assert(ts.highlighter.active[source] == owned, 'unchanged FileType discarded the active native highlighter')
eq(indentexpr, vim.bo[source].indentexpr, 'unchanged FileType must retain native indentation')
ts.start(source, 'mon')
local replacement = ts.highlighter.active[source]
assert(replacement and replacement ~= owned, 'fixture did not replace the plugin highlighter')
vim.bo[source].filetype = 'text'
assert(ts.highlighter.active[source] == replacement, 'filetype cleanup stopped a user replacement')
ts.stop(source)

local override = api.nvim_create_buf(false, true)
api.nvim_set_current_buf(override)
vim.bo[override].indentexpr = '0'
vim.bo[override].commentstring = '# %s'
vim.bo[override].preserveindent = true
vim.bo[override].filetype = 'mon'
eq('0', vim.bo[override].indentexpr, 'pre-existing user indentexpr')
eq('# %s', vim.bo[override].commentstring, 'pre-existing user commentstring')
vim.bo[override].filetype = 'text'
assert(vim.bo[override].preserveindent, 'filetype cleanup overwrote a user preserveindent setting')

-- Use fresh hosts for startup settings and for unavailable assets. A loaded
-- parser library stays resident until the editor exits.
local script = debug.getinfo(1, 'S').source:sub(2)
local function test_child(child_runtime, lane, startup)
  local command = { vim.v.progpath, '--headless', '-i', 'NONE', '-n' }
  vim.list_extend(command, startup or { '-u', 'NONE' })
  vim.list_extend(command, { '-l', script, child_runtime, lane })
  local result = vim.system(command, { text = true }):wait(3000)
  assert(result.code == 0, lane .. ': ' .. result.stderr)
end
local prepend_runtime = ('lua vim.opt.runtimepath:prepend(%q)'):format(runtime)
test_child(runtime, 'syntax-default', { '--clean', '--cmd', prepend_runtime })
test_child(runtime, 'syntax-off', { '--clean', '--cmd', prepend_runtime, '--cmd', 'syntax off' })
test_child(runtime, 'guest-query-invalid')

local manifest = vim.fs.joinpath(runtime, 'lua/moth/parsers.json')
local assets = vim.json.decode(table.concat(vim.fn.readfile(manifest), '\n'))
for _, lane in ipairs({
  { 'root', 'moth_template' }, { 'guest', html }, { 'manifest' }, { 'guest-query-missing' },
}) do
  local degraded = vim.fn.tempname()
  assert(vim.uv.fs_mkdir(degraded, 448))
  local ok, failure = pcall(function()
    for _, dir in ipairs({ 'ftdetect', 'ftplugin' }) do
      assert(vim.uv.fs_symlink(vim.fs.joinpath(runtime, dir), vim.fs.joinpath(degraded, dir)))
    end
    local queries = vim.fs.joinpath(runtime, 'queries')
    local projected_queries = vim.fs.joinpath(degraded, 'queries')
    if lane[1] == 'guest-query-missing' then
      assert(vim.fn.mkdir(projected_queries, 'p') == 1)
      for name, kind in vim.fs.dir(queries, { depth = 2 }) do
        if kind == 'directory' then
          assert(vim.uv.fs_mkdir(vim.fs.joinpath(projected_queries, name), 448))
        elseif name ~= html .. '/highlights.scm' and name ~= listing_markdown .. '/highlights.scm' then
          assert(vim.uv.fs_symlink(vim.fs.joinpath(queries, name), vim.fs.joinpath(projected_queries, name)))
        end
      end
    else
      assert(vim.uv.fs_symlink(queries, projected_queries))
    end
    local binary_dir = vim.fs.joinpath(degraded, 'parser')
    assert(vim.uv.fs_mkdir(binary_dir, 448))
    local omitted = lane[2] and assert(vim.iter(assets):find(function(entry) return entry.lang == lane[2] end)).path
    if lane[1] == 'manifest' then
      local modules = vim.fs.joinpath(degraded, 'lua', 'moth')
      assert(vim.fn.mkdir(modules, 'p') == 1)
      for name in vim.fs.dir(vim.fs.dirname(manifest)) do
        if name ~= 'parsers.json' then
          assert(vim.uv.fs_symlink(vim.fs.joinpath(vim.fs.dirname(manifest), name), vim.fs.joinpath(modules, name)))
        end
      end
    else
      assert(vim.uv.fs_symlink(vim.fs.joinpath(runtime, 'lua'), vim.fs.joinpath(degraded, 'lua')))
    end
    local installed = vim.fs.joinpath(runtime, 'parser')
    for name in vim.fs.dir(installed) do
      if name ~= omitted then
        assert(vim.uv.fs_symlink(vim.fs.joinpath(installed, name), vim.fs.joinpath(binary_dir, name)))
      end
    end
    test_child(degraded, lane[1])
  end)
  vim.fn.delete(degraded, 'rf')
  assert(ok, failure)
end
print('Neovim native integration: filetypes, all guest kinds, clipped rendering, incremental recovery, editing and cleanup passed')
