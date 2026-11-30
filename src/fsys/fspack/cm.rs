//! The Filescape Max codec: a bitwise context-mixing compressor.
//!
//! Each bit is predicted by 15 hashed context models (orders 0-6, words,
//! sparse bytes, the same byte lane of earlier 16- and 32-bit numbers, and
//! 32-bit instruction words), a match model for long repeats, two learned
//! mixers and three SSE stages, then coded with a binary arithmetic coder.
//! Arithmetic coding (not ANS) keeps clear of the rANS patents.
//!
//! Compression and decompression do the same work, so both run at about
//! 0.4 MB/s per thread; the container splits data into blocks so several
//! threads can share a file.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

struct Shared {
    squash: Vec<i16>,
    stretch: Vec<i16>,
    dt: Vec<i32>,
}

fn squash_f(d: i32) -> i32 {
    let d = d.clamp(-2047, 2047) as f64;
    ((4096.0 / (1.0 + (-d / 256.0).exp())) as i32).clamp(1, 4095)
}

fn shared() -> &'static Shared {
    static S: OnceLock<Shared> = OnceLock::new();
    S.get_or_init(|| {
        let squash: Vec<i16> = (0..4096).map(|i| squash_f(i - 2048) as i16).collect();
        let mut stretch = vec![2047i16; 4096];
        let mut pi = 0usize;
        for x in -2047..=2047 {
            let v = squash_f(x) as usize;
            for s in stretch.iter_mut().take(v + 1).skip(pi) {
                *s = x as i16;
            }
            pi = pi.max(v + 1);
        }
        let dt = (0..1024).map(|i| 16384 / (i + i + 3)).collect();
        Shared { squash, stretch, dt }
    })
}

#[inline]
fn sq(s: &Shared, d: i32) -> i32 {
    s.squash[(d.clamp(-2047, 2047) + 2048) as usize] as i32
}
#[inline]
fn st(s: &Shared, p: i32) -> i32 {
    s.stretch[p as usize] as i32
}

// A probability with a hit count: high 22 bits P(1), low 10 bits count.
const SM_INIT: u32 = 1 << 31;
#[inline]
fn sm_update(e: &mut u32, y: u32, limit: u32, dt: &[i32]) {
    let n = *e & 1023;
    let p = (*e >> 10) as i32;
    let target = if y == 1 { (1 << 22) - 1 } else { 0 };
    let np = p + ((((target - p) >> 3) * dt[n as usize]) >> 11);
    *e = ((np.clamp(0, (1 << 22) - 1) as u32) << 10) | if n < limit { n + 1 } else { n };
}
#[inline]
fn sm_p(e: u32) -> i32 {
    ((e >> 20) as i32).clamp(1, 4095)
}

struct Apm {
    t: Vec<u16>,
    idx: usize,
}
impl Apm {
    fn new(n: usize, s: &Shared) -> Self {
        let mut t = vec![0u16; n * 33];
        for i in 0..n {
            for j in 0..33 {
                t[i * 33 + j] = (sq(s, (j as i32 - 16) * 128) * 16) as u16;
            }
        }
        Apm { t, idx: 0 }
    }
    #[inline]
    fn pp(&mut self, pr: i32, cx: usize, s: &Shared) -> i32 {
        let v = st(s, pr) + 2048;
        let lo = (v >> 7) as usize;
        let w = v & 127;
        let base = cx * 33 + lo;
        self.idx = base + ((w >> 6) as usize);
        ((self.t[base] as i32 * (128 - w) + self.t[base + 1] as i32 * w) >> 11).clamp(1, 4095)
    }
    #[inline]
    fn update(&mut self, y: u32) {
        let g = ((y << 16) + (y << 7)) as i32 - 2 * y as i32;
        let v = self.t[self.idx] as i32;
        self.t[self.idx] = (v + ((g - v) >> 7)) as u16;
    }
}

struct Mixer {
    n: usize,
    w: Vec<i32>,
    x: Vec<i32>,
    nx: usize,
    sel: usize,
    pr: i32,
}
impl Mixer {
    fn new(n: usize, ctxs: usize) -> Self {
        Mixer { n, w: vec![(1 << 16) / 4; n * ctxs], x: vec![0; n], nx: 0, sel: 0, pr: 2048 }
    }
    #[inline]
    fn add(&mut self, v: i32) {
        self.x[self.nx] = v;
        self.nx += 1;
    }
    #[inline]
    fn mix(&mut self, ctx: usize, s: &Shared) -> i32 {
        self.sel = ctx * self.n;
        let w = &self.w[self.sel..self.sel + self.n];
        let dot: i64 = self.x[..self.nx].iter().zip(w).map(|(&x, &w)| x as i64 * w as i64).sum();
        self.pr = sq(s, (dot >> 16) as i32);
        self.pr
    }
    #[inline]
    fn update(&mut self, y: u32) {
        let err = (((y as i32) << 12) - self.pr) * 6;
        let w = &mut self.w[self.sel..self.sel + self.n];
        for (w, &x) in w.iter_mut().zip(&self.x[..self.nx]) {
            *w += (x * err + (1 << 9)) >> 10;
        }
        self.nx = 0;
    }
}

const NCTX: usize = 15;

#[inline]
fn hash(a: u32, b: u32) -> u32 {
    let h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77).rotate_left(13);
    h ^ (h >> 15)
}

struct Predictor {
    s: &'static Shared,
    bits: u32,
    t: Vec<Vec<u32>>,
    base: [u32; NCTX],
    idx: [usize; NCTX],
    slot: [usize; NCTX],
    c0: u32,
    bitpos: u32,
    pos: usize,
    buf: Vec<u8>,
    hist: u128,
    word: u32,
    mt: Vec<u32>,
    mbits: u32,
    mptr: usize,
    mlen: usize,
    mbit: u32,
    msm: Vec<u32>,
    msm_idx: usize,
    mx: Mixer,
    mx2: Mixer,
    a1: Apm,
    a2: Apm,
    a3: Apm,
    pr: i32,
}

impl Predictor {
    /// `bits`: log2 of the slots per context table (memory = 15 × 4 × 2^bits bytes).
    fn new(bits: u32, capacity: usize) -> Self {
        let s = shared();
        let mbits = bits.min(22);
        let mut p = Predictor {
            s,
            bits,
            t: (0..NCTX).map(|_| vec![SM_INIT; 1 << bits]).collect(),
            base: [0; NCTX],
            idx: [0; NCTX],
            slot: [0; NCTX],
            c0: 1,
            bitpos: 0,
            pos: 0,
            buf: Vec::with_capacity(capacity),
            hist: 0,
            word: 0,
            mt: vec![0; 1 << mbits],
            mbits,
            mptr: 0,
            mlen: 0,
            mbit: 0,
            msm: vec![SM_INIT; 64],
            msm_idx: usize::MAX,
            mx: Mixer::new(NCTX + 3, 4 * 4 * 256),
            mx2: Mixer::new(NCTX + 3, 256 * 8),
            a1: Apm::new(256, s),
            a2: Apm::new(65536, s),
            a3: Apm::new(65536, s),
            pr: 2048,
        };
        p.byte_contexts();
        p.predict();
        p
    }

    fn byte_contexts(&mut self) {
        let h = self.hist as u64;
        let b = |i: u32| ((h >> (8 * (i - 1))) & 0xff) as u32;
        let lane4 = (self.pos & 3) as u32;
        let lane2 = (self.pos & 1) as u32;
        let sh = 8 * lane4;
        let cur = if lane4 == 0 { 0 } else { (self.hist & ((1u128 << sh) - 1)) as u32 };
        let prevw = ((self.hist >> sh) & 0xffff_ffff) as u32;
        let prev2w = ((self.hist >> (sh + 32)) & 0xffff_ffff) as u32;
        self.base = [
            0,
            hash(1, b(1)),
            hash(2, (h & 0xffff) as u32),
            hash(3, (h & 0xff_ffff) as u32),
            hash(4, (h & 0xffff_ffff) as u32),
            hash(hash(6, (h & 0xffff_ffff) as u32), ((h >> 32) & 0xffff) as u32),
            hash(7, self.word ^ (b(1) << 24)),
            hash(8, b(2) | (b(3) << 8)),
            hash(9, b(4) | (lane4 << 8) | (b(8) << 16)),
            hash(10, b(2) | (b(4) << 8) | (lane2 << 16)),
            hash(11, b(2) | (b(1) << 8) | (lane2 << 16)),
            hash(12, b(4) | (b(3) << 8) | (b(1) << 16) | (lane4 << 24)),
            hash(hash(13, prevw), cur | (lane4 << 24)),
            hash(14, cur | (lane4 << 24) ^ ((prevw >> 24) << 8) ^ ((prev2w >> 24) << 16)),
            hash(hash(15, prevw), prev2w ^ (cur << 3) ^ lane4),
        ];
    }

    fn predict(&mut self) {
        let s = self.s;
        let c0 = self.c0;
        let mask = (1u32 << self.bits) - 1;
        if self.bitpos & 3 == 0 {
            for i in 0..NCTX {
                let h = hash(self.base[i], c0);
                let sl = ((h & mask) & !15) as usize;
                // Entry 0 of a 16-slot bucket is a check tag: a different
                // context reclaims the bucket instead of sharing its stats.
                let tag = (h >> 24) | 0x100;
                let t = &mut self.t[i];
                if t[sl] != tag {
                    t[sl] = tag;
                    t[sl + 1..sl + 16].fill(SM_INIT);
                }
                self.slot[i] = sl;
            }
        }
        let n = self.bitpos & 3;
        let sub = ((1u32 << n) | (c0 & ((1u32 << n) - 1))) as usize;
        for i in 0..NCTX {
            let ix = self.slot[i] + sub;
            self.idx[i] = ix;
            let v = st(s, sm_p(self.t[i][ix]));
            self.mx.add(v);
            self.mx2.add(v);
        }
        self.msm_idx = usize::MAX;
        if self.mlen > 0 {
            let pb = self.buf[self.mptr] as u32 | 0x100;
            if pb >> (8 - self.bitpos) == c0 {
                self.mbit = (pb >> (7 - self.bitpos)) & 1;
                let l = self.mlen.min(31);
                self.msm_idx = l * 2 + self.mbit as usize;
                let v = st(s, sm_p(self.msm[self.msm_idx]));
                let d = if self.mbit == 1 { l as i32 * 64 } else { -(l as i32) * 64 };
                self.mx.add(v);
                self.mx2.add(v);
                self.mx.add(d);
                self.mx2.add(d);
            } else {
                self.mlen = 0;
            }
        }
        if self.msm_idx == usize::MAX {
            for _ in 0..2 {
                self.mx.add(0);
                self.mx2.add(0);
            }
        }
        self.mx.add(256);
        self.mx2.add(256);
        let mb = match self.mlen {
            0 => 0,
            1..=15 => 1,
            16..=31 => 2,
            _ => 3,
        };
        let c1 = (self.hist & 0xff) as usize;
        let c2 = ((self.hist >> 8) & 0xff) as usize;
        let p1 = self.mx.mix((mb * 4 + (self.pos & 3)) * 256 + c0 as usize, s);
        let p2 = self.mx2.mix(c1 * 8 + self.bitpos as usize, s);
        let pm = sq(s, (st(s, p1) + st(s, p2)) >> 1);
        let q1 = self.a1.pp(pm, c0 as usize, s);
        let q2 = self.a2.pp(pm, c0 as usize | (c1 << 8), s);
        let h3 = (c1 ^ (c2 << 3) ^ ((self.pos & 3) << 6)) & 0xff;
        let q3 = self.a3.pp(pm, c0 as usize | (h3 << 8), s);
        self.pr = ((pm * 2 + q1 + q2 * 3 + q3 * 2 + 4) >> 3).clamp(1, 4095);
    }

    fn update(&mut self, y: u32) {
        let dt = &self.s.dt;
        for i in 0..NCTX {
            sm_update(&mut self.t[i][self.idx[i]], y, 255, dt);
        }
        if self.msm_idx != usize::MAX {
            sm_update(&mut self.msm[self.msm_idx], y, 1023, dt);
            if self.mbit != y {
                self.mlen = 0;
            }
        }
        self.mx.update(y);
        self.mx2.update(y);
        self.a1.update(y);
        self.a2.update(y);
        self.a3.update(y);
        self.c0 = (self.c0 << 1) | y;
        self.bitpos += 1;
        if self.bitpos == 8 {
            self.end_byte();
        }
        self.predict();
    }

    fn end_byte(&mut self) {
        let c = (self.c0 & 0xff) as u8;
        self.buf.push(c);
        self.hist = (self.hist << 8) | c as u128;
        self.pos += 1;
        self.c0 = 1;
        self.bitpos = 0;
        let ch = c.to_ascii_lowercase();
        self.word = if ch.is_ascii_alphanumeric() { hash(self.word, ch as u32) } else { 0 };
        const MINLEN: usize = 6;
        if self.mlen > 0 {
            self.mptr += 1;
            self.mlen += 1;
        }
        if self.pos >= MINLEN {
            let h = self.hist as u64;
            let hh = (hash(0x51, (h & 0xffff_ffff) as u32) ^ (((h >> 32) & 0xffff) as u32).wrapping_mul(0x2545_F491)) >> 10;
            let hi = (hh & ((1 << self.mbits) - 1)) as usize;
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
}

/// Table size for a block of `n` bytes: enough slots that buckets rarely clash,
/// capped at 2^22 (about 250 MB per thread).
pub fn bits_for(n: usize) -> u32 {
    let mut b = 18;
    while b < 22 && (1usize << b) < n.saturating_mul(2) {
        b += 1;
    }
    b
}

/// Compress `data`. Returns None when `stop` is set. Adds to `done` as it goes.
pub fn encode(data: &[u8], stop: &AtomicBool, done: &AtomicU64) -> Option<Vec<u8>> {
    let mut p = Predictor::new(bits_for(data.len()), data.len());
    let mut out = Vec::with_capacity(data.len() / 3 + 16);
    let (mut x1, mut x2) = (0u32, 0xffff_ffffu32);
    for (k, &c) in data.iter().enumerate() {
        if k & 0xffff == 0xffff {
            done.fetch_add(0x10000, Ordering::Relaxed);
            if stop.load(Ordering::Relaxed) {
                return None;
            }
        }
        for j in (0..8).rev() {
            let bit = ((c >> j) & 1) as u32;
            let xmid = x1 + ((x2 - x1) >> 12) * p.pr as u32;
            if bit == 1 {
                x2 = xmid
            } else {
                x1 = xmid + 1
            }
            p.update(bit);
            while (x1 ^ x2) & 0xff00_0000 == 0 {
                out.push((x2 >> 24) as u8);
                x1 <<= 8;
                x2 = (x2 << 8) | 255;
            }
        }
    }
    done.fetch_add((data.len() & 0xffff) as u64, Ordering::Relaxed);
    out.extend_from_slice(&x1.to_be_bytes());
    Some(out)
}

/// Decompress `n` bytes made by `encode`. None when `stop` is set.
pub fn decode(z: &[u8], n: usize, stop: &AtomicBool, done: &AtomicU64) -> Option<Vec<u8>> {
    let mut p = Predictor::new(bits_for(n), n);
    let mut i = 0usize;
    let mut next = || {
        let b = *z.get(i).unwrap_or(&0);
        i += 1;
        b as u32
    };
    let (mut x1, mut x2) = (0u32, 0xffff_ffffu32);
    let mut x = 0u32;
    for _ in 0..4 {
        x = (x << 8) | next();
    }
    for k in 0..n {
        if k & 0xffff == 0xffff {
            done.fetch_add(0x10000, Ordering::Relaxed);
            if stop.load(Ordering::Relaxed) {
                return None;
            }
        }
        for _ in 0..8 {
            let xmid = x1 + ((x2 - x1) >> 12) * p.pr as u32;
            let y = if x <= xmid {
                x2 = xmid;
                1
            } else {
                x1 = xmid + 1;
                0
            };
            p.update(y);
            while (x1 ^ x2) & 0xff00_0000 == 0 {
                x1 <<= 8;
                x2 = (x2 << 8) | 255;
                x = (x << 8) | next();
            }
        }
    }
    done.fetch_add((n & 0xffff) as u64, Ordering::Relaxed);
    Some(p.buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let stop = AtomicBool::new(false);
        let done = AtomicU64::new(0);
        let mut data = Vec::new();
        for i in 0..200_000u32 {
            data.extend_from_slice(format!("line {} of {}\n", i % 977, i * 31 % 101).as_bytes());
            data.push((i.wrapping_mul(2_654_435_761) >> 24) as u8);
        }
        for d in [&data[..], &[][..], &[7u8][..]] {
            let z = encode(d, &stop, &done).unwrap();
            assert_eq!(decode(&z, d.len(), &stop, &done).unwrap(), d);
        }
        let z = encode(&data, &stop, &done).unwrap();
        assert!(z.len() < data.len() / 3, "{} of {}", z.len(), data.len());
    }
}
