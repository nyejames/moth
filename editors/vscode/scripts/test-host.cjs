const { execFileSync, spawn } = require("node:child_process");
const { randomBytes } = require("node:crypto");
const fs = require("node:fs");
const { createServer } = require("node:net");
const os = require("node:os");
const path = require("node:path");
const { codeInstallation } = require("./code-installation.cjs");

function debugPort() {
    return new Promise((resolve, reject) => {
        const server = createServer().once("error", reject).listen(0, "127.0.0.1", () => {
            const { port } = server.address();
            server.close(error => error ? reject(error) : resolve(port));
        });
    });
}

function runHost(bin, args, env, logPath, label = "the isolated VS Code host",
    timeoutMs = 60_000, graceMs = 3_000) {
    return new Promise((resolve, reject) => {
        const log = fs.openSync(logPath, "w");
        let child;
        try {
            child = spawn(bin, args, { env, stdio: ["ignore", log, log] });
        } finally {
            fs.closeSync(log);
        }

        let timeoutError;
        function sendSignal(name) {
            try {
                child.kill(name);
            } catch {
                // A vanished child must not stop escalation or the final bound.
            }
        }
        function finish(error) {
            clearTimeout(timer);
            if (error) reject(error);
            else resolve();
        }
        let timer = setTimeout(() => {
            timeoutError = new Error(`Timed out waiting for ${label}`);
            timer = setTimeout(() => {
                timer = setTimeout(() => {
                    // A missing exit event must not keep this launcher alive.
                    child.unref();
                    finish(timeoutError);
                }, graceMs);
                sendSignal("SIGKILL");
            }, graceMs);
            sendSignal("SIGTERM");
        }, timeoutMs);
        child.on("error", error => {
            if (!timeoutError) finish(error);
        });
        child.once("exit", (code, exitSignal) => {
            finish(timeoutError ?? (code === 0 ? null : new Error(`${label} failed (${exitSignal ?? code})`)));
        });
    });
}

function reportFailureLog(logPath) {
    if (!fs.existsSync(logPath)) return;
    console.error(fs.readFileSync(logPath, "utf8").trimEnd().split("\n").slice(-100).join("\n"));
}

async function main() {
    const args = process.argv.slice(2);
    const manual = args.length === 1 && args[0] === "--manual";
    if (args.length && !manual) throw new Error("Usage: node scripts/test-host.cjs [--manual]");
    if (process.platform === "win32") {
        throw new Error("The isolated desktop launcher does not yet support Windows.");
    }
    const root = path.join(__dirname, "..");
    const vsix = path.join(root, "moth-development.vsix");
    if (!fs.existsSync(vsix)) throw new Error("Run npm run package:dev before the host test.");
    const { extensions } = codeInstallation();
    const app = path.dirname(extensions);
    const desktop = path.resolve(app, process.platform === "darwin" ? "../../MacOS/Code" : "../../code");
    const product = JSON.parse(fs.readFileSync(path.join(app, "product.json"), "utf8"));
    if ("target" in product) throw new Error("Use a stock VS Code installation that supports portable mode.");

    const temp = fs.realpathSync(os.tmpdir());
    // Portable Code fixes the `user-data` subdirectory name. Reserve a shorter
    // private name when the usual profile would overflow a macOS IPC address.
    const shortProfile = process.platform === "darwin" &&
        Buffer.byteLength(path.join(temp, "moth-vscode-XXXXXX", "user-data", "1.15-main.sock")) > 103;
    const profile = shortProfile
        ? path.join(temp, randomBytes(3).toString("base64url"))
        : fs.mkdtempSync(path.join(temp, "moth-vscode-"));
    if (shortProfile) fs.mkdirSync(profile, { mode: 0o700 });
    let keepProfile = false;
    try {
        const userData = path.join(profile, "user-data");
        const user = path.join(userData, "User");
        const isolate = ["--user-data-dir", userData, "--extensions-dir", path.join(profile, "extensions"),
            "--use-inmemory-secretstorage"];
        // Pinned Code gives an existing VSCODE_PORTABLE path priority over both
        // adjacent portable data and --user-data-dir. It also moves argv.json
        // and shared data into this directory instead of reading the user's home.
        const env = Object.fromEntries(Object.entries(process.env).filter(([name]) =>
            !/^(VSCODE_|ELECTRON_|NODE_OPTIONS$|NODE_PATH$|NODE_REPL_EXTERNAL_MODULE$)/.test(name)));
        env.VSCODE_PORTABLE = profile;

        fs.mkdirSync(user, { recursive: true });
        const windowArgs = [...isolate, "--new-window", "--skip-welcome", "--skip-release-notes", "--locale=en"];
        fs.writeFileSync(path.join(user, "settings.json"), JSON.stringify({
            "telemetry.telemetryLevel": "off",
            "chat.disableAIFeatures": true,
            "update.mode": "none",
            "extensions.autoUpdate": false,
            "extensions.autoCheckUpdates": false,
            "workbench.startupEditor": "none",
            "workbench.colorTheme": "Dark+",
            "editor.semanticHighlighting.enabled": true,
            "editor.minimap.enabled": false,
            "editor.wordWrap": "off",
        }));
        // Enter the pinned app's CLI directly in Electron's Node mode, not a
        // shell launcher that can forward to an existing Code session. The
        // install shares the host's bounded termination so a stuck CLI cannot
        // hang qualification after the deadline.
        const installLog = path.join(profile, "install.log");
        try {
            await runHost(desktop, [path.join(app, "out", "cli.js"), ...isolate, "--install-extension", vsix],
                { ...env, ELECTRON_RUN_AS_NODE: "1" }, installLog,
                "the isolated VS Code extension install");
        } catch (error) {
            reportFailureLog(installLog);
            throw error;
        }
        if (manual) {
            const sample = path.join(profile, "mixed-templates.mtf");
            fs.copyFileSync(path.join(root, "..", "tests", "fixtures", "mixed-templates.mtf"), sample);
            // A full app relaunch can outlive the process we start here.
            keepProfile = true;
            console.log(`Private VS Code profile: ${profile}`);
            console.log("Delete this directory only after quitting the isolated Code instance and any relaunched copies.");
            execFileSync(desktop, [...windowArgs, sample], { env, stdio: "inherit" });
            return;
        }

        const harness = path.join(profile, "harness");
        fs.mkdirSync(harness);
        fs.writeFileSync(path.join(harness, "package.json"), JSON.stringify({
            name: "installed-moth-test", publisher: "moth-test", version: "0.0.0",
            engines: { vscode: "^1.148.0" }, main: "./index.cjs",
        }));
        fs.writeFileSync(path.join(harness, "index.cjs"), "exports.activate = context => context.globalStorageUri;\n");
        const port = await debugPort();
        const receipt = path.join(profile, "host-result.txt");
        const log = path.join(profile, "host.log");
        try {
            await runHost(desktop, [...windowArgs,
                "--verbose", "--remote-debugging-address=127.0.0.1", `--remote-debugging-port=${port}`,
                `--extensionDevelopmentPath=${harness}`, `--extensionTestsPath=${path.join(root, "tests", "host", "installed.cjs")}`,
            ], { ...env, MOTH_VSCODE_TEST_PROFILE: profile, MOTH_VSCODE_INSPECT_PORT: String(port),
                MOTH_VSCODE_HOST_RECEIPT: receipt }, log);
            if (!fs.existsSync(receipt)) throw new Error("VS Code exited without completing the installed extension tests.");
            const result = fs.readFileSync(receipt, "utf8");
            if (!result.startsWith("Installed VSIX:")) throw new Error("VS Code did not complete the installed extension tests.");
            process.stdout.write(result);
        } catch (error) {
            reportFailureLog(log);
            throw error;
        }
    } finally {
        if (!keepProfile) fs.rmSync(profile, { recursive: true, force: true });
    }
}

if (require.main === module) {
    main().catch(error => { console.error(error.message); process.exitCode = 1; });
}
module.exports = { runHost };
