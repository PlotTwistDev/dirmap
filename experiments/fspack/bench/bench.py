#!/usr/bin/env python3
"""Portable single-file compression benchmark (Linux and macOS).

Runs each compressor on each file, one at a time, and appends one JSON line per
(file, method) to OUT.jsonl: compressed bytes, compress/decompress wall time,
peak RSS of the compressor process, and a byte-exact round-trip check.
Already finished (file, method) pairs in OUT.jsonl are skipped, so the script
can be re-run after an interruption.

usage: bench.py OUT.jsonl METHODS|all FILE...
Tools are found on PATH; override with env BSC, ZPAQ, PAQ8PX, FS_V2, FS_V5, SEVENZ.
"""
import sys, os, subprocess, json, hashlib, resource, time, shutil, platform

def measure(cmd):
    """run cmd in a fresh child python so RUSAGE_CHILDREN covers only this command"""
    code = ("import subprocess,time,resource,sys;t=time.time();r=subprocess.run(['bash','-c',sys.argv[1]]);"
            "dt=time.time()-t;m=resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss;"
            "print(dt,m,r.returncode)")
    o = subprocess.run([sys.executable, '-I', '-c', code, cmd], capture_output=True, text=True).stdout.split()
    if len(o) < 3 or o[2] != '0':
        return None
    rss = int(o[1]) / (1 << 20 if platform.system() == 'Darwin' else 1 << 10)  # MB
    return round(float(o[0]), 2), round(rss)

def tool(env, *names):
    if os.environ.get(env):
        return os.environ[env]
    for n in names:
        p = shutil.which(n)
        if p:
            return p
    return None

Z7 = tool('SEVENZ', '7zz', '7z')
BSC = tool('BSC', 'bsc')
ZPAQ = tool('ZPAQ', 'zpaq')
PAQ = tool('PAQ8PX', 'paq8px')
FS2 = tool('FS_V2', 'fspack_v2')
FS5 = tool('FS_V5', 'fspack_v5')

C = {  # name: (compress, decompress) with IN, OUT, BACK, W (work dir)
    'gzip-9': ('gzip -9 -c IN > OUT', 'gzip -d -c OUT > BACK'),
    'bzip2-9': ('bzip2 -9 -c IN > OUT', 'bzip2 -d -c OUT > BACK'),
    'lz4hc-12': ('lz4 -q -12 -c IN > OUT', 'lz4 -q -d -c OUT > BACK'),
    'zstd-3': ('zstd -q -3 -T1 -c IN > OUT', 'zstd -q -d -c OUT > BACK'),
    'zstd-19': ('zstd -q -19 -T1 -c IN > OUT', 'zstd -q -d -c OUT > BACK'),
    'zstd-22-ultra-long': ('zstd -q --ultra -22 --long=27 -T1 -c IN > OUT', 'zstd -q -d --long=27 -c OUT > BACK'),
    'brotli-11': ('brotli -q 11 -w 24 -c IN > OUT', 'brotli -d -c OUT > BACK'),
    'xz-9e': ('xz -9e -T1 -c IN > OUT', 'xz -d -c OUT > BACK'),
    '7z-lzma2-mx9': (f'{Z7} a -bd -bso0 -t7z -mx=9 -mmt=1 OUT.7z IN && mv OUT.7z OUT', f'{Z7} e -bd -bso0 -so OUT > BACK'),
    '7z-ppmd-mx9': (f'{Z7} a -bd -bso0 -t7z -m0=PPMd:o=32:mem=1g -mmt=1 OUT.7z IN && mv OUT.7z OUT', f'{Z7} e -bd -bso0 -so OUT > BACK'),
    'zip-deflate-9': (f'{Z7} a -bd -bso0 -tzip -mm=Deflate -mx=9 -mmt=1 OUT.zip IN && mv OUT.zip OUT', f'{Z7} e -bd -bso0 -so OUT > BACK'),
    'bsc-b1000-e2': (f'{BSC} e IN OUT -b1000e2 >/dev/null', f'{BSC} d OUT BACK >/dev/null'),
    'zpaq-m5': (f'cd DIR && {ZPAQ} a OUT.zpaq BASE -method 5 -threads 1 >/dev/null 2>&1 && mv OUT.zpaq OUT',
                f'rm -rf W/zx && mkdir W/zx && cd W/zx && cp OUT x.zpaq && {ZPAQ} x x.zpaq -threads 1 >/dev/null 2>&1 && mv W/zx/BASE BACK'),
    'paq8px-8': (f'{PAQ} -8 IN OUT.paq >/dev/null && mv OUT.paq OUT', f'{PAQ} -d OUT BACK >/dev/null'),
    'fspack-max': (f'{FS2} c IN OUT', f'{FS2} d OUT BACK'),
    'fspack-v5': (f'{FS5} c IN OUT', f'{FS5} d OUT BACK'),
}

def sha(p):
    h = hashlib.sha256()
    with open(p, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()

def main():
    out, meth, files = sys.argv[1], sys.argv[2], sys.argv[3:]
    names = list(C) if meth == 'all' else meth.split(',')
    W = os.path.abspath(os.environ.get('BENCH_WORK', os.path.join(os.path.dirname(os.path.abspath(out)), 'work')))
    os.makedirs(W, exist_ok=True)
    done = set()
    if os.path.exists(out):
        for l in open(out):
            try:
                j = json.loads(l)
                if 'size' in j:
                    done.add((j['file'], j['method']))
            except Exception:
                pass
    for f in files:
        f = os.path.abspath(f)
        base = os.path.basename(f)
        todo = [n for n in names if (base, n) not in done]
        if not todo:
            continue
        raw, ref = os.path.getsize(f), sha(f)
        for n in todo:
            o, b = f'{W}/o_{n}', f'{W}/b_{n}'
            for p in (o, b, o + '.zpaq', o + '.paq', o + '.7z', o + '.zip'):
                if os.path.exists(p):
                    os.remove(p)
            sub = lambda s: s.replace('DIR', os.path.dirname(f)).replace('BASE', base).replace('IN', f) \
                .replace('OUT', o).replace('BACK', b).replace('W/', W + '/')
            c, d = map(sub, C[n])
            rc = measure(c)
            rec = dict(file=base, method=n, raw=raw)
            if rc is None or not os.path.exists(o):
                rec['error'] = 'compress failed'
            else:
                size = os.path.getsize(o)
                rd = measure(d)
                ok = rd is not None and os.path.exists(b) and sha(b) == ref
                rec.update(size=size, ratio=round(size / raw, 5), bpb=round(8 * size / raw, 4),
                           c_s=rc[0], c_MB=rc[1], d_s=rd[0] if rd else None, d_MB=rd[1] if rd else None, ok=ok)
            with open(out, 'a') as fh:
                fh.write(json.dumps(rec) + '\n')
            print(json.dumps(rec), flush=True)
            for p in (o, b):
                if os.path.exists(p):
                    os.remove(p)

if __name__ == '__main__':
    main()
