# C5 scalar and multiple-result workloads

These replacement inputs preserve the two call shapes documented for C5. The original temporary projects and render recipe were unavailable. Historical timings, expression counts and RSS measurements still describe the originals.

Both inputs run a required const loop over 20,000 indices, from 3 through 20,002 inclusive. The scalar workload calls two one-result helpers on each iteration. The multiple-result workload calls one helper and binds both results. Both add the two remainders to a running total. Summing `index % 9` over the range gives 79,999 and summing `index % 59` gives 580,027, so both programs should print `660026`.

## Replay

Run from the repository root with the pinned Rust and Node toolchains. The inputs use the default 16 MiB const memory limit. The commands build each Moth program in the release profile and execute its emitted JavaScript, including the startup call. The temporary directory holds the generated HTML and manifest.

```sh
set -eu
cargo build --locked -p moth-cli --bin moth
compiler="$PWD/target/debug/moth"
mkdir -p tmp
replay=$(mktemp -d "$PWD/tmp/c5-replay.XXXXXX")
cp benchmarks/const-execution/*.moth "$replay"
cd "$replay"

for input in scalar multiple; do
    "$compiler" check "$input.moth" --terse
    "$compiler" build "$input.moth" --release
    actual=$(awk '/^<script>$/ { emit=1; next } /^<\/script>$/ { emit=0; next } emit' "$input.html" | node)
    printf '%s: %s\n' "$input" "$actual"
    test "$actual" = 660026
done
```
