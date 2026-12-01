const assert = require("node:assert/strict");
const { setTimeout: delay } = require("node:timers/promises");

async function until(action, accepts, description) {
    const deadline = Date.now() + 5_000;
    let value;
    while (Date.now() < deadline) {
        value = await action();
        if (accepts(value)) return value;
        await delay(40);
    }
    assert.fail(`${description}: ${JSON.stringify(value)}`);
}

async function connectInspector(port) {
    const target = await until(async () => {
        try {
            const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
            return pages.find(page => page.type === "page" && page.url.includes("workbench.html"));
        } catch {
            return undefined;
        }
    }, Boolean, "No isolated VS Code workbench debug target");
    const socket = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
        socket.addEventListener("open", resolve, { once: true });
        socket.addEventListener("error", () => reject(new Error("Cannot connect to the isolated workbench")), { once: true });
    });
    let next = 0;
    const pending = new Map();
    socket.addEventListener("message", event => {
        const packet = JSON.parse(event.data);
        const request = pending.get(packet.id);
        if (!request) return;
        pending.delete(packet.id);
        if (packet.error || packet.result?.exceptionDetails) request.reject(new Error(JSON.stringify(packet)));
        else request.resolve(packet.result.result.value);
    });
    socket.addEventListener("close", () => {
        for (const request of pending.values()) request.reject(new Error("Isolated workbench disconnected"));
        pending.clear();
    });
    const read = () => new Promise((resolve, reject) => {
        const id = ++next;
        pending.set(id, { resolve, reject });
        socket.send(JSON.stringify({ id, method: "Runtime.evaluate", params: {
            returnByValue: true,
            expression: `(() => {
                const widget = document.querySelector('.token-inspect-widget');
                const heading = widget?.querySelector('.tiw-token');
                if (!heading) return null;
                const metadata = Object.fromEntries([...widget.querySelectorAll('tr')].flatMap(row => {
                    const key = row.querySelector('.tiw-metadata-key');
                    const value = row.querySelector('.tiw-metadata-value');
                    return key && value ? [[key.textContent, value.innerText]] : [];
                }));
                return { text: heading.firstChild.textContent, ...metadata };
            })()`,
        } }));
    });
    return { read, close: () => socket.close() };
}

module.exports = { connectInspector, until };
