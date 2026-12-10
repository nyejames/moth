const { spawnSync } = require("node:child_process");
const { createHash } = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const build = path.join(root, "build");
const cache = path.join(build, "cache");
const windows = process.platform === "win32";
const nativeSuffix = windows ? "dll" : process.platform === "darwin" ? "dylib" : "so";
const cli = path.join(root, "node_modules", "tree-sitter-cli", windows ? "tree-sitter.exe" : "tree-sitter");
const projectLicense = "../../LICENSE";
// The unmodified upstream LICENSE from Tree-sitter v0.25.10 (da6fe9beb4f7f67beb75914ca8e0d48ae48d6406).
const treeSitterNotice = "licenses/tree-sitter.txt";

// Zed uses projection helpers without reading the live package manifest.
function treeSitterCliVersion() {
    return require("../package.json").devDependencies["tree-sitter-cli"];
}

function nativeAssetInputs(registry, id, staging) {
    const entry = registry[id];
    const owner = registry[entry.source ?? id];
    const base = registry[entry.queryBase];
    const localBase = base && !registry[base.source ?? entry.queryBase].package;
    const files = new Map();
    const read = (file) => files.set(file, fs.readFileSync(path.join(root, file)));
    if (!owner.package) {
        const srcPath = path.join(entry.grammarPath, "src");
        const src = path.join(root, srcPath);
        const dependencies = fs.readdirSync(src, { recursive: true, withFileTypes: true })
            .filter(file => file.isFile() && /\.(?:c|h)$/.test(file.name))
            .map(file => path.relative(root, path.join(file.parentPath, file.name)));
        // The native CLI reads grammar.json to select the exported symbol. The
        // project descriptor names scanner dependencies outside the src directory.
        const descriptor = JSON.parse(fs.readFileSync(path.join(root, "tree-sitter.json"), "utf8"));
        const grammar = descriptor.grammars.find(grammar => grammar.path === entry.grammarPath);
        const sources = [path.join(srcPath, "grammar.json"), ...dependencies, ...(grammar["external-files"] ?? [])];
        for (const file of sources) {
            read(file);
            if (staging) {
                const destination = path.join(staging, file);
                fs.mkdirSync(path.dirname(destination), { recursive: true });
                fs.writeFileSync(destination, files.get(file));
            }
        }
        read(entry.queryPath);
    }
    if (localBase) read(base.queryPath);
    if (entry.queryExtension) read(entry.queryExtension);
    if (!owner.package || localBase || entry.queryExtension) read(projectLicense);
    read(treeSitterNotice);
    return files;
}

function nativeAssetStamp(registry, id, library, query, notice, inputs = nativeAssetInputs(registry, id)) {
    const entry = registry[id];
    const base = registry[entry.queryBase];
    // Checked archives already identify the complete guest source, including its dependencies.
    const identity = [treeSitterCliVersion(), id, entry, registry[entry.source], base, registry[base?.source]];
    const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
    const local = [...inputs.keys()].sort().map(file => [file.split(path.sep).join("/"), hash(inputs.get(file))]);
    const hashes = [library, query, notice].map(hash);
    return `${hash(JSON.stringify([identity, local, hashes]))}\n`;
}

// Verify the whole inventory before either installer can publish any files.
function readNativeAssets(registry) {
    require("./grammar.cjs").syncQueries();
    const hint = "Run npm --prefix editors/tree-sitter-moth run build:native first.";
    const assets = [];
    for (const [id, entry] of Object.entries(registry)) {
        if (!entry.symbol) continue;
        const filename = `tree-sitter-${id}.${nativeSuffix}`;
        const [libraryPath, queryPath, noticePath, stampPath] = [`native/${filename}`, `queries/${id}.scm`, `licenses/${id}.txt`, `native/${filename}.sha256`]
            .map(file => path.join(build, file));
        for (const file of [libraryPath, queryPath, noticePath, stampPath]) {
            if (!fs.statSync(file, { throwIfNoEntry: false })?.isFile()) {
                throw new Error(`Missing shared parser asset: ${file}. ${hint}`);
            }
        }
        const library = fs.readFileSync(libraryPath);
        const query = fs.readFileSync(queryPath);
        const notice = fs.readFileSync(noticePath);
        if (!library.length || !query.length || !notice.length ||
            nativeAssetStamp(registry, id, library, query, notice) !== fs.readFileSync(stampPath, "utf8")) {
            throw new Error(`Stale or incomplete shared parser assets for ${id}. ${hint}`);
        }
        assets.push({ id, entry, filename, suffix: nativeSuffix, library, query, notice });
    }
    return assets;
}

function run(command, args, options, hint) {
    const result = spawnSync(command, args, { stdio: "inherit", ...options });
    if (result.error) throw new Error(`${result.error.message}. ${hint}`);
    if (result.status !== 0) throw new Error(`${path.basename(command)} failed (${result.signal ?? result.status}). ${hint}`);
}

function darwinLinkEnv(env, filename) {
    const result = { ...env };
    // cc prefers a target- or host-specific CFLAGS over the generic setting.
    for (const key of ["CFLAGS", ...Object.keys(env).filter((key) => /^CFLAGS_|^(HOST|TARGET)_CFLAGS$/.test(key))]) {
        result[key] = `${env[key] ?? ""} -Wl,-install_name,@rpath/${filename}`.trimStart();
    }
    return result;
}

function verifyArchive(bytes, entry, archive) {
    const actual = `sha512-${createHash("sha512").update(bytes).digest("base64")}`;
    if (actual !== entry.integrity) {
        throw new Error(`Integrity mismatch for ${entry.package}@${entry.version}. If cached, remove ${archive} and rebuild.`);
    }
}

async function getArchive(entry, archiveCache) {
    const filename = `${entry.package.split("/").at(-1)}-${entry.version}.tgz`;
    const archive = path.join(archiveCache, filename);
    if (fs.existsSync(archive)) {
        verifyArchive(fs.readFileSync(archive), entry, archive);
        return archive;
    }
    const url = `https://registry.npmjs.org/${entry.package}/-/${filename}`;
    console.log(`Fetching checked source for ${entry.package}@${entry.version}`);
    let bytes;
    try {
        const response = await fetch(url, { signal: AbortSignal.timeout(60_000) });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        bytes = Buffer.from(await response.arrayBuffer());
    } catch (error) {
        throw new Error(`Could not download ${url}: ${error.message}. Connect to registry.npmjs.org or place the pinned archive at ${archive}.`);
    }
    verifyArchive(bytes, entry, archive);
    fs.mkdirSync(archiveCache, { recursive: true });
    const staging = fs.mkdtempSync(path.join(archiveCache, ".fetch-"));
    try {
        const staged = path.join(staging, filename);
        fs.writeFileSync(staged, bytes);
        fs.renameSync(staged, archive);
    } finally {
        fs.rmSync(staging, { recursive: true, force: true });
    }
    return archive;
}

function checkAbi(grammar, entry) {
    const source = path.join(grammar, "src", "parser.c");
    const file = fs.openSync(source, "r");
    let prefix;
    try {
        const buffer = Buffer.alloc(4096);
        prefix = buffer.toString("utf8", 0, fs.readSync(file, buffer));
    } finally {
        fs.closeSync(file);
    }
    const abi = Number(/^#define LANGUAGE_VERSION\s+(\d+)\b/m.exec(prefix)?.[1]);
    if (abi !== entry.abi) {
        throw new Error(`${source} has ${Number.isNaN(abi) ? "no declared ABI" : `ABI ${abi}`}; expected ABI ${entry.abi}.`);
    }
}

function sourceRoots(registry, localRoot, archiveCache, work) {
    const assets = new Map();
    return async function sourceRoot(id) {
        const owner = registry[id].source ?? id;
        const entry = registry[owner];
        if (!entry.package) return localRoot;
        if (assets.has(owner)) return assets.get(owner);
        const archive = await getArchive(entry, archiveCache);
        const directory = path.join(work, owner);
        fs.mkdirSync(directory);
        const packagePath = (file) => path.posix.join("package", file);
        const parsers = entry.companion ? [entry, registry[entry.companion]] : [entry];
        const files = ["LICENSE", ...parsers.flatMap((parser) => [
            path.posix.join(parser.grammarPath, "src"), parser.queryPath, ...(parser.sourceFiles ?? []),
        ])];
        // Extract only checked sources, queries and notices, never Node bindings or prebuilds.
        run("tar", ["-xzf", archive, "-C", directory, ...files.map(packagePath)], {}, "Install tar with gzip support and put it on PATH.");
        const packageRoot = path.join(directory, "package");
        assets.set(owner, packageRoot);
        return packageRoot;
    };
}

async function assembleQuery(registry, id, readQuery) {
    const entry = registry[id];
    const query = [await readQuery(entry.queryPath, id)];
    if (entry.queryBase) query.push(await readQuery(registry[entry.queryBase].queryPath, entry.queryBase));
    // Extensions come from the first-party snapshot, not a parser package.
    if (entry.queryExtension) query.push(await readQuery(entry.queryExtension));
    return query.join("\n");
}

function mapQueryCaptures(source, mapRole) {
    // Query comments end at LF and a string escape can consume an LF.
    return source.replace(/;[^\n]*|"(?:[^"\\]|\\[\s\S])*"|@([\w.-]+)/g, (token, role) => {
        const mapped = role === undefined ? undefined : mapRole(role);
        return mapped === undefined ? token : `@${mapped}`;
    });
}

async function buildAssets(mode, ids, registry, work) {
    const sourceRoot = sourceRoots(registry, root, cache, work);

    const suffix = mode === "wasm" ? "wasm" : nativeSuffix;
    // Don't use installed parsers, user configuration or the global rebuild locks.
    const parserDirectory = path.join(work, "parser-directories");
    fs.mkdirSync(parserDirectory);
    fs.writeFileSync(path.join(work, "config.json"), JSON.stringify({ "parser-directories": [parserDirectory] }));
    const cacheHome = windows ? "LOCALAPPDATA" : "XDG_CACHE_HOME";
    const env = { ...process.env, TREE_SITTER_DIR: work, TREE_SITTER_LIBDIR: work, [cacheHome]: work };
    const hint = mode === "wasm"
        ? "Install and activate the documented Emscripten SDK; ensure emcc and its toolchain are usable from this shell."
        : "Install a native C compiler (on macOS, xcode-select --install; on Windows, MSVC Build Tools; on Linux, GCC or Clang) or set CC to an available compiler.";

    for (const id of ids) {
        const entry = registry[id];
        console.log(`${id}: build ${mode} (ABI ${entry.abi})`);
        const source = await sourceRoot(id);
        const local = source === root;
        // Compile the same bytes recorded in the stamp, even if the checkout
        // changes during the build. Guest inputs are already staged from verified tarballs.
        const staging = mode === "native" && local ? path.join(work, "local", id) : undefined;
        const inputs = mode === "native" ? nativeAssetInputs(registry, id, staging) : undefined;
        const readAsset = (directory, file) => directory === root && inputs
            ? inputs.get(file).toString("utf8")
            : fs.readFileSync(path.join(directory, file), "utf8");
        const grammar = path.join(staging ?? source, entry.grammarPath);
        checkAbi(grammar, entry);
        if (mode === "wasm" && !local && !fs.existsSync(path.join(source, "tree-sitter.json"))) {
            // The pinned CLI needs a project descriptor, but the explicit path selects the grammar.
            const owner = registry[entry.source ?? id];
            fs.writeFileSync(path.join(source, "tree-sitter.json"), JSON.stringify({
                grammars: [],
                metadata: { version: owner.version },
            }));
        }
        const queryText = await assembleQuery(registry, id, async (file, parser) =>
            readAsset(parser ? await sourceRoot(parser) : root, file));
        const notices = new Set([readAsset(source, local ? projectLicense : "LICENSE")]);
        if (entry.queryBase) {
            const base = await sourceRoot(entry.queryBase);
            notices.add(readAsset(base, base === root ? projectLicense : "LICENSE"));
        }
        if (entry.queryExtension) {
            notices.add(readAsset(root, projectLicense));
        }
        if (local || fs.existsSync(path.join(grammar, "src/tree_sitter/parser.h"))) {
            notices.add(readAsset(root, treeSitterNotice));
        }

        const filename = `tree-sitter-${id}.${suffix}`;
        const output = path.join(work, filename);
        const queryName = `${id}.scm`;
        const notice = `${id}.txt`;
        const noticeText = [...notices].join("\n");
        fs.writeFileSync(path.join(work, queryName), queryText);
        fs.writeFileSync(path.join(work, notice), noticeText);
        // Otherwise ld uses the random staging path as the dylib's install name.
        const compilerEnv = suffix === "dylib" ? darwinLinkEnv(env, filename) : env;
        run(cli, ["build", ...(mode === "wasm" ? ["--wasm"] : []), "--output", output, grammar], { cwd: root, env: compilerEnv }, hint);
        const stamp = `${filename}.sha256`;
        if (mode === "native") {
            fs.writeFileSync(path.join(work, stamp), nativeAssetStamp(registry, id, fs.readFileSync(output), queryText, noticeText, inputs));
        }
        fs.renameSync(output, path.join(build, mode, filename));
        fs.renameSync(path.join(work, queryName), path.join(build, "queries", queryName));
        fs.renameSync(path.join(work, notice), path.join(build, "licenses", notice));
        // Publish the stamp last. An interrupted replacement is not an installable set.
        if (mode === "native") fs.renameSync(path.join(work, stamp), path.join(build, mode, stamp));
    }
}

async function main() {
    const registry = require("../runtime/registry.json");
    const cliVersion = treeSitterCliVersion();
    const npmSetup = `Run npm ci in editors/tree-sitter-moth with the tree-sitter-cli@${cliVersion} install script enabled.`;
    const [mode, ...requested] = process.argv.slice(2);
    if (mode !== "native" && mode !== "wasm") {
        throw new Error("Usage: node scripts/build.cjs native|wasm [parser-id ...]");
    }
    const available = Object.keys(registry).filter((id) => registry[id].symbol);
    for (const id of requested) {
        if (!available.includes(id)) throw new Error(`Unknown parser ID ${JSON.stringify(id)}. Choose from: ${available.join(", ")}.`);
    }
    const ids = requested.length ? [...new Set(requested.flatMap((id) => {
        const companion = registry[id].companion;
        return companion ? [id, companion] : [id];
    }))] : available;

    require("./grammar.cjs").syncQueries();

    const version = spawnSync(cli, ["--version"], { encoding: "utf8" });
    if (version.status !== 0 || version.stdout?.split(/\s+/)[1] !== cliVersion) {
        throw new Error(`Tree-sitter CLI ${cliVersion} is missing or unusable. ${npmSetup}`);
    }
    if (mode === "wasm") {
        const emcc = windows ? "emcc.bat" : "emcc";
        const found = process.env.PATH?.split(path.delimiter).some((dir) => {
            try {
                fs.accessSync(path.join(dir, emcc), fs.constants.X_OK);
                return true;
            } catch {
                return false;
            }
        });
        if (!found) throw new Error(`${emcc} is not on PATH. Install and activate the documented Emscripten SDK before running build:wasm.`);
    }
    for (const dir of [mode, "cache", "queries", "licenses"]) {
        fs.mkdirSync(path.join(build, dir), { recursive: true });
    }
    const work = fs.mkdtempSync(path.join(build, ".stage-"));
    try {
        await buildAssets(mode, ids, registry, work);
    } finally {
        fs.rmSync(work, { recursive: true, force: true });
    }
}

module.exports = { assembleQuery, mapQueryCaptures, sourceRoots, checkAbi, nativeAssetStamp, readNativeAssets, treeSitterNotice };

if (require.main === module) {
    main().catch((error) => {
        console.error(error.message);
        process.exitCode = 1;
    });
}
