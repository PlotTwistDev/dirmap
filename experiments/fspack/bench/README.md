# FSPack benchmark harness

`bench.py OUT.jsonl METHODS|all FILE...` runs each compressor on each file one at a
time and appends sizes, times, peak memory and a byte-exact round-trip check to
OUT.jsonl. Re-running skips finished pairs. `fspack-max` is the original
experiment (commit 89ccf3f, env FS_V2), `fspack-v5` the improved one (env FS_V5).
