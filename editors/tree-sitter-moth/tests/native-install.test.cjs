const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");
const test = require("node:test");

const shared = path.resolve(__dirname, "..");
const repository = path.resolve(shared, "../..");

test("native installers preserve distinct notices and reject invalid assets before publishing", (t) => {
    const scratch = fs.mkdtempSync(path.join(tmpdir(), "moth-native-install-"));
    t.after(() => fs.rmSync(scratch, { recursive: true, force: true }));
    const copy = (file) => fs.cpSync(path.join(repository, file), path.join(scratch, file), { recursive: true });
    copy("LICENSE");
    copy("editors/emacs/scripts/install.cjs");
    for (const directory of ["scripts", "ftdetect", "ftplugin", "lua", "plugin", "queries"]) {
        copy(`editors/neovim/${directory}`);
    }
    for (const file of [
        "scripts/build.cjs", "scripts/grammar.cjs", "common/scanner.h", "grammars", "query-src", "licenses", "runtime/registry.json",
        "tree-sitter.json", "package.json", "build/native", "build/queries", "build/licenses",
    ]) {
        copy(`editors/tree-sitter-moth/${file}`);
    }

    const install = (host, destination) => spawnSync(process.execPath, [
        path.join(scratch, `editors/${host}/scripts/install.cjs`), destination,
    ], { encoding: "utf8" });
    const apache = fs.readFileSync(path.join(repository, "LICENSE"), "utf8");
    const treeSitter = fs.readFileSync(path.join(shared, "licenses/tree-sitter.txt"), "utf8");
    const hosts = ["emacs", "neovim"];
    for (const host of hosts) {
        const assets = path.join(scratch, host);
        const first = install(host, assets);
        assert.ifError(first.error);
        assert.equal(first.status, 0, first.stderr);
        const notice = (id) => fs.readFileSync(path.join(assets, "licenses", `${id}.txt`), "utf8");
        assert.equal(notice("moth-markdown"), `${apache}\n${treeSitter}`, host);
        const html = notice("html");
        assert.match(html, /^The MIT License \(MIT\)\n\nCopyright \(c\) 2014 Max Brunsfeld\n/, host);
        assert.ok(html.endsWith(`\n${apache}\n${treeSitter}`), host);
    }

    const rebuild = /Run npm --prefix editors\/tree-sitter-moth run build:native first\./;
    const rejectInstall = (scenario, message, remedy = rebuild) => {
        for (const host of hosts) {
            const destination = path.join(scratch, `${host}-${scenario}`);
            const result = install(host, destination);
            const context = `${host}: ${scenario}`;
            assert.ifError(result.error);
            assert.equal(result.status, 1, `${context}\n${result.stderr}`);
            assert.match(result.stderr, message, context);
            assert.match(result.stderr, remedy, context);
            assert.equal(fs.existsSync(destination), false, context);
        }
    };

    const scratchShared = path.join(scratch, "editors/tree-sitter-moth");
    const build = path.join(scratchShared, "build");
    const fragmentPath = path.join(scratchShared, "query-src/moth-highlights.scm");
    const fragment = fs.readFileSync(fragmentPath);
    const packagedQuery = path.join(build, "queries/moth.scm");
    const packagedBytes = fs.readFileSync(packagedQuery);
    const staleQuery = /grammars[/\\]moth[/\\]queries[/\\]highlights\.scm is missing or out of date\./;
    const regenerate = /Run npm run generate in editors\/tree-sitter-moth\./;
    fs.appendFileSync(fragmentPath, "\n; Changed authored highlights.\n");
    rejectInstall("stale-query-source", staleQuery, regenerate);
    for (const mode of ["native", "wasm"]) {
        const result = spawnSync(process.execPath, [path.join(scratchShared, "scripts/build.cjs"), mode], { encoding: "utf8" });
        assert.ifError(result.error);
        assert.equal(result.status, 1, `${mode}\n${result.stderr}`);
        assert.match(result.stderr, staleQuery, mode);
        assert.match(result.stderr, regenerate, mode);
    }
    assert.deepEqual(fs.readFileSync(packagedQuery), packagedBytes);
    fs.writeFileSync(fragmentPath, fragment);

    const noticePath = path.join(build, "licenses/sql.txt");
    const queryPath = path.join(build, "queries/sql.scm");
    const notice = fs.readFileSync(noticePath);
    const query = fs.readFileSync(queryPath);
    const invalidSql = /Stale or incomplete shared parser assets for sql\./;

    fs.unlinkSync(noticePath);
    rejectInstall("missing-notice", /Missing shared parser asset: .*sql\.txt\./);
    fs.writeFileSync(noticePath, notice);

    fs.appendFileSync(queryPath, "\n; Corrupted query.\n");
    rejectInstall("corrupt-query", invalidSql);
    fs.writeFileSync(queryPath, query);

    const { nativeAssetStamp, readNativeAssets } = require(path.join(scratchShared, "scripts/build.cjs"));
    const registry = require(path.join(scratchShared, "runtime/registry.json"));
    const { filename, library } = readNativeAssets(registry).find(asset => asset.id === "sql");
    const libraryPath = path.join(build, "native", filename);
    const stampPath = `${libraryPath}.sha256`;
    const stamp = fs.readFileSync(stampPath);
    const empty = Buffer.alloc(0);

    fs.unlinkSync(libraryPath);
    rejectInstall("missing-library", new RegExp(`Missing shared parser asset: .*${RegExp.escape(filename)}\\.`));
    fs.writeFileSync(libraryPath, library);

    // Matching stamps isolate the non-empty library and notice requirements.
    fs.writeFileSync(libraryPath, empty);
    fs.writeFileSync(stampPath, nativeAssetStamp(registry, "sql", empty, query, notice));
    rejectInstall("empty-library", invalidSql);
    fs.writeFileSync(libraryPath, library);

    fs.writeFileSync(noticePath, empty);
    fs.writeFileSync(stampPath, nativeAssetStamp(registry, "sql", library, query, empty));
    rejectInstall("empty-notice", invalidSql);
    fs.writeFileSync(noticePath, notice);
    fs.writeFileSync(stampPath, stamp);

    fs.appendFileSync(path.join(scratchShared, "common/scanner.h"), "\n/* Changed scanner dependency. */\n");
    rejectInstall("stale-scanner", /Stale or incomplete shared parser assets for moth\./);
});
