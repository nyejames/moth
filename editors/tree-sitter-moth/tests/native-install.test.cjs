const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");
const test = require("node:test");

const shared = path.resolve(__dirname, "..");
const repository = path.resolve(shared, "../..");

test("native install preserves distinct notices and rejects intact assets after a scanner change", (t) => {
    const scratch = fs.mkdtempSync(path.join(tmpdir(), "moth-native-install-"));
    t.after(() => fs.rmSync(scratch, { recursive: true, force: true }));
    const copy = (file) => fs.cpSync(path.join(repository, file), path.join(scratch, file), { recursive: true });
    copy("LICENSE");
    copy("editors/emacs/scripts/install.cjs");
    for (const directory of ["scripts", "ftdetect", "ftplugin", "lua", "plugin", "queries"]) {
        copy(`editors/neovim/${directory}`);
    }
    for (const file of [
        "scripts/build.cjs", "common/scanner.h", "grammars", "query-src", "licenses", "runtime/registry.json",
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

    fs.appendFileSync(path.join(scratch, "editors/tree-sitter-moth/common/scanner.h"), "\n/* Changed scanner dependency. */\n");
    for (const host of hosts) {
        const rejected = path.join(scratch, `${host}-rejected`);
        const stale = install(host, rejected);
        assert.ifError(stale.error);
        assert.equal(stale.status, 1, host);
        assert.match(stale.stderr, /Stale or incomplete shared parser assets for moth\..*build:native/, host);
        assert.equal(fs.existsSync(rejected), false, host);
    }
});
