# Moth for Emacs

Local Tree-sitter modes for `.moth`, `.mtf` and `.mon`. Opening a file doesn't start the Moth compiler or a language server, or download assets.

## Install

Use a Tree-sitter-enabled GNU Emacs 31.1 or later. The verified build here is `31.1` development revision `fac653279dcb` on macOS arm64. From the repository root, build and install the [shared native parsers](../tree-sitter-moth/README.md) into a new directory:

```sh
npm --prefix editors/tree-sitter-moth ci
npm --prefix editors/tree-sitter-moth run build:native
mkdir -p "$PWD/tmp"
runtime="$PWD/tmp/emacs-moth"
node editors/emacs/scripts/install.cjs "$runtime"
```

Add the adapter and its assets to `init.el`:

```elisp
(add-to-list 'load-path "/absolute/path/to/checkout/editors/emacs")
(setq moth-ts-asset-directory "/absolute/path/to/checkout/tmp/emacs-moth")
(require 'moth-ts-mode)
```

The modes use the installed native libraries. An unavailable Tree-sitter build or root parser leaves the buffer editable and reports how to get syntax support. A missing guest leaves the surrounding Moth and other installed guests active. Rebuild the native assets, project into a new directory and restart Emacs after changing libraries.

## Editing

- Imenu and the native defun commands use the source tree. `M-x moth-ts-mark-node` selects a source node and expands to its parent on repetition.
- `TAB` and `indent-region` use the source or MON tree. Set `moth-ts-indent-offset` to change the indentation width. Opaque template text doesn't acquire source indentation.
  In a narrowed buffer, use the bound `TAB` command or `M-x moth-ts-indent-for-tab`; explicitly invoking stock `M-x indent-for-tab-command` bypasses the mode's remap and widens before the indentation callback.
- MON uses `-- ` for line comments. Moth and MTF don't supply a whole-selection line comment prefix, because `--` can be literal template text.
- Colours follow the active theme. A guest parser receives only its own ordered ranges. Font Lock clips the guest's faces at Moth-owned interpolation and delimiter ranges.

## Verify

Use the installed runtime from the first step:

```sh
MOTH_TS_ASSETS="$runtime" emacs -Q --batch -L editors/emacs \
  -l editors/emacs/tests/moth-ts-tests.el -f ert-run-tests-batch-and-exit
MOTH_TS_ASSETS="$runtime" emacs -Q -nw -L editors/emacs \
  --eval '(setq moth-ts-asset-directory (getenv "MOTH_TS_ASSETS"))' \
  -l moth-ts-mode editors/tests/fixtures/mixed-templates.mtf
```

If the pinned macOS build reports errors from its native Lisp compiler during this smoke check, start `emacs -nw --no-site-file --no-site-lisp --init-directory <private-directory>` instead of `emacs -Q -nw`. Put `(setq native-comp-jit-compilation nil native-comp-enable-subr-trampolines nil)` in that directory's `early-init.el` and keep the adapter flags above. This doesn't change the Tree-sitter grammar libraries or your normal Emacs profile.

In the terminal editor, compare `pré`, `[theme]` and `fix` under an installed theme. Use Imenu and `M-x moth-ts-mark-node` in `source-structure.moth`, and try indenting a source statement with `TAB`. A buffer narrowed to the attribute still uses the original HTML intervals on both sides of the Moth interpolation.

For a macOS GUI check, start Emacs 31.1 from the repository root with the same installed runtime. `--init-directory` doesn't stop Emacs reading `~/.emacs`, so give the check a disposable `HOME` as well. If the build needs the native Lisp workaround above, put those settings in the private directory's `early-init.el` before starting Emacs.

```sh
gui_profile=$(mktemp -d "$PWD/tmp/emacs-gui.XXXXXX")
HOME="$gui_profile" MOTH_TS_ASSETS="$runtime" emacs --no-site-file --no-site-lisp \
  --init-directory "$gui_profile" -L editors/emacs \
  --eval '(setq moth-ts-asset-directory (getenv "MOTH_TS_ASSETS"))' \
  -l moth-ts-mode editors/tests/fixtures/mixed-templates.mtf
```

1. In the GUI frame, evaluate `M-: window-system` and confirm `ns`. Evaluate `M-: (list major-mode (mapcar #'treesit-parser-language (treesit-parser-list nil nil t)))`. Check for `moth-template-ts-mode`, the `moth-ts-mtf` parser and the `moth-guest-html`, `moth-guest-css` and `moth-guest-moth-markdown` parsers. Open `editors/tests/fixtures/source-structure.moth` with `C-x C-f` and use the same expression to check for `moth-ts-mode` and `moth-ts-moth`.
2. Return to `mixed-templates.mtf`. Use `M-x describe-char` on `pré` and `fix` to confirm `font-lock-string-face`, on each bracket of `[theme]` to confirm `font-lock-bracket-face` and on `theme` to confirm `font-lock-variable-name-face` without the string face.
3. Insert ` <b>Priya</b>` after `Sibling`. Use `M-x describe-char` on the `b` of each inserted tag to confirm `font-lock-function-name-face`. Use `M-x load-theme` to switch to `modus-vivendi` and repeat the checks.
4. Check `*Messages*` for adapter errors and quit without saving the fixture.
