//! fspack: experimental context-mixing compressor for the Filescape
//! compression spike. Research code: no format stability, not shipped.
//!
//! Design: bitwise binary arithmetic coder (patent-free, 1980s technique)
//! driven by a logistic mixer over hashed context models. Besides the usual
//! order-N and word contexts it has "tensor" contexts that look at the same
//! byte lane of earlier 2/4-byte elements, so FP16/BF16/FP32 weights and other
//! fixed-width records get modelled without a separate transform pass.

use std::io::{Read, Write};
use std::time::Instant;

// ---------- squash / stretch ----------
fn squash_f(d: i32) -> i32 {
    let d = d.clamp(-2047, 2047) as f64;
    let v = 4096.0 / (1.0 + (-d / 256.0).exp());
    (v as i32).clamp(1, 4095)
}

struct Tables {
    squash: Vec<i16>,  // index d+2048
    stretch: Vec<i16>, // index p (0..4096)
}

impl Tables {
    fn new() -> Self {
        let squash: Vec<i16> = (0..4096).map(|i| squash_f(i - 2048) as i16).collect();
        let mut stretch = vec![0i16; 4096];
        let mut pi = 0usize;
        for x in -2047..=2047 {
            let v = squash_f(x) as usize;
            for j in pi..=v {
                stretch[j] = x as i16;
            }
            pi = v + 1;
        }
        for j in pi..4096 {
            stretch[j] = 2047;
        }
        Tables { squash, stretch }
    }
    #[inline]
    fn sq(&self, d: i32) -> i32 {
        self.squash[(d.clamp(-2047, 2047) + 2048) as usize] as i32
    }
    #[inline]
    fn st(&self, p: i32) -> i32 {
        self.stretch[p as usize] as i32
    }
}

// ---------- adaptive probability with count-based rate ----------
// entry: high 22 bits = P(1), low 10 bits = count
static mut DT: [i32; 1024] = [0; 1024];
fn init_dt() {
    unsafe {
        for i in 0..1024 {
            DT[i] = 16384 / (i as i32 + i as i32 + 3);
        }
    }
}
#[inline]
fn sm_update(e: &mut u32, y: u32, limit: u32) {
    let n = *e & 1023;
    let p = (*e >> 10) as i32;
    let target = if y == 1 { (1 << 22) - 1 } else { 0 };
    let dt = unsafe { DT[n as usize] };
    let np = p + (((target - p) >> 3) * dt >> 11);
    let nn = if n < limit { n + 1 } else { n };
    *e = ((np.clamp(0, (1 << 22) - 1) as u32) << 10) | nn;
}
#[inline]
fn sm_p(e: u32) -> i32 {
    ((e >> 20) as i32).clamp(1, 4095)
}
const SM_INIT: u32 = 1 << 31;
// context slot: P(1) 18 bits | count 6 bits | bit history 8 bits (n0:3 n1:3 last2:2)
#[inline]
fn slot_update(e: &mut u32, y: u32) {
    let n = (*e >> 8) & 63;
    let p = (*e >> 14) as i32;
    let t = if y == 1 { (1 << 18) - 1 } else { 0 };
    let dt = unsafe { DT[n as usize] };
    let np = (p + (((t - p) * dt) >> 13)).clamp(0, (1 << 18) - 1) as u32;
    let st = *e & 255;
    let (mut n0, mut n1, l) = ((st >> 5) & 7, (st >> 2) & 7, st & 3);
    if y == 1 {
        n1 = (n1 + 1).min(7);
        if n0 > 2 { n0 = (n0 + 1) / 2; }
    } else {
        n0 = (n0 + 1).min(7);
        if n1 > 2 { n1 = (n1 + 1) / 2; }
    }
    let l = ((l << 1) | y) & 3;
    *e = (np << 14) | ((if n < 63 { n + 1 } else { n }) << 8) | (n0 << 5) | (n1 << 2) | l;
}

// ---------- APM / SSE ----------
struct Apm {
    t: Vec<u16>,
    idx: usize,
}
impl Apm {
    fn new(n: usize, tb: &Tables) -> Self {
        let mut t = vec![0u16; n * 33];
        for i in 0..n {
            for j in 0..33 {
                t[i * 33 + j] = (tb.sq((j as i32 - 16) * 128) * 16) as u16;
            }
        }
        Apm { t, idx: 0 }
    }
    #[inline]
    fn pp(&mut self, pr: i32, cx: usize, tb: &Tables) -> i32 {
        let s = tb.st(pr) + 2048;
        let lo = (s >> 7) as usize;
        let w = s & 127;
        let base = cx * 33 + lo;
        self.idx = base + ((w >> 6) as usize);
        let p = (self.t[base] as i32 * (128 - w) + self.t[base + 1] as i32 * w) >> 11;
        p.clamp(1, 4095)
    }
    #[inline]
    fn update(&mut self, y: u32) {
        let g = ((y << 16) + (y << 7)) as i32 - y as i32 - y as i32;
        let v = self.t[self.idx] as i32;
        self.t[self.idx] = (v + ((g - v) >> 7)) as u16;
    }
}

// ---------- mixer ----------
struct Mixer {
    n: usize,
    w: Vec<i32>,
    x: Vec<i32>,
    nx: usize,
    sel: usize,
    pr: i32,
    lr: i32,
}
impl Mixer {
    fn new(n: usize, ctxs: usize, lr: i32) -> Self {
        let lr = if lr == 6 { std::env::var("LR").ok().and_then(|v| v.parse().ok()).unwrap_or(3) } else { lr };
        Mixer { n, w: vec![(1 << 16) / 4; n * ctxs], x: vec![0; n], nx: 0, sel: 0, pr: 2048, lr }
    }
    #[inline]
    fn add(&mut self, v: i32) {
        self.x[self.nx] = v;
        self.nx += 1;
    }
    #[inline]
    fn mix(&mut self, ctx: usize, tb: &Tables) -> i32 {
        self.sel = ctx * self.n;
        let w = &self.w[self.sel..self.sel + self.n];
        let mut dot: i64 = 0;
        for i in 0..self.nx {
            dot += self.x[i] as i64 * w[i] as i64;
        }
        self.pr = tb.sq((dot >> 16) as i32);
        self.pr
    }
    #[inline]
    fn update(&mut self, y: u32) {
        let err = (((y as i32) << 12) - self.pr) * self.lr;
        let w = &mut self.w[self.sel..self.sel + self.n];
        for i in 0..self.nx {
            w[i] += (self.x[i] * err + (1 << 11)) >> 12;
        }
        self.nx = 0;
    }
}

// ---------- predictor ----------
const NCTX: usize = 20;
fn fsx() -> u32 { std::env::var("FSX").ok().and_then(|v| v.parse().ok()).unwrap_or(2) }
const TBITS: u32 = 24;

struct Predictor {
    tb: Tables,
    t: Vec<Vec<u32>>, // hashed context tables
    base: [u32; NCTX],
    idx: [usize; NCTX],
    idx2: [usize; NCTX],
    ind: Vec<u32>,
    slot: [usize; NCTX],
    c0: u32,
    bitpos: u32,
    pos: usize,
    buf: Vec<u8>,
    hist: u64, // last 8 bytes
    hist128: u128,
    word: u32,
    word1: u32,
    // match model
    mt: Vec<u32>,
    mptr: usize,
    mlen: usize,
    mbit: u32,
    msm: Vec<u32>,
    msm_idx: usize,
    mx: Mixer,
    mx2: Mixer,
    mx3: Mixer,
    mf: Mixer,
    known: usize,
    a1: Apm,
    a2: Apm,
    a3: Apm,
    pr_mix: i32,
    pr: i32,
    fx: u32,
    on: [bool; NCTX],
    a4: Apm,
    line: usize,
    pline: usize,
}

#[inline]
fn hash(a: u32, b: u32) -> u32 {
    let h = a.wrapping_mul(0x9E3779B1) ^ b.wrapping_mul(0x85EBCA77).rotate_left(13);
    h ^ (h >> 15)
}

impl Predictor {
    fn new() -> Self {
        let tb = Tables::new();
        let t = (0..NCTX).map(|_| vec![SM_INIT; 1 << TBITS]).collect();
        let a1 = Apm::new(256, &tb);
        let a2 = Apm::new(65536, &tb);
        let a3 = Apm::new(65536, &tb);
        let a4 = Apm::new(65536, &tb);
        let fx = fsx();
        let mut on = [true; NCTX];
        on[18] = fx & 1 != 0;
        on[19] = fx & 2 != 0;
        let mut p = Predictor {
            tb,
            t,
            base: [0; NCTX],
            idx: [0; NCTX],
            idx2: [0; NCTX],
            ind: vec![SM_INIT; NCTX * 256],
            slot: [0; NCTX],
            c0: 1,
            bitpos: 0,
            pos: 0,
            buf: Vec::new(),
            hist: 0,
            hist128: 0,
            word: 0,
            word1: 0,
            mt: vec![0; 1 << 22],
            mptr: 0,
            mlen: 0,
            mbit: 0,
            msm: vec![SM_INIT; 64 * 2],
            msm_idx: 0,
            mx: Mixer::new(2 * NCTX + 3, 4 * 256 * 4, 6),
            mx2: Mixer::new(2 * NCTX + 3, 256 * 8 * 9, 6),
            known: 0,
            mx3: Mixer::new(2 * NCTX + 3, 65536, 6),
            mf: Mixer::new(4, 256 * 4, 2),
            a1,
            a2,
            a3,
            pr_mix: 2048,
            pr: 2048,
            fx,
            on,
            a4,
            line: 0,
            pline: 0,
        };
        p.byte_contexts();
        p.predict();
        p
    }

    fn byte_contexts(&mut self) {
        let h = self.hist;
        let b = |i: u32| ((h >> (8 * (i - 1))) & 0xff) as u32; // b(1) = last byte
        let lane4 = (self.pos & 3) as u32;
        let lane2 = (self.pos & 1) as u32;
        let hw = self.hist128;
        let sh = 8 * lane4;
        let cur = if lane4 == 0 { 0 } else { (hw & ((1u128 << sh) - 1)) as u32 };
        let prevw = ((hw >> sh) & 0xffff_ffff) as u32;
        let prev2w = ((hw >> (sh + 32)) & 0xffff_ffff) as u32;
        let c = [
            0,                                              // order 0
            hash(1, b(1)),                                  // order 1
            hash(2, (h & 0xffff) as u32),                   // order 2
            hash(3, (h & 0xff_ffff) as u32),                // order 3
            hash(4, (h & 0xffff_ffff) as u32),              // order 4
            hash(hash(6, (h & 0xffff_ffff) as u32), ((h >> 32) & 0xffff) as u32), // order 6
            hash(7, self.word ^ (b(1) << 24)),              // word
            hash(8, b(2) | (b(3) << 8)),                    // sparse skip-1
            hash(9, b(4) | (lane4 << 8) | (b(8) << 16)),     // fp32 lane: same byte of prev 2 elements
            hash(10, b(2) | (b(4) << 8) | (lane2 << 16)),   // fp16/bf16 lane: prev 2 elements
            hash(11, b(2) | (b(1) << 8) | (lane2 << 16)),   // fp16 lane + other half of current element
            hash(12, b(4) | (b(3) << 8) | (b(1) << 16) | (lane4 << 24)), // fp32 lane + neighbours
            hash(hash(13, prevw), cur | (lane4 << 24)),       // aligned word: previous 32-bit word
            hash(14, cur | (lane4 << 24) ^ ((prevw >> 24) << 8) ^ ((prev2w >> 24) << 16)), // opcode bytes of 2 previous words
            hash(hash(15, prevw), prev2w ^ (cur << 3) ^ lane4),   // previous two words
            hash(16, (h & 0xff_ffff_ffff) as u32 ^ ((h >> 32) as u32 & 0xff).rotate_left(24)), // order 5
            hash(hash(17, self.word1), self.word ^ (b(1) << 24)), // word bigram
            hash(hash(hash(18, (h & 0xffff_ffff) as u32), (h >> 32) as u32), (self.hist128 >> 64) as u32 & 0xffff), // order 10
            if self.mlen > 0 { hash(19, (self.buf[self.mptr] as u32) << 8 | self.mlen.min(15) as u32) } else { hash(19, 0) },
            {
                let col = self.pos - self.line;
                let above = if self.pline + col < self.line { self.buf[self.pline + col] as u32 } else { 0 };
                hash(20, above | (b(1) << 8) | ((col.min(63) as u32) << 16))
            },
        ];
        self.base = c;
    }

    fn predict(&mut self) {
        let c0 = self.c0;
        let mask = (1u32 << TBITS) - 1;
        if self.bitpos & 3 == 0 {
            self.known = 0;
            for i in 0..NCTX {
                if !self.on[i] { continue; }
                let h = hash(self.base[i], c0);
                let sl = ((h & mask) & !15) as usize;
                // entry 0 of each 16-slot bucket holds a check tag; on a
                // mismatch the bucket is reclaimed for the new context.
                let tag = (h >> 24) | 0x100;
                let t = &mut self.t[i];
                if t[sl] != tag {
                    t[sl] = tag;
                    for k in 1..16 {
                        t[sl + k] = SM_INIT;
                    }
                } else if matches!(i, 2 | 3 | 4 | 5 | 6 | 15 | 16 | 17) && (t[sl + 1] >> 8) & 63 >= 2 {
                    self.known += 1;
                }
                self.slot[i] = sl;
            }
        }
        let n = self.bitpos & 3;
        let sub = ((1u32 << n) | (c0 & ((1u32 << n) - 1))) as usize;
        for i in 0..NCTX {
            if !self.on[i] { self.mx.add(0); self.mx.add(0); self.mx2.add(0); self.mx2.add(0); continue; }
            let ix = self.slot[i] + sub;
            self.idx[i] = ix;
            let e = self.t[i][ix];
            let s = self.tb.st(((e >> 20) as i32).clamp(1, 4095));
            self.mx.add(s);
            self.mx2.add(s);
            let j = i * 256 + (e & 255) as usize;
            self.idx2[i] = j;
            let s2 = if e & 255 == 0 { 0 } else { self.tb.st(sm_p(self.ind[j])) };
            self.mx.add(s2);
            self.mx2.add(s2);
        }
        // match model
        if self.mlen > 0 {
            let pb = self.buf[self.mptr] as u32 | 0x100;
            let expect_prefix = pb >> (8 - self.bitpos);
            if expect_prefix == c0 {
                self.mbit = (pb >> (7 - self.bitpos)) & 1;
                let l = self.mlen.min(31);
                self.msm_idx = l * 2 + self.mbit as usize;
                let s = self.tb.st(sm_p(self.msm[self.msm_idx]));
                self.mx.add(s);
                self.mx2.add(s);
                let v = if self.mbit == 1 { (l as i32) * 64 } else { -(l as i32) * 64 };
                self.mx.add(v);
                self.mx2.add(v);
            } else {
                self.mlen = 0;
            }
        }
        if self.mlen == 0 {
            self.msm_idx = usize::MAX;
            self.mx.add(0);
            self.mx.add(0);
            self.mx2.add(0);
            self.mx2.add(0);
        }
        self.mx.add(256);
        self.mx2.add(256);
        let mb = match self.mlen {
            0 => 0,
            1..=15 => 1,
            16..=31 => 2,
            _ => 3,
        };
        let lane4 = self.pos & 3;
        let p1 = self.mx.mix((mb * 4 + lane4) * 256 + c0 as usize, &self.tb);
        let c1 = (self.hist & 0xff) as usize;
        let p2 = self.mx2.mix((self.known * 8 + self.bitpos as usize) * 256 + c1, &self.tb);
        let n = self.mx2.nx;
        let (a, b) = (&self.mx2.x[..n], &mut self.mx3.x[..n]);
        b.copy_from_slice(a);
        self.mx3.nx = n;
        let c2b = ((self.hist >> 8) & 0xff) as usize;
        let p3 = self.mx3.mix(((c2b << 8) | c0 as usize) & 0xffff, &self.tb);
        let (s1, s2, s3) = (self.tb.st(p1), self.tb.st(p2), self.tb.st(p3));
        self.mf.add(s1);
        self.mf.add(s2);
        self.mf.add(s3);
        self.mf.add(256);
        let pm = self.mf.mix(c0 as usize + 256 * (self.mlen.min(3)), &self.tb);
        self.pr_mix = pm;
        let c2 = ((self.hist >> 8) & 0xff) as usize;
        let q1 = self.a1.pp(pm, c0 as usize, &self.tb);
        let q2 = self.a2.pp(pm, c0 as usize | (c1 << 8), &self.tb);
        let h3 = (c1 ^ (c2 << 3) ^ ((self.pos & 3) << 6)) & 0xff;
        let q3 = self.a3.pp(pm, c0 as usize | (h3 << 8), &self.tb);
        let p = if self.fx & 4 != 0 {
            let cx = if self.mlen > 0 { c0 as usize | ((self.buf[self.mptr] as usize) << 8) } else { c0 as usize };
            let q4 = self.a4.pp(pm, cx, &self.tb);
            (pm * 2 + q1 + q2 * 2 + q3 * 2 + q4 + 4) >> 3
        } else {
            (pm * 2 + q1 + q2 * 3 + q3 * 2 + 4) >> 3
        };
        self.pr = p.clamp(1, 4095);
    }

    fn update(&mut self, y: u32) {
        for i in 0..NCTX {
            if !self.on[i] { continue; }
            slot_update(&mut self.t[i][self.idx[i]], y);
            sm_update(&mut self.ind[self.idx2[i]], y, 1023);
        }
        if self.msm_idx != usize::MAX {
            sm_update(&mut self.msm[self.msm_idx], y, 1023);
            if self.mbit != y {
                self.mlen = 0;
            }
        }
        self.mx.update(y);
        self.mx2.update(y);
        self.mx3.update(y);
        self.mf.update(y);
        self.a1.update(y);
        self.a2.update(y);
        self.a3.update(y);
        if self.fx & 4 != 0 { self.a4.update(y); }

        self.c0 = (self.c0 << 1) | y;
        self.bitpos += 1;
        if self.bitpos == 8 {
            let c = (self.c0 & 0xff) as u8;
            self.buf.push(c);
            self.hist = (self.hist << 8) | c as u64;
            self.hist128 = (self.hist128 << 8) | c as u128;
            self.pos += 1;
            if c == b'\n' { self.pline = self.line; self.line = self.pos; }
            self.c0 = 1;
            self.bitpos = 0;
            let ch = c.to_ascii_lowercase();
            if ch.is_ascii_alphanumeric() {
                self.word = hash(self.word, ch as u32);
            } else if self.word != 0 {
                self.word1 = self.word;
                self.word = 0;
            }
            // match model update
            const MINLEN: usize = 6;
            if self.mlen > 0 {
                self.mptr += 1;
                self.mlen += 1;
            }
            if self.pos >= MINLEN {
                let hh = (hash(0x51, (self.hist & 0xffff_ffff) as u32) ^ (((self.hist >> 32) & 0xffff) as u32)
                    .wrapping_mul(0x2545F491))
                    >> 10;
                let hi = (hh & ((1 << 22) - 1)) as usize;
                if self.mlen == 0 {
                    let cand = self.mt[hi] as usize;
                    if cand > 0 {
                        let mut l = 0;
                        while l < 64 && l < cand && self.buf[cand - l - 1] == self.buf[self.pos - l - 1] {
                            l += 1;
                        }
                        if l >= MINLEN {
                            self.mlen = l;
                            self.mptr = cand;
                        }
                    }
                }
                self.mt[hi] = self.pos as u32;
            }
            self.byte_contexts();
        }
        self.predict();
    }
}

// ---------- arithmetic coder ----------
struct Encoder {
    x1: u32,
    x2: u32,
    out: Vec<u8>,
}
impl Encoder {
    #[inline]
    fn encode(&mut self, bit: u32, p: i32) {
        let xmid = self.x1 + ((self.x2 - self.x1) >> 12) * p as u32;
        if bit == 1 {
            self.x2 = xmid
        } else {
            self.x1 = xmid + 1
        }
        while (self.x1 ^ self.x2) & 0xff00_0000 == 0 {
            self.out.push((self.x2 >> 24) as u8);
            self.x1 <<= 8;
            self.x2 = (self.x2 << 8) | 255;
        }
    }
    fn flush(&mut self) {
        let x = self.x1;
        self.out.extend_from_slice(&x.to_be_bytes());
    }
}

struct Decoder<'a> {
    x1: u32,
    x2: u32,
    x: u32,
    inp: &'a [u8],
    i: usize,
}
impl<'a> Decoder<'a> {
    fn new(inp: &'a [u8]) -> Self {
        let mut d = Decoder { x1: 0, x2: 0xffff_ffff, x: 0, inp, i: 0 };
        for _ in 0..4 {
            d.x = (d.x << 8) | d.next() as u32;
        }
        d
    }
    #[inline]
    fn next(&mut self) -> u8 {
        let b = *self.inp.get(self.i).unwrap_or(&0);
        self.i += 1;
        b
    }
    #[inline]
    fn decode(&mut self, p: i32) -> u32 {
        let xmid = self.x1 + ((self.x2 - self.x1) >> 12) * p as u32;
        let y = if self.x <= xmid {
            self.x2 = xmid;
            1
        } else {
            self.x1 = xmid + 1;
            0
        };
        while (self.x1 ^ self.x2) & 0xff00_0000 == 0 {
            self.x1 <<= 8;
            self.x2 = (self.x2 << 8) | 255;
            self.x = (self.x << 8) | self.next() as u32;
        }
        y
    }
}

// ---------- reversible executable filters ----------
// 1 = x86 E8/E9 call/jmp: relative target -> absolute (more repeats).
// 2 = ARM64 BL: imm26 relative -> absolute (Apple Silicon Mach-O).
fn filter_x86(d: &mut [u8], enc: bool) {
    let mut i = 0usize;
    while i + 5 <= d.len() {
        if d[i] == 0xE8 || d[i] == 0xE9 {
            let v = i32::from_le_bytes(d[i + 1..i + 5].try_into().unwrap());
            if (enc && (v >> 24 == 0 || v >> 24 == -1)) || !enc {
                let p = (i + 5) as i32;
                let nv = if enc { v.wrapping_add(p) } else { v.wrapping_sub(p) };
                // keep only targets that stay "near" so the decoder can tell
                if enc {
                    let t = nv & 0x01FF_FFFF;
                    let t = if nv & 0x0100_0000 != 0 { t | !0x01FF_FFFF } else { t };
                    // store 25-bit absolute with sign marker in top byte (0x00/0xFF)
                    d[i + 1..i + 5].copy_from_slice(&t.to_le_bytes());
                } else if v >> 24 == 0 || v >> 24 == -1 {
                    let t = nv & 0x01FF_FFFF;
                    let t = if t & 0x0100_0000 != 0 { t | !0x01FF_FFFF } else { t };
                    d[i + 1..i + 5].copy_from_slice(&t.to_le_bytes());
                }
            }
            i += 5;
        } else {
            i += 1;
        }
    }
}
fn filter_arm64(d: &mut [u8], enc: bool) {
    let mut i = 0usize;
    while i + 4 <= d.len() {
        let w = u32::from_le_bytes(d[i..i + 4].try_into().unwrap());
        if w >> 26 == 0x25 {
            let imm = w & 0x03FF_FFFF;
            let pc = (i as u32 >> 2) & 0x03FF_FFFF;
            let n = if enc { imm.wrapping_add(pc) } else { imm.wrapping_sub(pc) } & 0x03FF_FFFF;
            d[i..i + 4].copy_from_slice(&(0x9400_0000 | n).to_le_bytes());
        } else if w & 0x9F00_0000 == 0x9000_0000 {
            // ADRP, same scheme as xz's public-domain ARM64 BCJ filter
            let src = ((w >> 29) & 3) | ((w >> 3) & 0x001F_FFFC);
            if (src.wrapping_add(0x0002_0000)) & 0x001C_0000 == 0 {
                let pc = (i as u32) >> 12;
                let dest = if enc { src.wrapping_add(pc) } else { src.wrapping_sub(pc) };
                let mut nw = w & 0x9000_001F;
                nw |= (dest & 3) << 29;
                nw |= (dest & 0x0003_FFFC) << 3;
                nw |= (0u32.wrapping_sub(dest & 0x0002_0000)) & 0x00E0_0000;
                d[i..i + 4].copy_from_slice(&nw.to_le_bytes());
            }
        }
        i += 4;
    }
}
fn detect_filter(d: &[u8]) -> u8 {
    if d.len() < 64 {
        return 0;
    }
    let m = u32::from_le_bytes(d[0..4].try_into().unwrap());
    let cpu = u32::from_le_bytes(d[4..8].try_into().unwrap());
    if m == 0xFEEDFACF && cpu == 0x0100_000C {
        return 2;
    }
    if m == 0xBEBAFECA {
        return 2; // fat binary: treat as arm64-heavy (x86 slice just isn't helped)
    }
    if &d[0..4] == b"\x7fELF" && d[18] == 62 {
        return 1;
    }
    if &d[0..2] == b"MZ" {
        return 1;
    }
    0
}

fn compress(data: &[u8]) -> Vec<u8> {
    let f = std::env::var("FSPACK_FILTER").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| detect_filter(data));
    let mut owned;
    let data: &[u8] = if f == 0 {
        data
    } else {
        owned = data.to_vec();
        if f == 1 { filter_x86(&mut owned, true) } else { filter_arm64(&mut owned, true) }
        &owned
    };
    let mut z = compress_raw(data);
    z[3] = b'0' + f;
    z
}

fn compress_raw(data: &[u8]) -> Vec<u8> {
    let mut p = Predictor::new();
    p.buf.reserve(data.len());
    let mut e = Encoder { x1: 0, x2: 0xffff_ffff, out: Vec::with_capacity(data.len() / 2) };
    e.out.extend_from_slice(b"FSP1");
    e.out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    for &c in data {
        for j in (0..8).rev() {
            let bit = ((c >> j) & 1) as u32;
            e.encode(bit, p.pr);
            p.update(bit);
        }
    }
    e.flush();
    e.out
}

fn decompress(z: &[u8]) -> Vec<u8> {
    assert_eq!(&z[..3], b"FSP", "not an fspack stream");
    let f = z[3] - b'0';
    let mut o = decompress_raw(z);
    match f {
        1 => filter_x86(&mut o, false),
        2 => filter_arm64(&mut o, false),
        _ => {}
    }
    o
}

fn decompress_raw(z: &[u8]) -> Vec<u8> {
    let n = u64::from_le_bytes(z[4..12].try_into().unwrap()) as usize;
    let mut p = Predictor::new();
    p.buf.reserve(n);
    let mut d = Decoder::new(&z[12..]);
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let mut c = 0u32;
        for _ in 0..8 {
            let y = d.decode(p.pr);
            p.update(y);
            c = (c << 1) | y;
        }
        out.push(c as u8);
    }
    out
}

fn main() {
    init_dt();
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: fspack c|d|t <in> [out]");
        std::process::exit(2);
    }
    let mut data = Vec::new();
    std::fs::File::open(&args[2]).unwrap().read_to_end(&mut data).unwrap();
    let t = Instant::now();
    match args[1].as_str() {
        "c" => {
            let z = compress(&data);
            std::fs::File::create(&args[3]).unwrap().write_all(&z).unwrap();
            eprintln!("{} -> {} ({:.4}) in {:.2}s", data.len(), z.len(), z.len() as f64 / data.len() as f64, t.elapsed().as_secs_f64());
        }
        "d" => {
            let o = decompress(&data);
            std::fs::File::create(&args[3]).unwrap().write_all(&o).unwrap();
            eprintln!("{} -> {} in {:.2}s", data.len(), o.len(), t.elapsed().as_secs_f64());
        }
        "t" => {
            let z = compress(&data);
            let tc = t.elapsed().as_secs_f64();
            let t2 = Instant::now();
            let o = decompress(&z);
            let td = t2.elapsed().as_secs_f64();
            let ok = o == data;
            println!(
                "{}\t{}\t{}\t{:.4}\t{:.2}\t{:.2}\t{}",
                args[2], data.len(), z.len(), z.len() as f64 / data.len() as f64, tc, td, if ok { "OK" } else { "MISMATCH" }
            );
        }
        _ => panic!("bad mode"),
    }
}
