# Moth for Zed

Local, unpublished development extension for `.moth`, `.mtf` and `.mon`. It uses stock Zed's Tree-sitter features and does not start a compiler or language server.

## Prepare and install

Use Node.js `24.21.0`, Git, `tar`, [Zed 1.33.0](https://github.com/zed-industries/zed/releases/tag/v1.33.0) and either WASI SDK `34.0` (`WASI_SDK_PATH`) or Homebrew `llvm`, `wasi-libc`, `wasi-runtimes` and `wasm-ld`. The tested platform is macOS arm64. From the root of a checkout of `editor-support`, record its full revision and pick a new output directory:

```sh
grammar=$(git rev-parse HEAD)
out="$PWD/tmp/zed-moth"
mkdir -p "$PWD/tmp"
node editors/zed/scripts/project.cjs "$grammar" "$out"
```

The first projection can fetch the shared, checksum-verified npm guest archives. The projector reads first-party grammar and query sources from the selected commit, not your uncommitted edits. It also checks that the running projector and its local helper scripts match that commit byte for byte. If they differ, commit the tool changes and project that commit or run the projector from a checkout with matching scripts.

Repeating a projection of the same commit produces byte-identical grammar trees and extension queries, but `extension.toml` contains absolute `file://` URLs for the chosen output directory.

The projector writes one local Git source with separate grammar paths and an installable `extension/` directory. Zed loads it over a local `file://` URL. Keep the generated directory in place while the extension's installed. A new grammar revision requires a new projection.

On macOS, start the pinned app with a valid local `WASI_SDK_PATH` and a separate `--user-data-dir`. In the Command Palette, choose **zed: install dev extension** and select `$out/extension`. Zed builds the pinned Wasms during install, not when a Moth file opens. Without a local SDK, the pinned builder can try to fetch one.

To run the automated macOS smoke check instead, use a fresh projection and Python 3.11 or newer:

```sh
export WASI_SDK_PATH=/absolute/path/to/wasi-sdk-34.0
python3 editors/zed/tests/stock_host.py "$out" /absolute/path/to/Zed.app
```

If `WASI_SDK_PATH` is unset on macOS arm64, `stock_host.py` falls back to `/opt/homebrew/opt/llvm/bin/clang --target=wasm32-wasip1 --sysroot=/opt/homebrew/share/wasi-sysroot` (with `wasm-ld` on `PATH`).

The test fetches the committed local projection, builds with the pinned stock WASI flags and links the result into an isolated profile with HTML extension auto-install disabled. It opens actual fixtures and checks native languages, included ranges and tree retention after a saved edit. It doesn't drive the graphical install command or inspect rendered colours.

## Manual desktop checklist

- Open `source-structure.moth`, `mixed-templates.mtf`, `moth-markdown.mtf` and `code-listings.mtf` from the [shared fixtures](../tests/fixtures/). Open a `.mon` document with a nested record and a multiline sequence.
- In the Moth outline, check `display` and `show_card`. Fold `display` in the gutter and confirm the closing brace remains visible. Press Enter after a source opening brace and check that the body indents. In Vim mode, `%` matches authored braces and `vif` inside `display` selects the body without the outer braces.
- Inspect the HTML article, the `pré` and `fix` fragments around `[theme]`, its Markdown child and the inline CSS declaration with **dev: open highlights tree view**. The separate `aside` and literal HTML listing must remain separate guest bodies. See the clipping limitation below.
- In MTF, match the balanced brackets inside the literal `[42]` listing without treating the number as a live Moth expression. Check that a raw `{` does not start a Moth brace pair and that selecting code through raw text and toggling comments does not insert `--`. Moth and MTF disable native line-comment toggling to protect mixed selections. In MON, toggling a normal record-field line adds and removes `-- `.

## Known limitations

Stock Zed paints a guest node's full range, even when it crosses an excluded Moth interpolation. In the shared article, the HTML string covers zero-based byte columns `[49,63)` on row 1 while the Moth hole covers `[53,60)`. Dropping that capture would also drop the two valid string fragments. Native grouping does not fix rendering. The fix belongs in Zed itself and is pursued separately, so the lead accepts this limitation for preparation. The graphical checks above still need a desktop session with inspection access.

Zed's declarative query API also can't reject every nested error before a formatter's colon, truncate a guest precisely before every malformed child, project a guest for a lone unterminated `[` or clip Standard Markdown's inline block-continuation prefixes. The [pre-activation evidence](../pre-activation-progress.md) records the verified subset and exact known limits. See Zed's [language extension guide](https://zed.dev/docs/extensions/languages) for the host contract.

In a fresh profile, the Standard Markdown inline parser can reach the registry before Zed discovers its nested paragraph. The stock smoke test first makes a saved edit in that paragraph, then proves that a later edit reuses the committed inline tree. The delay on a cold open remains unqualified.
