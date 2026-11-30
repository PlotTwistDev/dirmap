# fspack (experiment)

Research spike for a Filescape compressor, 30 Nov 2026. Not wired into the app,
no stable format. Build: `cargo build --release`. Use: `fspack c|d|t <in> [out]`
(`t` compresses, decompresses and checks the round trip).

How it works: a bitwise arithmetic coder driven by a logistic mixer over 15
hashed context models (orders 0-6, words, sparse, FP16/FP32 lane contexts,
32-bit instruction-word contexts), a match model, three SSE stages, tagged
hash buckets, and reversible x86 (E8/E9) and ARM64 (BL/ADRP) filters.

Results on a 333 MB mixed corpus (ratio = compressed/original, lower is better):
zstd -19 --long 0.729, xz -9e 0.707, brotli -11 0.694, fspack 0.657.
fspack beat the best of the three on every one of 14 files (3% to 37%), at
about 0.4 MB/s single-threaded for both compression and decompression.
Full table: see the project report.
