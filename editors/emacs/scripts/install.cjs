const fs = require("node:fs");
const path = require("node:path");
const { readNativeAssets } = require("../../tree-sitter-moth/scripts/build.cjs");

const shared = path.resolve(__dirname, "../../tree-sitter-moth");
const registryBytes = fs.readFileSync(path.join(shared, "runtime/registry.json"));
const registry = JSON.parse(registryBytes);

function requireAbsent(destination) {
    // lstat also rejects dangling symlinks.
    if (fs.lstatSync(destination, { throwIfNoEntry: false })) {
        throw new Error(`Destination already exists: ${destination}`);
    }
}

function install(destination) {
    requireAbsent(destination);
    const assets = readNativeAssets(registry);

    // The Moth source and listing keys are two Emacs languages backed by one file.
    // Publish only a complete projection. Stage beside the destination so
    // the final rename doesn't cross filesystems.
    const staging = fs.mkdtempSync(path.join(path.dirname(destination), ".moth-ts-"));
    try {
        for (const dir of ["native", "queries", "licenses"]) fs.mkdirSync(path.join(staging, dir));
        for (const { id, filename, library, query, notice } of assets) {
            fs.writeFileSync(path.join(staging, "native", filename), library);
            fs.writeFileSync(path.join(staging, "queries", `${id}.scm`), query);
            fs.writeFileSync(path.join(staging, "licenses", `${id}.txt`), notice);
        }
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
