/**
 * @moth.sig read_sample {index I32 -> F64, Error!}
 */
export function readSample(index) {
    console.log(`read ${index}`);
    return { ok: true, value: index === 2 ? Number.NaN : index };
}
