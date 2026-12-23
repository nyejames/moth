# Moth for VS Code

Unpublished desktop development extension for `.moth`, `.mtf` and `.mon`. It runs without the Moth compiler, a language server or project code.

## Build and test

Use Node.js `24.21.0`, npm `11.19.0` and the Emscripten SDK pinned in the [shared grammar setup](../tree-sitter-moth/README.md). From the repository root:

```sh
npm --prefix editors/tree-sitter-moth ci
cd editors/vscode
npm ci
npm test
npm run package:dev
npm run test:runtime
npm run test:host
```

`npm run build` compiles the adapter and stages the shared Wasm parsers, queries and notices in `dist/`. `package:dev` runs that build and writes `moth-development.vsix`. After building, `npx --no-install vsce ls --tree` lists the proposed package contents. The VSIX also includes the locked Web Tree-sitter runtime and its MIT licence.

After a successful `npm run build`, run `npx --no-install tsc -p tsconfig.json` from `editors/vscode` for changes confined to `src/`. It doesn't restage the shared runtime, parsers or queries, so changes there, packaging and qualification still need a fresh `npm run build`.

A cold build needs `tar` and network access for the pinned grammar sources. The installed VSIX reads local assets. From `editors/vscode`, open a copy of the mixed-template sample in a disposable desktop profile:

```sh
node scripts/test-host.cjs --manual
```

The launcher prints the temporary profile path and keeps it across relaunches. Quit the isolated Code instance and any relaunched copies before deleting that directory. Both install and launch use private user data and extensions, even if you run the command from a Code terminal or keep portable data next to the app.

`npm test` loads the actual grammars from desktop VS Code `1.151.0` (`b0a88f1ae0e77a6c2f8c67a67ff4f514ab307a97`). Set `VSCODE_BIN` to the `code` CLI inside that stock installation if the default doesn't suit your setup. `test:static` needs no Code installation. `test:host` installs the VSIX in a fresh local profile and checks the three file types, public providers, editing and the native scope inspector. It needs a graphical desktop. The tested host is macOS arm64. Linux, Windows, remote and web hosts aren't qualified. The isolated launcher doesn't support Windows.

## What each highlighter owns

Tree-sitter supplies document-local syntax trees, guest ranges, folding, symbols and structural selection. The extension publishes non-overlapping syntax tokens through VS Code's semantic token API. They don't resolve names or infer types. Standard theme selectors still apply: for example, guest tags use `type`, attributes use `property` and headings use `type.documentation` with a `markup.heading` fallback. TextMate provides emphasis, initial tokenisation, semantic-off fallback and the embedded language IDs that native editing commands see. This extension doesn't override the user's semantic highlighting setting.

Guest assets load when a token request reaches a body that uses them. Edits keep the root tree current without running guest queries when nobody asks for syntax tokens.

Moth and MTF leave native line commenting disabled rather than inserting `--` into template text. MON retains its line comment command. Source brackets support matching and indentation. Raw text doesn't use Moth brace matching where TextMate selects the raw scope. Common final-design Moth and MTF constructs are contributed as snippets in `snippets/moth.json`.

If syntax assets fail to load, check the **Moth** Output channel, then rebuild or reinstall the VSIX. A missing root removes Tree-sitter features for that file format but leaves TextMate active. A missing guest leaves the root and other available guests active.

TextMate colours TOML keys and values without semantic highlighting. The template boundary fixes cover these cases:

- An inline `$css "inline"` value without a final semicolon.
- An unfinished `$html` tag that starts on the closing line, including a quoted attribute with Moth interpolation.
- Moth interpolation immediately after an HTML tag name, as in `<div[attrs]>`.
- A plain final paragraph in a multiline `$code "markdown"` listing that ends against `]`.

Semantic highlighting doesn't change the TextMate scopes that native editing commands use. These known cases still keep a guest scope past the closing `]` until a later line closes the guest:

- CSS comments or functions started earlier, such as `/*` or `rgb(`.
- HTML tags or `<script>` and `<style>` elements started on an earlier line, or an unquoted value such as `class=pre[name]post` that absorbs the interpolation.
- Literal `$code "html"` and `$code "css"` listings whose last tag or declaration runs into the closing `]`, such as `p { color: red]`.
- Markdown list, blockquote or indented continuations, or a fence whose closing backticks touch `]`.
- Unclosed TOML triple strings, or TOML `#` and JavaScript `//` comments before the closing `]`.

The compiler rejects documentation inside call arguments, a type body or a callable head. TextMate colours it as documentation and semantic highlighting marks it as an error.

## Provenance

The TextMate fallback comes from [moth-vscode-highlighting](https://github.com/nyejames/moth-vscode-highlighting/tree/392641f3476a05bd73951832e3ce45536775ae4c) at `392641f3476a05bd73951832e3ce45536775ae4c`. This extension retains its Apache-2.0 licence, language IDs and publisher/name `Nye.moth-highligher`. The original repository is unchanged. Version `0.0.0` is local package metadata, not an ObVer release. Don't publish it.

The semantic-off TOML fallback vendors [Taplo's TextMate grammar](https://github.com/tamasfe/taplo/blob/08f343be02ce1b20296470396a42f0fa47820449/editors/vscode/toml.tmLanguage.json) at `08f343be02ce1b20296470396a42f0fa47820449` under its MIT notice in `TOML-LICENSE`. It's renamed to `source.toml.moth` under the embedded-only `moth-toml` language, so it claims no `.toml` files.

References: [TextMate syntax highlighting](https://code.visualstudio.com/api/language-extensions/syntax-highlight-guide), [semantic highlighting](https://code.visualstudio.com/api/language-extensions/semantic-highlight-guide) and [extension manifest](https://code.visualstudio.com/api/references/extension-manifest).
