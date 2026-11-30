const { execFileSync, spawn } = require("node:child_process");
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

function runHost(bin, args, env, logPath) {
    return new Promise((resolve, reject) => {
        const log = fs.openSync(logPath, "w");
        const child = spawn(bin, args, { env, stdio: ["ignore", log, log] });
        fs.closeSync(log);
        let timedOut = false;
        const timeout = setTimeout(() => {
            timedOut = true;
            child.kill();
        }, 60_000);
        child.once("error", error => { clearTimeout(timeout); reject(error); });
        child.once("exit", (code, signal) => {
            clearTimeout(timeout);
            if (timedOut) reject(new Error("Timed out waiting for the isolated VS Code host"));
            else if (code === 0) resolve();
            else reject(new Error(`VS Code host failed (${signal ?? code})`));
        });
    });
}

async function main() {
    if (process.platform === "win32") {
        throw new Error("The isolated desktop host test does not yet support the Windows Code launcher.");
    }
    const root = path.join(__dirname, "..");
    const vsix = path.join(root, "moth-development.vsix");
    if (!fs.existsSync(vsix)) throw new Error("Run npm run package:dev before the host test.");
    const { bin, extensions } = codeInstallation();
    // Launch the editor itself so a timeout can stop this isolated process,
    // not just the CLI wrapper that asked macOS to open it.
    const app = path.dirname(extensions);
    const desktop = path.resolve(app, process.platform === "darwin" ? "../../MacOS/Code" : "../../code");
    const profile = fs.mkdtempSync(path.join(os.tmpdir(), "moth-vscode-"));
    try {
        const userData = path.join(profile, "user-data");
        const user = path.join(userData, "User");
        const harness = path.join(profile, "harness");
        fs.mkdirSync(user, { recursive: true });
        fs.mkdirSync(harness);
        fs.writeFileSync(path.join(harness, "package.json"), JSON.stringify({
            name: "installed-moth-test", publisher: "moth-test", version: "0.0.0",
            engines: { vscode: "^1.148.0" },
        }));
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
        const isolate = ["--user-data-dir", userData, "--extensions-dir", path.join(profile, "extensions")];
        const env = { ...process.env };
        delete env.VSCODE_IPC_HOOK_CLI;
        delete env.ELECTRON_RUN_AS_NODE;
        execFileSync(bin, [...isolate, "--install-extension", vsix], { env, stdio: "inherit" });
        const port = await debugPort();
        const receipt = path.join(profile, "host-result.txt");
        const log = path.join(profile, "host.log");
        try {
            await runHost(desktop, [...isolate, "--new-window", "--skip-welcome", "--skip-release-notes", "--locale=en",
                "--verbose", "--remote-debugging-address=127.0.0.1", `--remote-debugging-port=${port}`,
                `--extensionDevelopmentPath=${harness}`, `--extensionTestsPath=${path.join(root, "tests", "host", "installed.cjs")}`,
            ], { ...env, MOTH_VSCODE_INSPECT_PORT: String(port), MOTH_VSCODE_HOST_RECEIPT: receipt }, log);
            if (!fs.existsSync(receipt)) throw new Error("VS Code exited without completing the installed extension tests.");
            const result = fs.readFileSync(receipt, "utf8");
            if (!result.startsWith("Installed VSIX:")) throw new Error("VS Code did not complete the installed extension tests.");
            process.stdout.write(result);
        } catch (error) {
            if (fs.existsSync(log)) console.error(fs.readFileSync(log, "utf8").trimEnd().split("\n").slice(-100).join("\n"));
            throw error;
        }
    } finally {
        fs.rmSync(profile, { recursive: true, force: true });
    }
}

main().catch(error => { console.error(error.message); process.exitCode = 1; });
