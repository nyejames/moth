# Moth for Neovim

Local Tree-sitter support for `.moth`, `.mtf` and `.mon`. The plugin doesn't start a compiler, language server or download when you open a file.

## Install

Use [Neovim 0.12.6](https://github.com/neovim/neovim/releases/tag/v0.12.6), tested on macOS arm64. Build the [shared native parser inventory](../tree-sitter-moth/README.md) with Node.js `24.21.0`, npm `11.19.0`, `tar` and a native C toolchain. From the repository root:

```sh
npm --prefix editors/tree-sitter-moth ci
npm --prefix editors/tree-sitter-moth run build:native
mkdir -p "$PWD/tmp"
runtime="$PWD/tmp/neovim-moth"
node editors/neovim/scripts/install.cjs "$runtime"
```

Choose a new output directory. Keep it in place while Neovim uses it. Add the directory to `runtimepath` in `init.lua` before opening a Moth file:

```lua
vim.opt.runtimepath:append('/absolute/path/to/tmp/neovim-moth')
```

The explicit build needs network access on a cold archive cache. Neovim only reads the installed native libraries and queries. It uses the `moth`, `moth_template` and `mon` parser keys and separate `moth_guest_*` keys, so a query or parser under the stock `html` or `css` key can't replace the Moth guest. Neovim still honours overrides under the private keys. The plugin warns if a guest library or highlights query can't load. A missing query leaves the guest uncoloured but keeps its parser and any healthy nested guests. A library or query error skips the affected guest. Check query overrides first. To replace missing or outdated installed assets, rebuild and project a fresh runtime.

Your filetype, parser and buffer options take precedence. Automatic Tree-sitter highlighting requires syntax to be enabled when the filetype loads. Neovim enables syntax in a normal session unless you turn it off. With `:syntax off`, tree-based indentation and other structural editing still work. For a `-u NONE` session, run `:syntax on` before opening files if you want colours. To opt out of automatic Tree-sitter setup for one buffer, set `vim.b.moth_disable_treesitter = true` before its `FileType` event.

## Editing

- Colours follow the active theme. The native highlighter clips guest tokens at original Moth interpolation ranges.
- Indentation follows the source tree when you use `=`. The plugin leaves a pre-existing `indentexpr` alone and skips opaque template and guest text. Use `:setlocal preserveindent` if you want Neovim to keep existing tabs and spaces on non-blank lines. Stock `=` still trims whitespace-only lines. Neovim's `in` and `an` select Tree-sitter nodes in Visual mode.
- To fold in the current window, use `:setlocal foldmethod=expr foldexpr=v:lua.vim.treesitter.foldexpr()`. The plugin doesn't change window folding defaults.
- MON uses `-- ` for line comments. The plugin doesn't supply that prefix in Moth or MTF, where the same spelling can be literal body text.

## Verify

With the projected runtime from the install step:

```sh
nvim --headless -u NONE -i NONE -n -l editors/neovim/tests/integration.lua "$runtime"
MOTH_RUNTIME="$runtime" nvim -u NONE -i NONE -n \
  --cmd 'lua vim.opt.runtimepath:append(vim.env.MOTH_RUNTIME)' \
  --cmd 'filetype plugin indent on' --cmd 'syntax on' editors/tests/fixtures/mixed-templates.mtf
```

In the terminal editor, choose a theme and compare `pré`, `[theme]` and `fix` in the HTML article. The two HTML fragments share a guest colour family, with a separate Moth capture on `theme`. Open `source-structure.moth` to check `=` indentation, `vin` node selection and opt-in folds on `display`. Use `:Inspect` for capture details, not to prove clipping: it can list the whole HTML node at a point where the renderer clips its colour.

Neovim 0.12.6 scans each visible range separately when one buffer appears in multiple windows. A body that intersects two viewports can get two identical guest trees. The adapter doesn't combine unrelated bodies or force a whole-buffer query on each edit to hide this limitation. Its queries rely on the pinned host passing the directive callback's projected captures to the injection engine. Recheck both behaviours before changing the Neovim pin.
