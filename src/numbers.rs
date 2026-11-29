//! Numbers: arrays and tables of numbers drawn as a chart (a line for a series, a heat map for a
//! grid), from NumPy arrays (.npy, .npz), MATLAB files (.mat, version 5 to 7), netCDF classic
//! files (.nc), Weka tables (.arff), and the numeric columns of CSV files and plain text.
//!
//! Every reader only reads: NumPy arrays of Python objects are never unpickled, and nothing in
//! a file is run. Files are untrusted, so every size a header declares is checked against what
//! is there and against the limits below before anything is read or allocated.

use crate::sheets::{Book, Sheet};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// The most array data read to draw one chart; past it only the first part is drawn.
const MAX_READ: u64 = 256 << 20;
/// Points kept per line: longer series are drawn as the low and high of each stretch.
const BUCKETS: usize = 2000;
/// The heat map's largest side, in cells: larger grids are averaged down.
const GRID: usize = 512;
/// The most series drawn as lines; a grid with more rows and columns is a heat map.
const MAX_SERIES: usize = 8;
/// How many variables or arrays are listed.
const MAX_VARS: usize = 2000;
/// Largest ARFF file read (it's text, read whole).
const MAX_TEXT: u64 = 32 << 20;

/// A line on a chart: for each point, the lowest and highest value in its stretch (the same
/// value when every point is kept). NaN marks a gap.
#[derive(Debug, Clone)]
pub struct Series {
    pub name: String,
    pub lo: Vec<f32>,
    pub hi: Vec<f32>,
}

/// What's drawn.
#[derive(Debug, Clone)]
pub enum Plot {
    /// Lines over a shared x axis.
    Lines { xs: Vec<f64>, x_name: String, series: Vec<Series>, note: Option<String> },
    /// A grid of values, `w` × `h` cells (averaged down from `rows` × `cols`), row 0 at the top.
    Heat { w: usize, h: usize, v: Vec<f32>, min: f32, max: f32, rows: usize, cols: usize, x_name: String, y_name: String, note: Option<String> },
    /// A sampler instrument's key map: which keys and velocities each sample plays.
    Keys { regions: Vec<crate::music::KeyRegion>, note: Option<String> },
}

impl Plot {
    pub fn note(&self) -> Option<&str> {
        match self {
            Plot::Lines { note, .. } | Plot::Heat { note, .. } | Plot::Keys { note, .. } => note.as_deref(),
        }
    }

    /// The range of every value drawn.
    pub fn range(&self) -> (f32, f32) {
        match self {
            Plot::Lines { series, .. } => {
                let lo = series.iter().flat_map(|s| s.lo.iter()).copied().filter(|v| v.is_finite()).fold(f32::INFINITY, f32::min);
                let hi = series.iter().flat_map(|s| s.hi.iter()).copied().filter(|v| v.is_finite()).fold(f32::NEG_INFINITY, f32::max);
                (lo, hi)
            }
            Plot::Heat { min, max, .. } => (*min, *max),
            Plot::Keys { .. } => (0.0, 127.0),
        }
    }

    /// A small picture of the chart, for tiles and thumbnails: RGBA, `w` × `h`.
    pub fn picture(&self, w: usize, h: usize) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        for c in px.chunks_exact_mut(4) {
            c.copy_from_slice(&[24, 28, 34, 255]);
        }
        match self {
            Plot::Heat { w: gw, h: gh, v, min, max, .. } => {
                for y in 0..h {
                    for x in 0..w {
                        let val = v[(y * gh / h).min(gh - 1) * gw + (x * gw / w).min(gw - 1)];
                        let c = if val.is_finite() { viridis(norm(val, *min, *max)) } else { [24, 28, 34] };
                        px[(y * w + x) * 4..][..3].copy_from_slice(&c);
                    }
                }
            }
            Plot::Keys { regions, .. } => {
                let lo = regions.iter().map(|r| r.keys.0).min().unwrap_or(0) as usize;
                let hi = regions.iter().map(|r| r.keys.1).max().unwrap_or(127) as usize;
                let span = (hi - lo + 1).max(1);
                for (i, r) in regions.iter().enumerate() {
                    let c = if r.missing { [222, 90, 100] } else { SERIES[i % SERIES.len()] };
                    let x0 = (r.keys.0 as usize - lo) * w / span;
                    let x1 = ((r.keys.1 as usize - lo + 1) * w / span).max(x0 + 1).min(w);
                    let y0 = (127 - r.vels.1 as usize) * h / 128;
                    let y1 = ((128 - r.vels.0 as usize) * h / 128).max(y0 + 1).min(h);
                    for y in y0..y1 {
                        for x in x0..x1 {
                            let edge = x == x0 || y == y0;
                            px[(y * w + x) * 4..][..3].copy_from_slice(&if edge { [24, 28, 34] } else { c });
                        }
                    }
                }
            }
            Plot::Lines { series, .. } => {
                let (lo, hi) = self.range();
                if !(lo.is_finite() && hi.is_finite()) {
                    return px;
                }
                let pad = (h / 10).max(1);
                let ih = h.saturating_sub(2 * pad).max(1);
                for (si, s) in series.iter().enumerate() {
                    let c = SERIES[si % SERIES.len()];
                    let n = s.lo.len().max(1);
                    let mut last: Option<usize> = None;
                    for x in 0..w {
                        let i = (x * n / w).min(n - 1);
                        let (a, b) = (s.lo[i], s.hi[i]);
                        if !a.is_finite() {
                            last = None;
                            continue;
                        }
                        let ya = pad + ih - 1 - (norm(a, lo, hi) * (ih - 1) as f32) as usize;
                        let yb = pad + ih - 1 - (norm(b, lo, hi) * (ih - 1) as f32) as usize;
                        let (mut y0, mut y1) = (ya.min(yb), ya.max(yb));
                        if let Some(l) = last {
                            y0 = y0.min(l);
                            y1 = y1.max(l);
                        }
                        for y in y0..=y1.min(h - 1) {
                            px[(y * w + x) * 4..][..3].copy_from_slice(&c);
                        }
                        last = Some(ya);
                    }
                }
            }
        }
        px
    }
}

/// Line colours, in order.
pub const SERIES: [[u8; 3]; 8] = [[86, 156, 233], [240, 143, 64], [92, 186, 120], [222, 90, 100], [170, 120, 220], [70, 190, 200], [220, 190, 70], [200, 120, 170]];

fn norm(v: f32, lo: f32, hi: f32) -> f32 {
    if hi > lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.5 }
}

/// The viridis colour scale (dark blue → green → yellow), for heat maps: even steps of value
/// look like even steps of brightness, and it reads in greyscale and for colour-blind eyes.
pub fn viridis(t: f32) -> [u8; 3] {
    const STOPS: [[f32; 3]; 9] = [
        [68.0, 1.0, 84.0],
        [71.0, 44.0, 122.0],
        [59.0, 81.0, 139.0],
        [44.0, 113.0, 142.0],
        [33.0, 144.0, 141.0],
        [39.0, 173.0, 129.0],
        [92.0, 200.0, 99.0],
        [170.0, 220.0, 50.0],
        [253.0, 231.0, 37.0],
    ];
    let t = t.clamp(0.0, 1.0) * 8.0;
    let i = (t as usize).min(7);
    let f = t - i as f32;
    let (a, b) = (STOPS[i], STOPS[i + 1]);
    [0, 1, 2].map(|k| (a[k] + (b[k] - a[k]) * f) as u8)
}

/// Which view a preview opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Chart,
    Table,
    Text,
}

/// A file of numbers, read.
#[derive(Debug, Clone)]
pub struct Data {
    pub plot: Option<Plot>,
    /// Its variables or arrays, or its rows (ARFF, text).
    pub book: Option<Book>,
    /// The text itself, for plain text files of numbers.
    pub text: Option<(String, bool)>,
    pub facts: Vec<(&'static str, String)>,
    /// Why nothing is drawn, when nothing is.
    pub note: Option<String>,
    pub first: Tab,
}

impl Data {
    fn new(facts: Vec<(&'static str, String)>) -> Data {
        Data { plot: None, book: None, text: None, facts, note: None, first: Tab::Chart }
    }
}

/// Whether a file's first bytes are one of the files read here, whatever its name.
pub fn signed(head: &[u8]) -> bool {
    head.starts_with(b"\x93NUMPY")
        || head.starts_with(b"PK\x03\x04")
        || head.starts_with(b"MATLAB 5.0 MAT-file")
        || head.starts_with(b"MATLAB 7.")
        || is_netcdf(head)
        || head.starts_with(b"\x89HDF\r\n\x1a\n")
        || crate::formats::is_text(head) && String::from_utf8_lossy(head).to_ascii_lowercase().contains("@relation")
}

fn is_netcdf(head: &[u8]) -> bool {
    head.len() >= 4 && &head[..3] == b"CDF" && matches!(head[3], 1 | 2 | 5)
}

/// Read a file of numbers. Runs on worker threads.
pub fn read(path: &Path) -> Result<Data, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let mut f = std::fs::File::open(path).map_err(|e| format!("Couldn't open it: {e}"))?;
    let mut head = [0u8; 128];
    let n = read_up_to(&mut f, &mut head)?;
    let head = &head[..n];
    f.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    if head.starts_with(b"\x93NUMPY") {
        return read_npy(f);
    }
    if name.ends_with(".npz") {
        return read_npz(f);
    }
    if head.starts_with(b"MATLAB ") {
        return read_mat(f);
    }
    if is_netcdf(head) {
        return read_netcdf(f);
    }
    if head.starts_with(b"\x89HDF\r\n\x1a\n") {
        let mut d = Data::new(vec![("Format", "netCDF-4 (HDF5)".into())]);
        d.note = Some("This is a netCDF-4 file, which is stored as HDF5. Filescape reads netCDF classic files only, so its variables aren't listed.".into());
        return Ok(d);
    }
    if name.ends_with(".arff") {
        return read_arff(path);
    }
    Err("Not a file of numbers Filescape reads.".into())
}

fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> Result<usize, String> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("Couldn't read it: {e}")),
        }
    }
    Ok(n)
}

// ---------------------------------------------------------------------------------------------
// Element types and the drawing accumulator.

/// How one number is stored.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Num {
    Bool,
    I(u8),
    U(u8),
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Dt {
    num: Num,
    big: bool,
}

impl Dt {
    fn size(&self) -> usize {
        match self.num {
            Num::Bool => 1,
            Num::I(n) | Num::U(n) | Num::F(n) => n as usize,
        }
    }

    fn get(&self, b: &[u8]) -> f64 {
        macro_rules! int {
            ($t:ty) => {{
                let a = b[..std::mem::size_of::<$t>()].try_into().unwrap();
                (if self.big { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) }) as f64
            }};
        }
        match self.num {
            Num::Bool => (b[0] != 0) as u8 as f64,
            Num::I(1) => b[0] as i8 as f64,
            Num::U(1) => b[0] as f64,
            Num::I(2) => int!(i16),
            Num::U(2) => int!(u16),
            Num::I(4) => int!(i32),
            Num::U(4) => int!(u32),
            Num::I(8) => int!(i64),
            Num::U(8) => int!(u64),
            Num::F(2) => half(if self.big { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) }) as f64,
            Num::F(4) => int!(f32),
            Num::F(8) => int!(f64),
            _ => f64::NAN,
        }
    }

    fn word(&self) -> &'static str {
        match self.num {
            Num::Bool => "true/false",
            Num::I(1) => "int8",
            Num::I(2) => "int16",
            Num::I(4) => "int32",
            Num::I(8) => "int64",
            Num::U(1) => "uint8",
            Num::U(2) => "uint16",
            Num::U(4) => "uint32",
            Num::U(8) => "uint64",
            Num::F(2) => "float16",
            Num::F(4) => "float32",
            Num::F(8) => "float64",
            _ => "numbers",
        }
    }
}

/// A half-precision float's value.
fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let frac = (h & 0x3ff) as f32;
    match exp {
        0 => sign * frac * 2f32.powi(-24),
        31 if frac == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + frac / 1024.0) * 2f32.powi(exp - 15),
    }
}

/// How a run of elements maps onto a grid of `rows` × `cols`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Order {
    /// Row after row (C, NumPy's default, netCDF).
    Rows,
    /// Column after column (Fortran, MATLAB).
    Cols,
    /// Rows of pixels with `n` channels each: only the first channel is drawn.
    Channels(usize),
}

/// What a grid of values is drawn as.
enum Shape {
    /// Each row (or each column, when `by_col`) is a line.
    Lines { by_col: bool, count: usize, len: usize, lo: Vec<f32>, hi: Vec<f32> },
    Heat { gw: usize, gh: usize, sum: Vec<f64>, cnt: Vec<u32> },
}

/// Gathers a grid's values as they're read, into what's drawn: lines for few rows or columns,
/// a heat map for more. Also keeps the range and mean for the details.
struct Acc {
    rows: usize,
    cols: usize,
    order: Order,
    shape: Shape,
    k: usize,
    min: f64,
    max: f64,
    sum: f64,
    seen: u64,
    missing: u64,
    /// Values to treat as missing (a netCDF fill value), and a scale and offset to apply.
    fill: Option<f64>,
    scale: (f64, f64),
}

impl Acc {
    fn new(rows: usize, cols: usize, order: Order) -> Acc {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let shape = if rows <= MAX_SERIES || cols <= MAX_SERIES && rows >= 16 {
            // Few rows: each row is a line along the columns; few columns: each column a line.
            let by_col = rows > MAX_SERIES;
            let (count, len) = if by_col { (cols, rows) } else { (rows, cols) };
            let b = len.min(BUCKETS);
            Shape::Lines { by_col, count, len, lo: vec![f32::INFINITY; count * b], hi: vec![f32::NEG_INFINITY; count * b] }
        } else {
            let (gw, gh) = (cols.min(GRID), rows.min(GRID));
            Shape::Heat { gw, gh, sum: vec![0.0; gw * gh], cnt: vec![0; gw * gh] }
        };
        Acc { rows, cols, order, shape, k: 0, min: f64::INFINITY, max: f64::NEG_INFINITY, sum: 0.0, seen: 0, missing: 0, fill: None, scale: (1.0, 0.0) }
    }

    /// How many elements the grid takes from the stream (more than rows × cols with channels).
    fn wanted(&self) -> usize {
        let n = self.rows * self.cols;
        match self.order {
            Order::Channels(c) => n * c,
            _ => n,
        }
    }

    fn push(&mut self, v: f64) {
        let k = self.k;
        self.k += 1;
        let (r, c) = match self.order {
            Order::Rows => (k / self.cols, k % self.cols),
            Order::Cols => (k % self.rows, k / self.rows),
            Order::Channels(n) => {
                if k % n != 0 {
                    return;
                }
                let p = k / n;
                (p / self.cols, p % self.cols)
            }
        };
        if r >= self.rows || c >= self.cols {
            return;
        }
        if self.fill.is_some_and(|f| v == f) || !v.is_finite() || v.abs() > 9.0e36 {
            self.missing += 1;
            return;
        }
        let v = v * self.scale.0 + self.scale.1;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.sum += v;
        self.seen += 1;
        match &mut self.shape {
            Shape::Lines { by_col, len, lo, hi, .. } => {
                let (s, i) = if *by_col { (c, r) } else { (r, c) };
                let b = (*len).min(BUCKETS);
                let j = s * b + i * b / *len;
                lo[j] = lo[j].min(v as f32);
                hi[j] = hi[j].max(v as f32);
            }
            Shape::Heat { gw, gh, sum, cnt } => {
                let j = (r * *gh / self.rows) * *gw + c * *gw / self.cols;
                sum[j] += v;
                cnt[j] += 1;
            }
        }
    }

    /// Read `dt` elements from `r` until the grid is full, the stream ends, or the read limit.
    fn fill_from(&mut self, r: &mut impl Read, dt: Dt) -> Result<(), String> {
        let size = dt.size();
        let want = self.wanted() as u64;
        let limit = (MAX_READ / size as u64).min(want);
        let mut buf = vec![0u8; (64 << 10) / size * size];
        let mut got = 0u64;
        while got < limit {
            let take = ((limit - got) as usize * size).min(buf.len());
            let n = read_up_to(r, &mut buf[..take])?;
            for e in buf[..n - n % size].chunks_exact(size) {
                self.push(dt.get(e));
            }
            got += (n / size) as u64;
            if n < take {
                break;
            }
        }
        Ok(())
    }

    /// The read values' range, mean and gaps, for the details.
    fn facts(&self, facts: &mut Vec<(&'static str, String)>) {
        if self.seen > 0 {
            facts.push(("Range", format!("{} to {}", num(self.min), num(self.max))));
            facts.push(("Mean", num(self.sum / self.seen as f64)));
        }
        if self.missing > 0 {
            facts.push(("Missing", format!("{} values (not a number, or the file's fill value)", group(self.missing))));
        }
    }

    fn plot(self, names: &dyn Fn(usize) -> String, x_name: &str, y_name: &str, mut note: Option<String>) -> Option<Plot> {
        if self.seen == 0 {
            return None;
        }
        if (self.k as u64) < self.wanted() as u64 {
            let part = format!("Only the first {} values were read", group(self.k as u64));
            note = Some(match note {
                Some(n) => format!("{n}. {part}."),
                None => format!("{part}."),
            });
        }
        match self.shape {
            Shape::Lines { by_col, count, len, lo, hi } => {
                let b = len.min(BUCKETS);
                let series = (0..count)
                    .map(|s| {
                        let fix = |v: &[f32], bad: f32| v[s * b..(s + 1) * b].iter().map(|&x| if x == bad { f32::NAN } else { x }).collect::<Vec<_>>();
                        Series { name: names(s), lo: fix(&lo, f32::INFINITY), hi: fix(&hi, f32::NEG_INFINITY) }
                    })
                    .collect();
                let xs = (0..b).map(|i| (i as f64 * len as f64 / b as f64).floor()).collect();
                let _ = by_col;
                Some(Plot::Lines { xs, x_name: x_name.into(), series, note })
            }
            Shape::Heat { gw, gh, sum, cnt } => {
                let v: Vec<f32> = sum.iter().zip(&cnt).map(|(s, &c)| if c > 0 { (s / c as f64) as f32 } else { f32::NAN }).collect();
                let min = v.iter().copied().filter(|x| x.is_finite()).fold(f32::INFINITY, f32::min);
                let max = v.iter().copied().filter(|x| x.is_finite()).fold(f32::NEG_INFINITY, f32::max);
                Some(Plot::Heat { w: gw, h: gh, v, min, max, rows: self.rows, cols: self.cols, x_name: x_name.into(), y_name: y_name.into(), note })
            }
        }
    }
}

/// A number for the details: short, and without float noise.
pub fn num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        let s = group(v.abs() as u64);
        return if v < 0.0 { format!("-{s}") } else { s };
    }
    let a = v.abs();
    if a != 0.0 && !(1e-4..1e7).contains(&a) {
        return format!("{v:.4e}");
    }
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A count with thousands separators.
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A shape in words: "1,000 × 3".
fn dims(shape: &[u64]) -> String {
    if shape.is_empty() {
        return "a single value".into();
    }
    shape.iter().map(|&d| group(d)).collect::<Vec<_>>().join(" × ")
}

/// How a shape is drawn: the grid taken from it (rows, cols), the order, and a note when that
/// is only part of it. `col_major` for Fortran order and MATLAB.
fn grid_of(shape: &[u64], col_major: bool) -> Option<(usize, usize, Order, Option<String>)> {
    let total: u64 = shape.iter().product();
    if total < 2 || shape.iter().any(|&d| d > u32::MAX as u64) {
        return None;
    }
    let s: Vec<usize> = shape.iter().map(|&d| d as usize).collect();
    let order = if col_major { Order::Cols } else { Order::Rows };
    Some(match s.len() {
        1 => (1, s[0], Order::Rows, None),
        2 => (s[0], s[1], order, None),
        // A picture: height × width × channels.
        3 if !col_major && matches!(s[2], 1 | 3 | 4) && s[0] > 8 && s[1] > 8 => (s[0], s[1], Order::Channels(s[2]), (s[2] > 1).then(|| format!("Channel 1 of {}", s[2]))),
        _ if col_major => {
            let slices: usize = s[2..].iter().product();
            (s[0], s[1], Order::Cols, Some(format!("The first of {} slices", group(slices as u64))))
        }
        n => {
            let slices: usize = s[..n - 2].iter().product();
            (s[n - 2], s[n - 1], Order::Rows, Some(format!("The first of {} slices", group(slices as u64))))
        }
    })
}

fn row_names(prefix: &'static str) -> impl Fn(usize) -> String {
    move |i| format!("{prefix} {}", i + 1)
}

/// Draw `shape` elements of `dt` from `r`.
fn draw(r: &mut impl Read, dt: Dt, shape: &[u64], col_major: bool, facts: &mut Vec<(&'static str, String)>, tweak: impl FnOnce(&mut Acc)) -> Result<Option<Plot>, String> {
    let Some((rows, cols, order, note)) = grid_of(shape, col_major) else { return Ok(None) };
    let mut acc = Acc::new(rows, cols, order);
    tweak(&mut acc);
    acc.fill_from(r, dt)?;
    acc.facts(facts);
    let by_col = matches!(acc.shape, Shape::Lines { by_col: true, .. });
    let (x, y) = if rows == 1 { ("Index", "") } else { ("Column", "Row") };
    let names: Box<dyn Fn(usize) -> String> = if rows == 1 { Box::new(|_| "Values".to_string()) } else if by_col { Box::new(row_names("Column")) } else { Box::new(row_names("Row")) };
    Ok(acc.plot(&*names, if by_col { "Row" } else { x }, y, note))
}

// ---------------------------------------------------------------------------------------------
// NumPy.

struct NpyHead {
    dt: Result<Dt, String>,
    fortran: bool,
    shape: Vec<u64>,
}

/// What a NumPy dtype string is: a type to read, or why not.
fn npy_dtype(descr: &str) -> Result<Dt, String> {
    let b = descr.as_bytes();
    if b.len() < 2 {
        return Err(format!("type {descr}"));
    }
    let (big, rest) = match b[0] {
        b'<' | b'|' | b'=' => (false, &descr[1..]),
        b'>' => (true, &descr[1..]),
        _ => (false, descr),
    };
    let (kind, n) = rest.split_at(1);
    let n: u8 = n.parse().unwrap_or(0);
    let num = match (kind, n) {
        ("b", 1) => Num::Bool,
        ("i", 1 | 2 | 4 | 8) => Num::I(n),
        ("u", 1 | 2 | 4 | 8) => Num::U(n),
        ("f", 2 | 4 | 8) => Num::F(n),
        ("O", _) => return Err("Python objects, which Filescape never unpickles".into()),
        ("U", _) => return Err("text".into()),
        ("S", _) | ("a", _) => return Err("bytes".into()),
        ("c", _) => return Err("complex numbers".into()),
        ("M", _) | ("m", _) => return Err("dates and times".into()),
        _ => return Err(format!("type {descr}")),
    };
    Ok(Dt { num, big })
}

/// Parse a .npy header from `r`, leaving it at the start of the data.
fn npy_head(r: &mut impl Read) -> Result<NpyHead, String> {
    let mut pre = [0u8; 10];
    if read_up_to(r, &mut pre)? < 10 || !pre.starts_with(b"\x93NUMPY") {
        return Err("Not a NumPy array.".into());
    }
    let len = if pre[6] == 1 {
        u16::from_le_bytes([pre[8], pre[9]]) as usize
    } else {
        let mut more = [0u8; 2];
        read_up_to(r, &mut more)?;
        u32::from_le_bytes([pre[8], pre[9], more[0], more[1]]) as usize
    };
    if len > 1 << 20 {
        return Err("The array's header is too long.".into());
    }
    let mut h = vec![0u8; len];
    if read_up_to(r, &mut h)? < len {
        return Err("The file ends inside its header.".into());
    }
    let h = String::from_utf8_lossy(&h);
    let value = |key: &str| h.find(&format!("'{key}'")).map(|i| h[i + key.len() + 2..].trim_start().trim_start_matches(':').trim_start().to_string());
    let descr_v = value("descr").ok_or("The array's header has no type.")?;
    let dt = match descr_v.strip_prefix('\'') {
        Some(q) => npy_dtype(q.split('\'').next().unwrap_or_default()),
        None => Err("records with named fields".into()),
    };
    let fortran = value("fortran_order").is_some_and(|v| v.starts_with("True"));
    let shape_v = value("shape").ok_or("The array's header has no shape.")?;
    let inner = shape_v.trim_start_matches('(').split(')').next().unwrap_or_default();
    let shape = inner.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| s.trim_end_matches('L').parse::<u64>().map_err(|_| "The array's shape is damaged.".to_string())).collect::<Result<Vec<_>, _>>()?;
    Ok(NpyHead { dt, fortran, shape })
}

fn type_word(h: &NpyHead) -> String {
    match &h.dt {
        Ok(dt) => dt.word().into(),
        Err(why) => why.split(',').next().unwrap_or_default().to_string(),
    }
}

fn read_npy(f: std::fs::File) -> Result<Data, String> {
    let mut r = BufReader::new(f);
    let h = npy_head(&mut r)?;
    let mut facts = vec![("Array", format!("{}, {}", type_word(&h), dims(&h.shape)))];
    if h.shape.len() > 1 {
        facts.push(("Order", if h.fortran { "Column by column (Fortran)" } else { "Row by row (C)" }.into()));
    }
    let mut d = Data::new(Vec::new());
    match h.dt {
        Ok(dt) if h.shape.is_empty() => {
            let mut b = [0u8; 8];
            read_up_to(&mut r, &mut b[..dt.size()])?;
            facts.push(("Value", num(dt.get(&b))));
            d.note = Some("This array holds a single value.".into());
        }
        Ok(dt) => {
            d.plot = draw(&mut r, dt, &h.shape, h.fortran, &mut facts, |_| {})?;
            if d.plot.is_none() {
                d.note = Some("There's nothing to draw: the array is empty or holds one value.".into());
            }
        }
        Err(why) => d.note = Some(format!("This array holds {why}, so there's no chart.")),
    }
    d.facts = facts;
    Ok(d)
}

fn read_npz(f: std::fs::File) -> Result<Data, String> {
    let mut zip = zip::ZipArchive::new(BufReader::new(f)).map_err(|e| format!("Couldn't read it as a NumPy archive: {e}"))?;
    let mut rows = Vec::new();
    // The array drawn: the largest one that can be.
    let mut best: Option<(usize, u64)> = None;
    let mut compressed = false;
    for i in 0..zip.len().min(MAX_VARS) {
        let Ok(mut e) = zip.by_index(i) else { continue };
        let name = e.name().map(|n| n.to_string()).unwrap_or_default();
        if !name.ends_with(".npy") {
            continue;
        }
        compressed |= e.compression() != zip::CompressionMethod::Stored;
        let size = e.size();
        let Ok(h) = npy_head(&mut e) else {
            rows.push(vec![name.trim_end_matches(".npy").to_string(), "?".into(), "?".into(), crate::scan::human(size)]);
            continue;
        };
        let n: u64 = h.shape.iter().product();
        if h.dt.is_ok() && n >= 2 && best.is_none_or(|(_, m)| n > m) {
            best = Some((i, n));
        }
        rows.push(vec![name.trim_end_matches(".npy").to_string(), type_word(&h), dims(&h.shape), crate::scan::human(size)]);
    }
    if rows.is_empty() {
        return Err("This archive holds no NumPy arrays.".into());
    }
    let mut d = Data::new(vec![("Arrays", group(rows.len() as u64)), ("Stored", if compressed { "Compressed (savez_compressed)" } else { "Uncompressed (savez)" }.into())]);
    if let Some((i, _)) = best {
        let mut e = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = e.name().map(|n| n.trim_end_matches(".npy").to_string()).unwrap_or_default();
        let h = npy_head(&mut e)?;
        if let Ok(dt) = h.dt {
            let mut facts = vec![("Drawn", format!("{name}: {}, {}", dt.word(), dims(&h.shape)))];
            d.plot = draw(&mut e, dt, &h.shape, h.fortran, &mut facts, |_| {})?;
            d.facts.extend(facts);
        }
    } else {
        d.note = Some("None of its arrays hold numbers to draw.".into());
        d.first = Tab::Table;
    }
    let size = (rows.len(), 4);
    d.book = Some(Book { sheets: vec![Sheet { name: "Arrays".into(), rows, size, heads: vec!["Name".into(), "Type".into(), "Shape".into(), "Size".into()], rows_known: true, bytes: None }], total: 1, noun: "tables", facts: Vec::new() });
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// MATLAB (version 5 to 7; 7.3 files are HDF5 and only their header is read).

const MAT_CLASSES: [&str; 16] = ["?", "cell array", "struct", "object", "text", "sparse", "double", "single", "int8", "uint8", "int16", "uint16", "int32", "uint32", "int64", "uint64"];

/// A MATLAB storage type's element type.
fn mat_dt(t: u32, big: bool) -> Option<Dt> {
    let num = match t {
        1 => Num::I(1),
        2 => Num::U(1),
        3 => Num::I(2),
        4 => Num::U(2),
        5 => Num::I(4),
        6 => Num::U(4),
        7 => Num::F(4),
        9 => Num::F(8),
        12 => Num::I(8),
        13 => Num::U(8),
        _ => return None,
    };
    Some(Dt { num, big })
}

struct MatReader<'a> {
    b: &'a [u8],
    big: bool,
}

impl<'a> MatReader<'a> {
    fn u32(&self, at: usize) -> Option<u32> {
        let a: [u8; 4] = self.b.get(at..at + 4)?.try_into().ok()?;
        Some(if self.big { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) })
    }

    /// The data element at `at`: its type, its bytes, and where the next one starts.
    fn element(&self, at: usize) -> Option<(u32, &'a [u8], usize)> {
        let t = self.u32(at)?;
        if t >> 16 != 0 {
            // The small element format: type and size share the first word, data in the second.
            let (ty, n) = (t & 0xffff, (t >> 16) as usize);
            let b: &'a [u8] = self.b;
            return Some((ty, b.get(at + 4..at + 4 + n.min(4))?, at + 8));
        }
        let n = self.u32(at + 4)? as usize;
        let b: &'a [u8] = self.b;
        let data = b.get(at + 8..at.checked_add(8)?.checked_add(n)?)?;
        Some((t, data, at + 8 + n.div_ceil(8) * 8))
    }
}

/// One variable: what it is, and where its numbers are.
struct MatVar<'a> {
    name: String,
    class: u8,
    dims: Vec<u64>,
    complex: bool,
    logical: bool,
    real: Option<(u32, &'a [u8])>,
}

fn mat_var<'a>(m: &MatReader<'a>, body: &'a [u8]) -> Option<MatVar<'a>> {
    let r = MatReader { b: body, big: m.big };
    let (_, flags, next) = r.element(0)?;
    let f0 = MatReader { b: flags, big: m.big }.u32(0)?;
    let class = (f0 & 0xff) as u8;
    let (_, dimb, next) = r.element(next)?;
    let dims = (0..dimb.len() / 4).filter_map(|i| MatReader { b: dimb, big: m.big }.u32(i * 4)).map(|d| d as i32 as i64 as u64).collect();
    let (_, nameb, next) = r.element(next)?;
    let name = String::from_utf8_lossy(nameb).trim_end_matches('\0').to_string();
    let real = if (6..=15).contains(&class) || class == 4 { r.element(next).map(|(t, d, _)| (t, d)) } else { None };
    Some(MatVar { name, class, dims, complex: f0 & 0x800 != 0, logical: f0 & 0x200 != 0, real })
}

fn read_mat(mut f: std::fs::File) -> Result<Data, String> {
    let mut head = [0u8; 128];
    if read_up_to(&mut f, &mut head)? < 128 {
        return Err("The file is too short to be a MATLAB file.".into());
    }
    let text = String::from_utf8_lossy(&head[..116]).trim_end_matches(['\0', ' ']).to_string();
    let mut facts = Vec::new();
    for part in text.split(", ") {
        if let Some(p) = part.strip_prefix("Platform: ") {
            facts.push(("Saved on", p.trim().to_string()));
        } else if let Some(c) = part.strip_prefix("Created on: ") {
            facts.push(("Created", c.trim().to_string()));
        } else if part.starts_with("MATLAB") {
            facts.push(("Format", part.trim().to_string()));
        }
    }
    if text.starts_with("MATLAB 7.3") {
        let mut d = Data::new(facts);
        d.note = Some("MATLAB 7.3 files are stored as HDF5, which Filescape doesn't read, so its variables aren't listed.".into());
        return Ok(d);
    }
    let big = &head[126..128] == b"MI";
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    if size > MAX_READ * 4 {
        let mut d = Data::new(facts);
        d.note = Some(format!("This MATLAB file is too big to read ({}).", crate::scan::human(size)));
        return Ok(d);
    }
    let mut all = Vec::new();
    f.read_to_end(&mut all).map_err(|e| format!("Couldn't read it: {e}"))?;
    let top = MatReader { b: &all, big };
    let mut rows = Vec::new();
    // Compressed variables are unpacked one at a time; the one drawn is kept.
    let mut best: Option<(Vec<u8>, u64)> = None;
    let mut at = 0;
    while rows.len() < MAX_VARS {
        let Some((t, data, next)) = top.element(at) else { break };
        at = next;
        let owned;
        let body: &[u8] = match t {
            14 => data,
            15 => {
                let mut out = Vec::new();
                let _ = flate2::read::ZlibDecoder::new(data).take(MAX_READ).read_to_end(&mut out);
                // The unpacked element is itself a matrix: skip its tag.
                let inner = MatReader { b: &out, big };
                match inner.element(0) {
                    Some((14, body, _)) => owned = body.to_vec(),
                    _ => continue,
                }
                &owned
            }
            _ => continue,
        };
        let Some(v) = mat_var(&top, body) else { continue };
        let n: u64 = v.dims.iter().product();
        let class = MAT_CLASSES.get(v.class as usize).copied().unwrap_or("?");
        let class = if v.logical { "logical" } else { class };
        let mut value = String::new();
        if let Some((st, d)) = v.real {
            if v.class == 4 {
                value = match st {
                    4 | 17 => String::from_utf16_lossy(&d.chunks_exact(2).map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect::<Vec<_>>()),
                    _ => String::from_utf8_lossy(d).into_owned(),
                };
                if value.chars().count() > 80 {
                    value = value.chars().take(80).collect::<String>() + "…";
                }
            } else if let Some(dt) = mat_dt(st, big) {
                if n == 1 && d.len() >= dt.size() {
                    value = num(dt.get(d));
                } else if n >= 2 && !v.complex && best.as_ref().is_none_or(|(_, m)| n > *m) {
                    best = Some((body.to_vec(), n));
                }
            }
        }
        let kind = if v.complex { format!("{class} (complex)") } else { class.to_string() };
        rows.push(vec![v.name, kind, dims(&v.dims), value]);
    }
    if rows.is_empty() {
        return Err("No variables could be read from this MATLAB file.".into());
    }
    facts.push(("Variables", group(rows.len() as u64)));
    let mut d = Data::new(facts);
    match best {
        Some((body, _)) => {
            if let Some(v) = mat_var(&top, &body) {
                if let Some((st, raw)) = v.real {
                    if let Some(dt) = mat_dt(st, big) {
                        let mut facts = vec![("Drawn", format!("{}: {}, {}", v.name, MAT_CLASSES.get(v.class as usize).unwrap_or(&"?"), dims(&v.dims)))];
                        d.plot = draw(&mut &raw[..], dt, &v.dims, true, &mut facts, |_| {})?;
                        d.facts.extend(facts);
                    }
                }
            }
        }
        None => {
            d.note = Some("None of its variables are arrays of numbers to draw.".into());
            d.first = Tab::Table;
        }
    }
    let size = (rows.len(), 4);
    d.book = Some(Book { sheets: vec![Sheet { name: "Variables".into(), rows, size, heads: vec!["Name".into(), "Class".into(), "Size".into(), "Value".into()], rows_known: true, bytes: None }], total: 1, noun: "tables", facts: Vec::new() });
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// netCDF classic (CDF-1), 64-bit offset (CDF-2) and CDF-5.

#[derive(Debug)]
struct NcAttr {
    name: String,
    ty: u32,
    text: String,
    nums: Vec<f64>,
}

#[derive(Debug)]
struct NcVar {
    name: String,
    dims: Vec<usize>,
    attrs: Vec<NcAttr>,
    ty: u32,
    vsize: u64,
    begin: u64,
}

const NC_TYPES: [&str; 12] = ["?", "byte", "char", "short", "int", "float", "double", "ubyte", "ushort", "uint", "int64", "uint64"];

fn nc_dt(t: u32) -> Option<Dt> {
    let num = match t {
        1 => Num::I(1),
        3 => Num::I(2),
        4 => Num::I(4),
        5 => Num::F(4),
        6 => Num::F(8),
        7 => Num::U(1),
        8 => Num::U(2),
        9 => Num::U(4),
        10 => Num::I(8),
        11 => Num::U(8),
        _ => return None,
    };
    Some(Dt { num, big: true })
}

struct NcHead<'a> {
    b: &'a [u8],
    at: usize,
    v5: bool,
}

impl NcHead<'_> {
    fn u32(&mut self) -> Result<u32, String> {
        let a: [u8; 4] = self.b.get(self.at..self.at + 4).ok_or("The netCDF header ends early.")?.try_into().unwrap();
        self.at += 4;
        Ok(u32::from_be_bytes(a))
    }
    fn u64(&mut self) -> Result<u64, String> {
        let a: [u8; 8] = self.b.get(self.at..self.at + 8).ok_or("The netCDF header ends early.")?.try_into().unwrap();
        self.at += 8;
        Ok(u64::from_be_bytes(a))
    }
    /// A count or length: 32 bits, or 64 in CDF-5.
    fn n(&mut self) -> Result<u64, String> {
        if self.v5 { self.u64() } else { self.u32().map(u64::from) }
    }
    fn bytes(&mut self, n: u64) -> Result<&[u8], String> {
        let n = usize::try_from(n).map_err(|_| "A netCDF name is damaged.")?;
        let end = self.at.checked_add(n).ok_or("A netCDF name is damaged.")?;
        let s = self.b.get(self.at..end).ok_or("The netCDF header ends early.")?;
        self.at = end.div_ceil(4) * 4;
        Ok(s)
    }
    fn name(&mut self) -> Result<String, String> {
        let n = self.n()?;
        Ok(String::from_utf8_lossy(self.bytes(n)?).into_owned())
    }
    /// A list's tag and count (0, 0 when absent).
    fn list(&mut self, tag: u32) -> Result<u64, String> {
        let t = self.u32()?;
        let n = self.n()?;
        if t != tag && !(t == 0 && n == 0) {
            return Err("The netCDF header is damaged.".into());
        }
        if n > 100_000 {
            return Err("The netCDF header lists too many items.".into());
        }
        Ok(n)
    }
    fn attrs(&mut self) -> Result<Vec<NcAttr>, String> {
        let n = self.list(0x0C)?;
        let mut out = Vec::new();
        for _ in 0..n {
            let name = self.name()?;
            let ty = self.u32()?;
            let count = self.n()?;
            let size = match ty {
                1 | 2 | 7 => 1,
                3 | 8 => 2,
                4 | 5 | 9 => 4,
                6 | 10 | 11 => 8,
                _ => return Err("A netCDF attribute has an unknown type.".into()),
            };
            let raw = self.bytes(count.checked_mul(size).ok_or("A netCDF attribute is damaged.")?)?;
            let (text, nums) = if ty == 2 {
                (String::from_utf8_lossy(raw).trim_end_matches('\0').to_string(), Vec::new())
            } else {
                let dt = nc_dt(ty).unwrap();
                let nums: Vec<f64> = raw.chunks_exact(size as usize).take(64).map(|c| dt.get(c)).collect();
                (nums.iter().map(|&v| num(v)).collect::<Vec<_>>().join(", "), nums)
            };
            out.push(NcAttr { name, ty, text, nums });
        }
        Ok(out)
    }
}

fn read_netcdf(mut f: std::fs::File) -> Result<Data, String> {
    // The header comes first and is small; read enough of it.
    let mut b = Vec::new();
    (&mut f).take(16 << 20).read_to_end(&mut b).map_err(|e| format!("Couldn't read it: {e}"))?;
    let version = b[3];
    let mut h = NcHead { b: &b, at: 4, v5: version == 5 };
    let numrecs = h.n()?;
    let streaming = numrecs == 0xFFFF_FFFF || numrecs == u64::MAX;
    let numrecs = if streaming { 0 } else { numrecs };
    let mut dims = Vec::new();
    for _ in 0..h.list(0x0A)? {
        let name = h.name()?;
        let len = h.n()?;
        dims.push((name, len));
    }
    let gatts = h.attrs()?;
    let mut vars = Vec::new();
    for _ in 0..h.list(0x0B)? {
        let name = h.name()?;
        let nd = h.n()?;
        if nd > 64 {
            return Err("A netCDF variable has too many dimensions.".into());
        }
        let mut ids = Vec::new();
        for _ in 0..nd {
            let id = h.n()? as usize;
            if id >= dims.len() {
                return Err("A netCDF variable names a dimension that isn't there.".into());
            }
            ids.push(id);
        }
        let attrs = h.attrs()?;
        let ty = h.u32()?;
        let vsize = h.n()?;
        let begin = if version == 1 { h.u32()? as u64 } else { h.u64()? };
        vars.push(NcVar { name, dims: ids, attrs, ty, vsize, begin });
    }
    let is_rec = |v: &NcVar| v.dims.first().is_some_and(|&d| dims[d].1 == 0);
    let len_of = |d: usize| if dims[d].1 == 0 { numrecs } else { dims[d].1 };
    let mut facts = vec![("Format", match version {
        1 => "netCDF classic",
        2 => "netCDF 64-bit offset",
        _ => "netCDF CDF-5 (64-bit data)",
    }
    .to_string())];
    let dim_words: Vec<String> = dims.iter().map(|(n, l)| if *l == 0 { format!("{n} = {} (grows)", group(numrecs)) } else { format!("{n} = {}", group(*l)) }).collect();
    if !dim_words.is_empty() {
        facts.push(("Dimensions", dim_words.join(", ")));
    }
    facts.push(("Variables", group(vars.len() as u64)));
    for key in ["title", "institution", "source", "Conventions"] {
        if let Some(a) = gatts.iter().find(|a| a.name == key && a.ty == 2 && !a.text.is_empty()) {
            let label = match key {
                "title" => "Title",
                "institution" => "Institution",
                "source" => "Source",
                _ => "Conventions",
            };
            facts.push((label, a.text.chars().take(200).collect()));
        }
    }
    let attr = |v: &NcVar, k: &str| v.attrs.iter().find(|a| a.name == k).map(|a| a.text.clone()).unwrap_or_default();
    let rows: Vec<Vec<String>> = vars
        .iter()
        .take(MAX_VARS)
        .map(|v| {
            let ds = v.dims.iter().map(|&d| format!("{} ({})", dims[d].0, group(len_of(d)))).collect::<Vec<_>>().join(" × ");
            let desc = [attr(v, "long_name"), attr(v, "standard_name")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
            vec![v.name.clone(), NC_TYPES.get(v.ty as usize).unwrap_or(&"?").to_string(), ds, attr(v, "units"), desc]
        })
        .collect();
    let arows: Vec<Vec<String>> = gatts.iter().take(MAX_VARS).map(|a| vec![a.name.clone(), a.text.chars().take(300).collect()]).collect();
    // The variable drawn: not a coordinate variable (named after its own dimension), the most
    // dimensions first, then the most values.
    let coord = |v: &NcVar| v.dims.len() == 1 && dims[v.dims[0]].0 == v.name;
    let size_of = |v: &NcVar| v.dims.iter().map(|&d| len_of(d)).product::<u64>();
    let pick = vars.iter().filter(|v| nc_dt(v.ty).is_some() && !coord(v) && size_of(v) >= 2).max_by_key(|v| (v.dims.len().min(2), size_of(v)));
    let mut d = Data::new(facts);
    if let Some(v) = pick {
        let dt = nc_dt(v.ty).unwrap();
        let fill = v.attrs.iter().find(|a| a.name == "_FillValue" || a.name == "missing_value").and_then(|a| a.nums.first().copied());
        let scale = v.attrs.iter().find(|a| a.name == "scale_factor").and_then(|a| a.nums.first().copied()).unwrap_or(1.0);
        let offset = v.attrs.iter().find(|a| a.name == "add_offset").and_then(|a| a.nums.first().copied()).unwrap_or(0.0);
        let tweak = |acc: &mut Acc| {
            acc.fill = fill;
            acc.scale = (scale, offset);
        };
        let units = attr(v, "units");
        let mut facts = vec![("Drawn", format!("{}{}", v.name, if units.is_empty() { String::new() } else { format!(" ({units})") }))];
        let names: Vec<String> = v.dims.iter().map(|&d| dims[d].0.clone()).collect();
        if is_rec(v) && v.dims.len() == 1 {
            // One value per record, spread through the file: gather them.
            let recsize: u64 = if vars.iter().filter(|v| is_rec(v)).count() == 1 { dt.size() as u64 } else { vars.iter().filter(|v| is_rec(v)).map(|v| v.vsize).sum() };
            let n = numrecs.min(1 << 20);
            let mut acc = Acc::new(1, n as usize, Order::Rows);
            tweak(&mut acc);
            let mut buf = [0u8; 8];
            for r in 0..n {
                f.seek(SeekFrom::Start(v.begin + r * recsize)).map_err(|e| e.to_string())?;
                if read_up_to(&mut f, &mut buf[..dt.size()])? < dt.size() {
                    break;
                }
                acc.push(dt.get(&buf));
            }
            acc.facts(&mut facts);
            d.plot = acc.plot(&|_| v.name.clone(), &names[0], "", None);
        } else {
            let mut shape: Vec<u64> = v.dims.iter().map(|&d| len_of(d)).collect();
            let mut note = None;
            let mut axis = names.clone();
            if is_rec(v) {
                shape.remove(0);
                axis.remove(0);
                note = Some(format!("The first {}", names[0]));
            }
            f.seek(SeekFrom::Start(v.begin)).map_err(|e| e.to_string())?;
            let mut r = BufReader::new(&mut f);
            if let Some((rows, cols, order, slice)) = grid_of(&shape, false) {
                let mut acc = Acc::new(rows, cols, order);
                tweak(&mut acc);
                acc.fill_from(&mut r, dt)?;
                acc.facts(&mut facts);
                let n = axis.len();
                let (x, y) = if rows == 1 { (axis.last().cloned().unwrap_or_default(), String::new()) } else { (axis[n - 1].clone(), axis[n - 2].clone()) };
                let note = [note, slice].into_iter().flatten().collect::<Vec<_>>().join(". ");
                let by_col = matches!(acc.shape, Shape::Lines { by_col: true, .. });
                let (xs_name, series_dim) = if by_col { (y.clone(), x.clone()) } else { (x.clone(), y.clone()) };
                let vname = v.name.clone();
                let names = move |i: usize| if rows == 1 { vname.clone() } else { format!("{series_dim} {}", i + 1) };
                d.plot = acc.plot(&names, &xs_name, &y, (!note.is_empty()).then_some(note));
            }
        }
        d.facts.extend(facts);
    } else {
        d.note = Some("None of its variables are arrays of numbers to draw.".into());
        d.first = Tab::Table;
    }
    let vs = Sheet { name: "Variables".into(), size: (rows.len(), 5), rows, heads: ["Name", "Type", "Dimensions", "Units", "Description"].map(String::from).to_vec(), rows_known: true, bytes: None };
    let mut sheets = vec![vs];
    if !arows.is_empty() {
        sheets.push(Sheet { name: "Attributes".into(), size: (arows.len(), 2), rows: arows, heads: vec!["Name".into(), "Value".into()], rows_known: true, bytes: None });
    }
    let total = sheets.len();
    d.book = Some(Book { sheets, total, noun: "tables", facts: Vec::new() });
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// Tables: ARFF, CSV columns and plain text.

/// A cell as a number: plain, or with a currency sign, a percent sign or thousands separators.
pub fn parse_num(s: &str) -> Option<f64> {
    let s = s.trim().trim_matches('"');
    if s.is_empty() {
        return None;
    }
    let s = s.strip_suffix('%').unwrap_or(s);
    let s = s.trim_start_matches(['$', '£', '€', '¥']);
    if let Ok(v) = s.parse::<f64>() {
        // "inf" and "nan" spelled out are words, not data.
        return (v.is_finite() || s.chars().any(|c| c.is_ascii_digit())).then_some(v);
    }
    // 1,234,567.89
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    let int = int.strip_prefix('-').unwrap_or(int);
    let groups: Vec<&str> = int.split(',').collect();
    if groups.len() > 1 && (1..=3).contains(&groups[0].len()) && groups[1..].iter().all(|g| g.len() == 3) && groups.iter().all(|g| g.bytes().all(|b| b.is_ascii_digit())) && frac.bytes().all(|b| b.is_ascii_digit()) {
        return s.replace(',', "").parse().ok();
    }
    None
}

/// A chart of a table's numeric columns: one line per column (up to eight), over the first
/// column when it counts up, or over the row number. None when there's nothing to draw.
pub fn chart(sheet: &Sheet) -> Option<Plot> {
    let mut heads = sheet.heads.clone();
    let mut rows: &[Vec<String>] = &sheet.rows;
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    // A spreadsheet's first row is often its column names.
    if heads.is_empty() && rows.len() > 2 && rows[0].iter().all(|c| parse_num(c).is_none()) && rows[0].iter().any(|c| !c.trim().is_empty()) {
        heads = rows[0].clone();
        rows = &rows[1..];
    }
    let name = |c: usize| heads.get(c).filter(|h| !h.trim().is_empty()).cloned().unwrap_or_else(|| crate::sheets::column(c));
    let values: Vec<Vec<f64>> = (0..cols).map(|c| rows.iter().map(|r| r.get(c).and_then(|s| parse_num(s)).unwrap_or(f64::NAN)).collect()).collect();
    let numeric: Vec<usize> = (0..cols)
        .filter(|&c| {
            let filled = rows.iter().filter(|r| r.get(c).is_some_and(|s| !s.trim().is_empty())).count();
            let nums = values[c].iter().filter(|v| v.is_finite()).count();
            nums >= 3 && nums * 5 >= filled * 4
        })
        .collect();
    let first = *numeric.first()?;
    let x = values[first].iter().copied().filter(|v| v.is_finite()).collect::<Vec<_>>();
    let counts_up = first == 0 && numeric.len() > 1 && x.len() == rows.len() && x.windows(2).all(|w| w[1] > w[0]);
    let ys: Vec<usize> = numeric.iter().copied().filter(|&c| !(counts_up && c == first)).take(MAX_SERIES).collect();
    if ys.is_empty() || rows.len() < 2 {
        return None;
    }
    let xs: Vec<f64> = if counts_up { x } else { (1..=rows.len()).map(|i| i as f64).collect() };
    let series = ys
        .iter()
        .map(|&c| {
            let v: Vec<f32> = values[c].iter().map(|&v| v as f32).collect();
            Series { name: name(c), lo: v.clone(), hi: v }
        })
        .collect();
    let mut notes = Vec::new();
    if numeric.len() - usize::from(counts_up) > MAX_SERIES {
        notes.push(format!("The first {MAX_SERIES} of {} number columns", numeric.len() - usize::from(counts_up)));
    }
    if !sheet.rows_known || sheet.size.0 > sheet.rows.len() + usize::from(sheet.heads.is_empty()) {
        notes.push(format!("The first {} rows", group(rows.len() as u64)));
    }
    let note = (!notes.is_empty()).then(|| notes.join(". "));
    Some(Plot::Lines { xs, x_name: if counts_up { name(first) } else { "Row".into() }, series, note })
}

/// Plain text that is a table of numbers (columns split by spaces, tabs, commas or
/// semicolons, with an optional header line and # or % comments) as a sheet. None for any
/// other text.
pub fn numeric_text(text: &str) -> Option<Sheet> {
    let mut header: Option<Vec<String>> = None;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut other = 0usize;
    let mut total = 0usize;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('%') || t.starts_with("//") {
            continue;
        }
        let cells: Vec<String> = t.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter(|s| !s.is_empty()).map(String::from).collect();
        let nums = cells.iter().filter(|c| parse_num(c).is_some()).count();
        if nums == cells.len() {
            total += 1;
            if rows.len() < crate::sheets::ROWS {
                rows.push(cells.into_iter().take(crate::sheets::COLS).collect());
            }
        } else if total == 0 && header.is_none() && nums == 0 {
            header = Some(cells);
        } else {
            other += 1;
            if other > 2 && other * 10 > total {
                return None;
            }
        }
    }
    if total < 3 || other * 10 > total {
        return None;
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    // A ragged file isn't a table.
    if rows.iter().filter(|r| r.len() == cols).count() * 10 < rows.len() * 9 {
        return None;
    }
    let heads = header.filter(|h| h.len() == cols).unwrap_or_else(|| (1..=cols).map(|i| format!("Column {i}")).collect());
    Some(Sheet { name: "Numbers".into(), size: (total, cols), rows, heads, rows_known: true, bytes: None })
}

/// A text file of numbers as data: its chart, its table and its text.
pub fn from_text(text: String, truncated: bool) -> Option<Data> {
    let sheet = numeric_text(&text)?;
    let plot = chart(&sheet)?;
    let rows = sheet.size.0;
    let facts = vec![("Numbers", format!("{} rows × {} columns", group(rows as u64), sheet.size.1))];
    Some(Data { plot: Some(plot), book: Some(Book { sheets: vec![sheet], total: 1, noun: "tables", facts: Vec::new() }), text: Some((text, truncated)), facts, note: None, first: if rows >= 10 { Tab::Chart } else { Tab::Text } })
}

/// Split one ARFF data line: commas, with quoted values.
fn arff_cells(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == '\\' => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
                let _ = q;
            }
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == ',' => out.push(std::mem::take(&mut cur).trim().to_string()),
            None => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out.into_iter().map(|c| if c == "?" { String::new() } else { c }).collect()
}

fn read_arff(path: &Path) -> Result<Data, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("Couldn't open it: {e}"))?.len();
    let mut b = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(MAX_TEXT).read_to_end(&mut b)).map_err(|e| format!("Couldn't read it: {e}"))?;
    let text = String::from_utf8_lossy(&b);
    let mut relation = String::new();
    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut rows = Vec::new();
    let mut total = 0usize;
    let mut in_data = false;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('%') {
            continue;
        }
        if !in_data {
            let lower = t.to_ascii_lowercase();
            if lower.starts_with("@relation") {
                relation = t[9..].trim().trim_matches(['\'', '"']).to_string();
            } else if lower.starts_with("@attribute") {
                let rest = t[10..].trim();
                let (name, ty) = if let Some(q) = rest.strip_prefix(['\'', '"']) {
                    let close = q.find(['\'', '"']).unwrap_or(q.len());
                    (q[..close].to_string(), q.get(close + 1..).unwrap_or("").trim().to_string())
                } else {
                    let (n, ty) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                    (n.to_string(), ty.trim().to_string())
                };
                attrs.push((name, ty));
            } else if lower.starts_with("@data") {
                in_data = true;
            }
            continue;
        }
        total += 1;
        if rows.len() >= crate::sheets::ROWS {
            continue;
        }
        let cells = if let Some(sparse) = t.strip_prefix('{') {
            // Sparse rows: {index value, …}; every other value is 0.
            let mut row = vec!["0".to_string(); attrs.len()];
            for pair in sparse.trim_end_matches('}').split(',') {
                if let Some((i, v)) = pair.trim().split_once(char::is_whitespace) {
                    if let Some(slot) = i.parse::<usize>().ok().and_then(|i| row.get_mut(i)) {
                        *slot = v.trim().trim_matches(['\'', '"']).to_string();
                    }
                }
            }
            row
        } else {
            arff_cells(t)
        };
        rows.push(cells.into_iter().take(crate::sheets::COLS).collect::<Vec<_>>());
    }
    if attrs.is_empty() {
        return Err("This ARFF file has no attributes.".into());
    }
    let heads: Vec<String> = attrs.iter().take(crate::sheets::COLS).map(|(n, _)| n.clone()).collect();
    let numeric = attrs.iter().filter(|(_, t)| matches!(t.to_ascii_lowercase().as_str(), "numeric" | "real" | "integer")).count();
    let nominal = attrs.iter().filter(|(_, t)| t.starts_with('{')).count();
    let truncated = (b.len() as u64) < size;
    let sheet = Sheet { name: if relation.is_empty() { "Data".into() } else { relation.clone() }, size: (total, attrs.len()), rows, heads, rows_known: !truncated, bytes: None };
    let mut facts = Vec::new();
    if !relation.is_empty() {
        facts.push(("Relation", relation));
    }
    facts.push(("Attributes", format!("{} ({numeric} numeric, {nominal} nominal)", attrs.len())));
    facts.push(("Instances", if truncated { format!("{}+ (only the first {} were read)", group(total as u64), crate::scan::human(MAX_TEXT)) } else { group(total as u64) }));
    let plot = chart(&sheet);
    let mut d = Data::new(facts);
    d.first = Tab::Table;
    if plot.is_none() {
        d.note = Some("No numeric attributes to draw.".into());
    }
    d.plot = plot;
    d.book = Some(Book { sheets: vec![sheet], total: 1, noun: "tables", facts: Vec::new() });
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn npy(descr: &str, shape: &str, data: &[u8]) -> Vec<u8> {
        let mut h = format!("{{'descr': '{descr}', 'fortran_order': False, 'shape': {shape}, }}");
        while (h.len() + 11) % 64 != 0 {
            h.push(' ');
        }
        h.push('\n');
        let mut out = b"\x93NUMPY\x01\x00".to_vec();
        out.extend((h.len() as u16).to_le_bytes());
        out.extend(h.as_bytes());
        out.extend(data);
        out
    }

    fn tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fs-numbers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn reads_numpy_arrays() {
        // A line of 100 float64 values.
        let data: Vec<u8> = (0..100).flat_map(|i| (i as f64 * 0.5).to_le_bytes()).collect();
        let p = tmp("line.npy", &npy("<f8", "(100,)", &data));
        let d = read(&p).unwrap();
        let Some(Plot::Lines { series, xs, .. }) = &d.plot else { panic!("{:?}", d.plot) };
        assert_eq!(series.len(), 1);
        assert_eq!(xs.len(), 100);
        assert_eq!(series[0].hi[99], 49.5);
        assert!(d.facts.iter().any(|(k, v)| *k == "Array" && v == "float64, 100"));
        assert!(d.facts.iter().any(|(k, v)| *k == "Range" && v == "0 to 49.5"));

        // A 20 × 30 grid of int16, big-endian: a heat map.
        let data: Vec<u8> = (0..600).flat_map(|i| (i as i16).to_be_bytes()).collect();
        let p = tmp("grid.npy", &npy(">i2", "(20, 30)", &data));
        let d = read(&p).unwrap();
        let Some(Plot::Heat { w, h, v, min, max, .. }) = &d.plot else { panic!() };
        assert_eq!((*w, *h), (30, 20));
        assert_eq!((v[31], *min, *max), (31.0, 0.0, 599.0));

        // 50 rows × 3 columns: three lines.
        let data: Vec<u8> = (0..150).flat_map(|i| (i as f32).to_le_bytes()).collect();
        let d = read(&tmp("cols.npy", &npy("<f4", "(50, 3)", &data))).unwrap();
        let Some(Plot::Lines { series, .. }) = &d.plot else { panic!() };
        assert_eq!(series.len(), 3);
        assert_eq!(series[2].lo[1], 5.0);

        // Objects are never unpickled.
        let d = read(&tmp("obj.npy", &npy("|O", "(3,)", b"\x80\x02]q\x00."))).unwrap();
        assert!(d.plot.is_none());
        assert!(d.note.unwrap().contains("never unpickles"));

        // A damaged shape is an error, not a panic.
        assert!(read(&tmp("bad.npy", &npy("<f8", "(1x,)", &[]))).is_err());
        // A header that promises more data than there is draws what's there.
        let d = read(&tmp("short.npy", &npy("<f8", "(1000,)", &data[..80]))).unwrap();
        assert!(d.plot.unwrap().note().unwrap().contains("first 10 values"));
    }

    #[test]
    fn reads_npz_archives() {
        let p = std::env::temp_dir().join(format!("fs-numbers-{}-a.npz", std::process::id()));
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            z.start_file("small.npy", opts).unwrap();
            z.write_all(&npy("<i4", "(2,)", &[1, 0, 0, 0, 2, 0, 0, 0])).unwrap();
            z.start_file("big.npy", opts).unwrap();
            let data: Vec<u8> = (0..64).flat_map(|i| (i as f32).to_le_bytes()).collect();
            z.write_all(&npy("<f4", "(64,)", &data)).unwrap();
            z.finish().unwrap();
        }
        let d = read(&p).unwrap();
        let book = d.book.unwrap();
        assert_eq!(book.sheets[0].rows.len(), 2);
        assert_eq!(book.sheets[0].rows[1][2], "64");
        assert!(d.facts.iter().any(|(k, v)| *k == "Drawn" && v.starts_with("big")));
        assert!(d.facts.iter().any(|(k, v)| *k == "Stored" && v.starts_with("Compressed")));
    }

    /// A MATLAB data element, padded.
    fn el(ty: u32, data: &[u8]) -> Vec<u8> {
        let mut out = ty.to_le_bytes().to_vec();
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        while out.len() % 8 != 0 {
            out.push(0);
        }
        out
    }

    fn matrix(name: &str, class: u8, dims: &[i32], ty: u32, data: &[u8]) -> Vec<u8> {
        let mut body = el(6, &[class, 0, 0, 0, 0, 0, 0, 0]);
        body.extend(el(5, &dims.iter().flat_map(|d| d.to_le_bytes()).collect::<Vec<_>>()));
        body.extend(el(1, name.as_bytes()));
        body.extend(el(ty, data));
        el(14, &body)
    }

    #[test]
    fn reads_matlab_files() {
        let mut f = format!("MATLAB 5.0 MAT-file, Platform: MACA64, Created on: Sun Nov 29 10:00:00 2026").into_bytes();
        f.resize(116, b' ');
        f.extend([0u8; 8]);
        f.extend([0x00, 0x01, b'I', b'M']);
        // A scalar, a 4 × 5 double matrix stored as uint8 (MATLAB packs small whole numbers),
        // and a compressed text variable.
        f.extend(matrix("k", 6, &[1, 1], 9, &3.25f64.to_le_bytes()));
        f.extend(matrix("grid", 6, &[4, 5], 2, &(0..20).collect::<Vec<u8>>()));
        let text = matrix("label", 4, &[1, 2], 4, &[b'h', 0, b'i', 0]);
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&text).unwrap();
        let packed = z.finish().unwrap();
        f.extend(15u32.to_le_bytes());
        f.extend((packed.len() as u32).to_le_bytes());
        f.extend(&packed);
        let d = read(&tmp("v.mat", &f)).unwrap();
        let rows = &d.book.as_ref().unwrap().sheets[0].rows;
        assert_eq!(rows[0], vec!["k", "double", "1 × 1", "3.25"]);
        assert_eq!(rows[1][2], "4 × 5");
        assert_eq!(rows[2], vec!["label", "text", "1 × 2", "hi"]);
        assert!(d.facts.iter().any(|(k, v)| *k == "Saved on" && v == "MACA64"));
        // Column by column: row 0 is 0, 4, 8, …
        let Some(Plot::Lines { series, .. }) = &d.plot else { panic!("{:?}", d.plot) };
        assert_eq!(series.len(), 4);
        assert_eq!(series[0].lo, vec![0.0, 4.0, 8.0, 12.0, 16.0]);
    }

    #[test]
    fn reads_netcdf_classic() {
        fn name(b: &mut Vec<u8>, s: &str) {
            b.extend((s.len() as u32).to_be_bytes());
            b.extend(s.as_bytes());
            while b.len() % 4 != 0 {
                b.push(0);
            }
        }
        let mut b = b"CDF\x01".to_vec();
        b.extend(0u32.to_be_bytes()); // records
        b.extend([0, 0, 0, 0x0A, 0, 0, 0, 2]);
        name(&mut b, "y");
        b.extend(10u32.to_be_bytes());
        name(&mut b, "x");
        b.extend(12u32.to_be_bytes());
        // A global title.
        b.extend([0, 0, 0, 0x0C, 0, 0, 0, 1]);
        name(&mut b, "title");
        b.extend(2u32.to_be_bytes());
        name(&mut b, "Test grid");
        // One variable, temp(y, x) float, with units and a fill value.
        b.extend([0, 0, 0, 0x0B, 0, 0, 0, 1]);
        name(&mut b, "temp");
        b.extend(2u32.to_be_bytes());
        b.extend(0u32.to_be_bytes());
        b.extend(1u32.to_be_bytes());
        b.extend([0, 0, 0, 0x0C, 0, 0, 0, 2]);
        name(&mut b, "units");
        b.extend(2u32.to_be_bytes());
        name(&mut b, "K");
        name(&mut b, "_FillValue");
        b.extend(5u32.to_be_bytes());
        b.extend(1u32.to_be_bytes());
        b.extend((-1.0f32).to_be_bytes());
        b.extend(5u32.to_be_bytes());
        b.extend((120u32 * 4).to_be_bytes());
        let begin = b.len() as u32 + 4;
        b.extend(begin.to_be_bytes());
        for i in 0..120 {
            b.extend((if i == 5 { -1.0f32 } else { i as f32 }).to_be_bytes());
        }
        let d = read(&tmp("t.nc", &b)).unwrap();
        assert!(d.facts.iter().any(|(k, v)| *k == "Title" && v == "Test grid"));
        assert!(d.facts.iter().any(|(k, v)| *k == "Dimensions" && v == "y = 10, x = 12"));
        assert!(d.facts.iter().any(|(k, v)| *k == "Missing" && v.starts_with("1 ")));
        let Some(Plot::Heat { w, h, v, x_name, y_name, .. }) = &d.plot else { panic!("{:?}", d.plot) };
        assert_eq!((*w, *h, x_name.as_str(), y_name.as_str()), (12, 10, "x", "y"));
        assert!(v[5].is_nan());
        assert_eq!(v[13], 13.0);
        let book = d.book.unwrap();
        assert_eq!(book.sheets[0].rows[0], vec!["temp", "float", "y (10) × x (12)", "K", ""]);
        // Damaged: truncated header.
        assert!(read(&tmp("bad.nc", &b[..40])).is_err());
    }

    #[test]
    fn reads_tables_of_numbers() {
        let arff = "% iris\n@RELATION iris\n@ATTRIBUTE sepallength NUMERIC\n@ATTRIBUTE 'petal width' REAL\n@ATTRIBUTE class {a,b}\n@DATA\n5.1,0.2,a\n4.9,?,'b'\n4.7,0.2,a\n{0 6.3, 2 b}\n";
        let d = read(&tmp("iris.arff", arff.as_bytes())).unwrap();
        let s = &d.book.as_ref().unwrap().sheets[0];
        assert_eq!(s.heads, vec!["sepallength", "petal width", "class"]);
        assert_eq!(s.rows[1], vec!["4.9", "", "b"]);
        assert_eq!(s.rows[3], vec!["6.3", "0", "b"]);
        assert!(d.facts.iter().any(|(k, v)| *k == "Attributes" && v == "3 (2 numeric, 1 nominal)"));
        assert!(matches!(d.plot, Some(Plot::Lines { ref series, .. }) if series.len() == 2));

        // CSV-like rows: the first column counts up, so it's the x axis.
        let sheet = Sheet { name: "s".into(), rows: vec![vec!["1".into(), "10".into(), "x".into()], vec!["2".into(), "$1,200".into(), "y".into()], vec!["3".into(), "15%".into(), "z".into()]], size: (3, 3), heads: vec!["t".into(), "v".into(), "label".into()], rows_known: true, bytes: None };
        let Some(Plot::Lines { xs, x_name, series, .. }) = chart(&sheet) else { panic!() };
        assert_eq!((xs, x_name.as_str(), series.len()), (vec![1.0, 2.0, 3.0], "t", 1));
        assert_eq!(series[0].lo, vec![10.0, 1200.0, 15.0]);

        // Plain text of numbers, with a header and a comment.
        let d = from_text("# run 4\ntime temp\n0 20.5\n1 21.0\n2 21.7\n3 22.1\n".into(), false).unwrap();
        assert_eq!(d.book.unwrap().sheets[0].heads, vec!["time", "temp"]);
        // Prose and code aren't numbers.
        assert!(from_text("fn main() {\n    println!(1);\n}\n".into(), false).is_none());
        assert!(from_text("1\n2\n".into(), false).is_none());
        assert_eq!(parse_num("1,234.5"), Some(1234.5));
        assert_eq!(parse_num("12,34"), None);
        assert_eq!(parse_num("nan"), None);
    }

    #[test]
    fn half_floats() {
        assert_eq!(half(0x3c00), 1.0);
        assert_eq!(half(0xc000), -2.0);
        assert_eq!(half(0x3555), 0.33325195);
    }
}
