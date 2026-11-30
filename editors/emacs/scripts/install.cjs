const fs = require("node:fs");
const path = require("node:path");
const { nativeAssetStamp } = require("../../tree-sitter-moth/scripts/build.cjs");

const shared = path.resolve(__dirname, "../../tree-sitter-moth");
const build = path.join(shared, "build");
const registryBytes = fs.readFileSync(path.join(shared, "runtime/registry.json"));
const registry = JSON.parse(registryBytes);
const suffix = { darwin: "dylib", win32: "dll" }[process.platform] ?? "so";
const buildHint = "Run npm --prefix editors/tree-sitter-moth run build:native first.";

function requireAbsent(destination) {
    // lstat also rejects dangling symlinks.
    if (fs.lstatSync(destination, { throwIfNoEntry: false })) {
        throw new Error(`Destination already exists: ${destination}`);
    }
}

function install(destination) {
    requireAbsent(destination);
    const assets = new Map();
    for (const [id, { symbol }] of Object.entries(registry)) {
        if (!symbol) continue;
        const files = [`native/tree-sitter-${id}.${suffix}`, `queries/${id}.scm`, `licenses/${id}.txt`];
        const stamp = `${files[0]}.sha256`;
        for (const file of [...files, stamp]) {
            if (!fs.statSync(path.join(build, file), { throwIfNoEntry: false })?.isFile()) {
                throw new Error(`Missing shared parser asset: ${path.join(build, file)}. ${buildHint}`);
            }
        }
        const [library, query, notice] = files.map(file => fs.readFileSync(path.join(build, file)));
        if (!library.length || !query.length || !notice.length ||
            nativeAssetStamp(registry, id, library, query, notice) !== fs.readFileSync(path.join(build, stamp), "utf8")) {
            throw new Error(`Stale or incomplete shared parser assets for ${id}. ${buildHint}`);
        }
        assets.set(files[0], library);
        assets.set(files[1], query);
        assets.set(files[2], notice);
    }

    // The Moth source and listing keys are two Emacs languages backed by one file.
    // Publish only a complete projection. Stage beside the destination so
    // the final rename doesn't cross filesystems.
    const staging = fs.mkdtempSync(path.join(path.dirname(destination), ".moth-ts-"));
    try {
        for (const dir of ["native", "queries", "licenses"]) fs.mkdirSync(path.join(staging, dir));
        for (const [file, bytes] of assets) fs.writeFileSync(path.join(staging, file), bytes);
        fs.writeFileSync(path.join(staging, "registry.json"), registryBytes);
        requireAbsent(destination);
        fs.renameSync(staging, destination);
    } finally {
        fs.rmSync(staging, { recursive: true, force: true });
    }
}

try {
    const args = process.argv.slice(2);
    if (args.length !== 1 || !path.isAbsolute(args[0])) {
        throw new Error("Usage: node editors/emacs/scripts/install.cjs <new-absolute-asset-directory>");
    }
    install(path.resolve(args[0]));
} catch (error) {
    console.error(`Moth Emacs install: ${error.message}`);
    process.exitCode = 1;
}
