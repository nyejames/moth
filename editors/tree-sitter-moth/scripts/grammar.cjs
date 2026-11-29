// Run Tree-sitter from each grammar root so generated sources and corpus stay local.
const { spawnSync } = require("node:child_process");
const { existsSync, mkdtempSync, rmSync } = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");

const action = process.argv[2];
if (!["generate", "test"].includes(action)) {
    console.error("Usage: node scripts/grammar.cjs generate|test");
    process.exit(2);
}

const root = path.resolve(__dirname, "..");
const cli = path.join(root, "node_modules", "tree-sitter-cli", "tree-sitter" + (process.platform === "win32" ? ".exe" : ""));

// The per-grammar fallback does not track the shared scanner header in its cache.
// Isolate the CLI's separate rebuild locks too, or it can skip a fresh build.
const testLibDir = action === "test" ? mkdtempSync(path.join(tmpdir(), "moth-tree-sitter-")) : null;
const cacheHome = process.platform === "win32" ? "LOCALAPPDATA" : "XDG_CACHE_HOME";
const env = testLibDir ? { ...process.env, TREE_SITTER_LIBDIR: testLibDir, [cacheHome]: testLibDir } : undefined;
const args = action === "generate" ? ["generate", "--abi", "14"] : ["test"];
try {
    for (const language of ["moth", "mtf", "mon"]) {
        console.log(language + ": " + action);
        const result = spawnSync(cli, args, {
            cwd: path.join(root, "grammars", language),
            env,
            stdio: "inherit",
        });
        if (result.error) {
            if (result.error.code === "ENOENT" && !existsSync(cli)) {
                console.error("Tree-sitter CLI executable is missing. Run npm ci in editors/tree-sitter-moth with the approved tree-sitter-cli install script enabled.");
            } else {
                console.error(result.error.message);
            }
            process.exitCode = 1;
            break;
        }
        if (result.status !== 0) {
            process.exitCode = result.status ?? 1;
            break;
        }
    }
} finally {
    if (testLibDir) rmSync(testLibDir, { recursive: true, force: true });
}
