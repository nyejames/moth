/** @moth.sig queue_late_output {} */
export function queueLateOutput() {
    queueMicrotask(() => console.log("queued-after-fault"));
}
