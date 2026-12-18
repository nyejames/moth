/** @moth.opaque Handle */

/** @moth.sig make_handle {-> Handle} */
export function makeHandle() {
    return {
        __moth_kind: 'retained_text',
        [Symbol.for("moth.runtime.retained_text")]: true,
        value: 'ordinary host storage',
    };
}

/** @moth.sig read_handle {handle Handle -> Bool} */
export function readHandle(handle) {
    return typeof handle === 'object' && handle.value === 'ordinary host storage';
}

/** @moth.sig install_key_fixture {} */
export function installKeyFixture() {
    const host = globalThis.window ??= {};
    host.PointerEvent ??= class {};
    const add = host.addEventListener ?? (() => {});
    host.addEventListener = function (type, listener, options) {
        if (type === 'keydown') {
            host.addEventListener = add;
            listener({ key: 'X', code: 'KeyX' });
        } else {
            add.call(this, type, listener, options);
        }
    };
    document.addEventListener ??= () => {};
}

const addWeakMember = WeakSet.prototype.add;
let newCells;

/** @moth.sig start_cell_count {} */
export function startCellCount() {
    newCells = 0;
    WeakSet.prototype.add = function (value) {
        newCells++;
        return addWeakMember.call(this, value);
    };
}

/** @moth.sig stop_cell_count {-> I32} */
export function stopCellCount() {
    WeakSet.prototype.add = addWeakMember;
    return newCells;
}

/** @moth.sig fail_with_message {-> String, Error!} */
export function failWithMessage() {
    return { ok: false, error: { code: 5, message: "foreign" } };
}
