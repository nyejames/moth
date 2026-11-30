const fs = require("node:fs");
const path = require("node:path");
const registry = require("../../tree-sitter-moth/runtime/registry.json");
const { nativeAssetStamp } = require("../../tree-sitter-moth/scripts/build.cjs");
const { guestKey, highlights, injections } = require("./queries.cjs");

const plugin = path.resolve(__dirname, "..");
const shared = path.join(plugin, "..", "tree-sitter-moth");
const roots = { moth: "moth", mtf: "moth_template", mon: "mon" };
const suffix = { darwin: "dylib", win32: "dll" }[process.platform] ?? "so";
const buildHint = "Run npm --prefix editors/tree-sitter-moth run build:native first.";

function install(destination) {
    const parsers = [];
    const assets = [];
    for (const [id, { symbol, abi }] of Object.entries(registry)) {
        if (!symbol) continue;
        const libraryPath = path.join(shared, "build/native", `tree-sitter-${id}.${suffix}`);
        const queryPath = path.join(shared, "build/queries", `${id}.scm`);
        const noticePath = path.join(shared, "build/licenses", `${id}.txt`);
        const stampPath = `${libraryPath}.sha256`;
        for (const file of [libraryPath, queryPath, noticePath, stampPath]) {
            if (!fs.statSync(file, { throwIfNoEntry: false })?.isFile()) {
                throw new Error(`Missing shared parser asset: ${file}. ${buildHint}`);
            }
        }
        const [library, query, notice] = [libraryPath, queryPath, noticePath].map(file => fs.readFileSync(file));
        if (!library.length || !query.length || !notice.length ||
            nativeAssetStamp(registry, id, library, query, notice) !== fs.readFileSync(stampPath, "utf8")) {
            throw new Error(`Stale or incomplete shared parser assets for ${id}. ${buildHint}`);
        }
        const lang = roots[id] ?? guestKey(id);
        const filename = `${lang}.${suffix}`;
        // The Moth listing key loads the same file and symbol but has its own queries.
        const languages = id === "moth" ? [lang, guestKey(id)] : [lang];
        const portable = highlights(id, query.toString("utf8"));
        for (const key of languages) parsers.push({ lang: key, symbol, abi, path: filename });
        assets.push({ id, library, filename, notice, languages, portable });
    }
    const rootQueries = new Map(["moth", "mtf"].map(id => [roots[id], injections(id, registry)]));
    const templateHighlights = fs.readFileSync(path.join(plugin, "queries/template-highlights.scm"), "utf8");

    // Do not merge into an existing runtime or replace any of its files.
    fs.mkdirSync(destination);
    try {
        for (const dir of ["ftdetect", "ftplugin", "lua", "plugin"]) {
            fs.cpSync(path.join(plugin, dir), path.join(destination, dir), { recursive: true });
        }
        if (fs.existsSync(path.join(plugin, "plugin"))) {
            fs.cpSync(path.join(plugin, "plugin"), path.join(destination, "plugin"), { recursive: true });
        }
        for (const dir of ["parser", "licenses", "queries"]) fs.mkdirSync(path.join(destination, dir));
        for (const { id, library, filename, notice, languages, portable } of assets) {
            fs.writeFileSync(path.join(destination, "licenses", `${id}.txt`), notice);
            fs.writeFileSync(path.join(destination, "parser", filename), library);
            for (const lang of languages) {
                const authored = path.join(plugin, "queries", lang);
                const runtime = path.join(destination, "queries", lang);
                fs.mkdirSync(runtime);
                if (fs.existsSync(authored)) fs.cpSync(authored, runtime, { recursive: true });
                const injectionsFile = path.join(runtime, "injections.scm");
                // An empty base query also prevents stock secondary injections under private keys.
                if (!fs.existsSync(injectionsFile)) fs.writeFileSync(injectionsFile, rootQueries.get(lang) ?? "");
                const highlightsText = rootQueries.has(lang) ? `${portable}\n${templateHighlights}` : portable;
                fs.writeFileSync(path.join(runtime, "highlights.scm"), highlightsText);
            }
        }
        fs.writeFileSync(path.join(destination, "lua/moth/parsers.json"), `${JSON.stringify(parsers, null, 2)}\n`);
    } catch (error) {
        fs.rmSync(destination, { recursive: true, force: true });
        throw error;
    }
}

try {
    const args = process.argv.slice(2);
    if (args.length !== 1 || !path.isAbsolute(args[0])) {
        throw new Error("Usage: node editors/neovim/scripts/install.cjs <new-absolute-runtime>");
    }
    install(args[0]);
} catch (error) {
    console.error(`Moth Neovim install: ${error.message}`);
    process.exitCode = 1;
}
