const { execFileSync } = require("node:child_process");
const { copyFileSync, mkdirSync, rmSync } = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const shared = path.join(root, "..", "tree-sitter-moth");
const registry = require("../../tree-sitter-moth/runtime/registry.json");
const dist = path.join(root, "dist");

execFileSync(process.execPath, ["scripts/build.cjs", "wasm"], { cwd: shared, stdio: "inherit" });
rmSync(dist, { recursive: true, force: true });
const runtime = path.join(dist, "runtime");
mkdirSync(runtime, { recursive: true });
for (const file of ["registry.json", "guests.cjs"]) {
    copyFileSync(path.join(shared, "runtime", file), path.join(runtime, file));
}
for (const [dir, fileName] of [
    ["wasm", id => `tree-sitter-${id}.wasm`],
    ["queries", id => `${id}.scm`],
    ["licenses", id => `${id}.txt`],
]) {
    const destination = path.join(dist, "assets", dir);
    mkdirSync(destination, { recursive: true });
    for (const [id, language] of Object.entries(registry)) {
        if (!language.symbol) continue;
        const file = fileName(id);
        copyFileSync(path.join(shared, "build", dir, file), path.join(destination, file));
    }
}
