const assert = require("node:assert/strict");
const { mkdtempSync, readFileSync, rmSync } = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { runHost } = require("../scripts/test-host.cjs");

function hostLog(t) {
    const directory = mkdtempSync(path.join(os.tmpdir(), "moth-host-launcher-"));
    t.after(() => rmSync(directory, { recursive: true, force: true }));
    return path.join(directory, "host.log");
}

test("a cooperative host exits successfully and leaves its log", async t => {
    const log = hostLog(t);
    await runHost(process.execPath, ["-e", 'console.log("completed")'], process.env, log, "the witness host", 10_000, 500);
    assert.equal(readFileSync(log, "utf8").trim(), "completed");
});

test("an isolated host that ignores SIGTERM is killed within the timeout bound", {
    skip: process.platform === "win32",
}, async t => {
    const log = hostLog(t);
    const script = `
        const { writeSync } = require("node:fs");
        process.on("SIGTERM", () => writeSync(1, "SIGTERM ignored\\n"));
        writeSync(1, process.pid + "\\n");
        // Self-clean if a launcher regression never sends SIGKILL.
        setTimeout(() => process.exit(99), 5_000);
    `;
    const start = performance.now();
    await assert.rejects(runHost(process.execPath, ["-e", script], process.env, log,
        "the unresponsive witness", 3_000, 300), {
        message: "Timed out waiting for the unresponsive witness",
    });
    const [pid, signal] = readFileSync(log, "utf8").trimEnd().split("\n");
    assert.equal(signal, "SIGTERM ignored");
    assert.ok(/^\d+$/.test(pid));
    assert.throws(() => process.kill(Number(pid), 0), { code: "ESRCH" }, "the timed-out child must have exited");
    assert.ok(performance.now() - start < 5_000, "the launcher must not wait for the child's own exit timer");
});
