const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const version = "1.148.0";
const commit = "661626d0e72f97806550790a98fb87116c9db825";
const readJson = filename => JSON.parse(fs.readFileSync(filename, "utf8"));

function codeInstallation() {
    const cli = process.env.VSCODE_BIN;
    const command = process.platform === "win32" ? "code.cmd" : "code";
    const onPath = (process.env.PATH ?? "").split(path.delimiter).map(dir => path.join(dir, cli ?? command));
    const candidates = cli && path.basename(cli) !== cli ? [cli] : [
        ...(!cli && process.platform === "darwin"
            ? ["/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"] : []),
        ...onPath,
    ];
    for (const candidate of candidates) {
        if (!fs.existsSync(candidate)) continue;
        const bin = fs.realpathSync(candidate);
        const installation = path.dirname(path.dirname(bin));
        for (const app of [installation, path.join(installation, "resources/app")]) {
            const extensions = path.join(app, "extensions");
            if (!fs.existsSync(path.join(app, "product.json")) || !fs.existsSync(extensions)) continue;
            const actualVersion = readJson(path.join(app, "package.json")).version;
            const actualCommit = readJson(path.join(app, "product.json")).commit;
            assert.equal(`${actualVersion}/${actualCommit}`, `${version}/${commit}`, `VS Code at ${app}`);
            return { bin, extensions };
        }
    }
    assert.fail(`Set VSCODE_BIN to the stock VS Code ${version} CLI in its installation.`);
}

module.exports = { codeInstallation, version, commit };
