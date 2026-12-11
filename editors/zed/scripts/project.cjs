const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const { devNull } = require("node:os");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

const repositoryRoot = fs.realpathSync(path.resolve(__dirname, "../../.."));
const sharedPath = "editors/tree-sitter-moth";
const zedPath = "editors/zed";
const roots = new Set(["moth", "mtf", "mon"]);
const gitEnv = {
    ...Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_"))),
    GIT_CONFIG_GLOBAL: devNull,
    GIT_ATTR_NOSYSTEM: "1",
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_NO_REPLACE_OBJECTS: "1",
};
const gitAttributes = ["-c", `core.attributesFile=${devNull}`];

function run(command, args, cwd, env) {
    const result = spawnSync(command, args, { cwd, env, encoding: "utf8" });
    if (result.error) throw result.error;
    if (result.status !== 0) {
        throw new Error(`${command} ${args[0]} failed: ${result.stderr.trim() || result.signal || result.status}`);
    }
    return result.stdout.replace(/\r?\n$/, "");
}

function checkProjectionTools(commit) {
    // These are the local modules that run against the archived inputs.
    for (const file of [`${zedPath}/scripts/project.cjs`, `${zedPath}/scripts/queries.cjs`, `${sharedPath}/scripts/build.cjs`]) {
        const mismatch = `Projection tool ${file} does not match ${commit}. Commit the tool change or select a matching revision.`;
        let expected;
        try {
            expected = run("git", ["rev-parse", "--verify", "--quiet", `${commit}:${file}`], repositoryRoot, gitEnv);
        } catch (error) {
            throw new Error(mismatch, { cause: error });
        }
        const liveFile = path.join(repositoryRoot, file);
        if (!fs.existsSync(liveFile) || fs.realpathSync(liveFile) !== liveFile ||
            run("git", ["hash-object", "--no-filters", "--", file], repositoryRoot, gitEnv) !== expected) {
            throw new Error(mismatch);
        }
    }
}

function copyAsset(source, destination) {
    fs.mkdirSync(path.dirname(destination), { recursive: true });
    fs.copyFileSync(source, destination);
}

function commitProjection(directory, sourceCommit) {
    run("git", ["init", "--quiet", "--object-format=sha1", "--initial-branch=main", "--template="], directory, gitEnv);
    run("git", [...gitAttributes, "-c", "core.autocrlf=false", "-c", "core.fileMode=false", "add", "--force", "--", "."], directory, gitEnv);
    const tree = run("git", ["write-tree"], directory, gitEnv);
    const revision = run("git", ["commit-tree", tree, "-m", `Project editor grammar sources from ${sourceCommit}`], directory, {
        ...gitEnv,
        GIT_AUTHOR_NAME: "Moth editor tools",
        GIT_AUTHOR_EMAIL: "editor-tools@moth.invalid",
        GIT_AUTHOR_DATE: "2000-01-01T00:00:00Z",
        GIT_COMMITTER_NAME: "Moth editor tools",
        GIT_COMMITTER_EMAIL: "editor-tools@moth.invalid",
        GIT_COMMITTER_DATE: "2000-01-01T00:00:00Z",
    });
    run("git", ["update-ref", "HEAD", revision], directory, gitEnv);
    return revision;
}

async function projectParsers(registry, grammarPath, archiveCache, work, grammarRepo, extensionPath, build, projectHighlightRoles) {
    const { assembleQuery, sourceRoots, checkAbi } = build;
    const sourceRoot = sourceRoots(registry, grammarPath, archiveCache, work);
    const registrations = [];
    for (const [id, entry] of Object.entries(registry)) {
        if (!entry.symbol) continue;
        const owner = entry.source ?? id;
        const external = Boolean(registry[owner].package);
        const packagePath = external ? `guests/${owner}` : "";
        const parserPath = path.posix.join(packagePath, entry.grammarPath);
        const source = await sourceRoot(id);
        const parserSource = path.join(source, entry.grammarPath);
        const destination = path.join(grammarRepo, parserPath, "src");
        checkAbi(parserSource, entry);
        fs.cpSync(path.join(parserSource, "src"), destination, {
            recursive: true,
            filter: (file) => fs.statSync(file).isDirectory() || /\.(?:c|h)$/.test(file),
        });
        copyAsset(path.join(source, entry.queryPath), path.join(grammarRepo, packagePath, entry.queryPath));

        // Zed rejects a Wasm registration that uses a stock native parser's name.
        // Change only the exported function name to preserve the pinned parser and scanner.
        const grammar = external ? `moth_guest_${entry.symbol}` : entry.symbol;
        if (external) {
            const parser = path.join(destination, "parser.c");
            fs.renameSync(parser, path.join(destination, "parser.generated.inc"));
            fs.writeFileSync(parser, `#define tree_sitter_${entry.symbol} tree_sitter_${grammar}\n#include "parser.generated.inc"\n`);
            if (owner === id) {
                const license = path.join(source, "LICENSE");
                copyAsset(license, path.join(grammarRepo, packagePath, "LICENSE"));
                // The extension also distributes the external highlight queries.
                copyAsset(license, path.join(extensionPath, "licenses", `${owner}.txt`));
                for (const file of entry.sourceFiles ?? []) {
                    copyAsset(path.join(source, file), path.join(grammarRepo, packagePath, file));
                }
            }
        }
        registrations.push({ grammar, parserPath });

        // A Moth listing shares the parser with the root but does not recurse into its injection rules.
        if (!roots.has(id) || id === "moth") {
            const language = path.join(extensionPath, "languages", `guest-${id}`);
            fs.mkdirSync(language);
            fs.writeFileSync(path.join(language, "config.toml"),
                `name = "Moth Guest ${id}"\ngrammar = "${grammar}"\nhidden = true\n`);
            if (external) {
                const query = await assembleQuery(registry, id, async (file, parser) =>
                    fs.readFileSync(path.join(parser ? await sourceRoot(parser) : grammarPath, file), "utf8"));
                fs.writeFileSync(path.join(language, "highlights.scm"), projectHighlightRoles(query));
            }
        }
    }
    return registrations;
}

async function main() {
    const [commit, output, ...rest] = process.argv.slice(2);
    if (!/^[a-f0-9]{40}$/.test(commit ?? "") || !output || !path.isAbsolute(output) || rest.length) {
        throw new Error("Usage: node editors/zed/scripts/project.cjs <full-grammar-commit> <new-absolute-output-dir>");
    }
    if (run("git", ["cat-file", "-t", commit], repositoryRoot, gitEnv) !== "commit") {
        throw new Error(`${commit} is not a commit in this repository.`);
    }
    checkProjectionTools(commit);
    const build = require("../../tree-sitter-moth/scripts/build.cjs");
    const { treeSitterNotice } = build;
    const { materializeQueries, projectHighlightRoles } = require("./queries.cjs");

    const objects = run("git", ["rev-parse", "--path-format=absolute", "--git-path", "objects"], repositoryRoot, gitEnv);

    fs.mkdirSync(output);
    try {
        const work = fs.mkdtempSync(path.join(output, ".stage-"));
        const snapshot = path.join(work, "snapshot");
        const grammarPath = path.join(snapshot, sharedPath);
        const zedSource = path.join(snapshot, zedPath);
        const archive = path.join(work, "source.tar");
        // Local info/attributes can change git archive even without global attributes.
        const archiveRepo = path.join(work, "archive.git");
        run("git", ["init", "--quiet", "--bare", "--object-format=sha1", "--template=", archiveRepo], work, gitEnv);
        fs.writeFileSync(path.join(archiveRepo, "objects/info/alternates"), `${objects}\n`);
        fs.mkdirSync(snapshot);
        const extract = files => {
            run("git", [...gitAttributes, "--literal-pathspecs", "archive", "--format=tar", "--output", archive, commit, "--", ...files], archiveRepo, gitEnv);
            run("tar", ["-xf", archive, "-C", snapshot]);
        };
        extract(["LICENSE",
            ...["grammars", "tree-sitter.json", "query-src", "runtime/registry.json", treeSitterNotice].map(file => `${sharedPath}/${file}`),
            `${zedPath}/extension.toml`, `${zedPath}/languages`, `${zedPath}/queries`,
        ]);
        const descriptorPath = `${sharedPath}/tree-sitter.json`;
        const descriptor = JSON.parse(fs.readFileSync(path.join(snapshot, descriptorPath), "utf8"));
        // The descriptor names scanner files outside each src directory. Keep them inside the package.
        const externalFiles = new Set(descriptor.grammars.flatMap(grammar => grammar["external-files"] ?? []));
        for (const file of externalFiles) {
            if (typeof file !== "string" || file.includes("\\") || path.posix.isAbsolute(file) ||
                path.posix.normalize(file) !== file || file === ".." || file.startsWith("../")) {
                throw new Error(`${descriptorPath} at ${commit}: invalid scanner dependency path ${JSON.stringify(file)}.`);
            }
        }
        if (externalFiles.size) extract([...externalFiles].map(file => `${sharedPath}/${file}`));
        for (const file of externalFiles) {
            if (!fs.lstatSync(path.join(grammarPath, file), { throwIfNoEntry: false })?.isFile()) {
                throw new Error(`${descriptorPath} at ${commit}: scanner dependency ${file} is not a regular file.`);
            }
        }

        const grammarRepo = path.join(output, "grammars");
        const extensionPath = path.join(output, "extension");
        fs.mkdirSync(grammarRepo);
        fs.mkdirSync(extensionPath);
        for (const file of [...externalFiles, "runtime/registry.json", treeSitterNotice]) {
            copyAsset(path.join(grammarPath, file), path.join(grammarRepo, file));
        }
        fs.cpSync(path.join(grammarPath, "query-src"), path.join(grammarRepo, "query-src"), { recursive: true });
        for (const destination of [grammarRepo, extensionPath]) {
            copyAsset(path.join(snapshot, "LICENSE"), path.join(destination, "LICENSE"));
        }
        fs.cpSync(path.join(zedSource, "languages"), path.join(extensionPath, "languages"), { recursive: true });
        const registry = JSON.parse(fs.readFileSync(path.join(grammarPath, "runtime/registry.json"), "utf8"));
        const archiveCache = path.join(repositoryRoot, sharedPath, "build/cache");
        const registrations = await projectParsers(registry, grammarPath, archiveCache, work, grammarRepo, extensionPath,
            build, projectHighlightRoles);
        await materializeQueries(extensionPath, grammarPath, path.join(zedSource, "queries"), registry);

        const revision = commitProjection(grammarRepo, commit);
        const repository = pathToFileURL(grammarRepo).href;
        const metadata = fs.readFileSync(path.join(zedSource, "extension.toml"), "utf8");
        const manifest = registrations.map(({ grammar, parserPath }) => [
            `[grammars.${grammar}]`,
            `repository = ${JSON.stringify(repository)}`,
            `rev = "${revision}"`,
            `path = ${JSON.stringify(parserPath)}`,
        ].join("\n"));
        fs.writeFileSync(path.join(extensionPath, "extension.toml"), `${metadata}\n${manifest.join("\n\n")}\n`);
        fs.rmSync(work, { recursive: true });
        console.log(`Grammar projection ${revision}\nZed development extension: ${extensionPath}`);
    } catch (error) {
        fs.rmSync(output, { recursive: true, force: true });
        throw error;
    }
}

main().catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
});
