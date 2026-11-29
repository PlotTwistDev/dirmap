//! Programs and libraries read as data: Mac (Mach-O, universal included), Linux (ELF) and Windows
//! (PE) programs, WebAssembly modules and Electron `.asar` archives. What each is built for, the
//! libraries it uses, its sections and, for WebAssembly, what it imports and exports. Nothing in
//! the file is ever run or loaded; only the headers and tables are read, each with a size cap.

use crate::structview::{Node, Shape, Tree};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The most read of any one table (load commands, section headers, import lists).
const MAX_TABLE: u64 = 16 << 20;
/// Names listed per group (libraries, exports, imports).
const MAX_LIST: usize = 5000;

/// A program's parts as a tree, or an `.asar` archive's files as a listing.
pub enum Shown {
    Tree(Tree),
    Listing(crate::fsys::archive::Index, Vec<(&'static str, String)>),
}

/// Whether the first bytes are a program or library this reads.
pub fn signed(head: &[u8]) -> bool {
    head.starts_with(b"\x7fELF") || head.starts_with(b"MZ") || head.starts_with(b"\0asm") || macho_magic(head).is_some() || fat(head)
}

/// A Mac program or library (Mach-O, thin or universal).
pub fn mac(head: &[u8]) -> bool {
    macho_magic(head).is_some() || fat(head)
}

fn macho_magic(h: &[u8]) -> Option<(bool, bool)> {
    // (64-bit, little-endian)
    match h.get(..4)? {
        [0xcf, 0xfa, 0xed, 0xfe] => Some((true, true)),
        [0xce, 0xfa, 0xed, 0xfe] => Some((false, true)),
        [0xfe, 0xed, 0xfa, 0xcf] => Some((true, false)),
        [0xfe, 0xed, 0xfa, 0xce] => Some((false, false)),
        _ => None,
    }
}

/// A universal (fat) binary. Java class files share the magic number but have a version where
/// the count of architectures would be.
fn fat(h: &[u8]) -> bool {
    matches!(h.get(..4), Some([0xca, 0xfe, 0xba, 0xbe | 0xbf])) && h.get(4..8).is_some_and(|b| (1..=16).contains(&u32::from_be_bytes(b.try_into().unwrap())))
}

/// Read a program, library, WebAssembly module or `.asar` archive.
pub fn read(path: &Path) -> Result<Shown, String> {
    let mut f = Src::open(path)?;
    let head = f.at(0, 64).unwrap_or_default();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name.to_ascii_lowercase().ends_with(".asar") {
        return asar(&mut f).map(|(ix, facts)| Shown::Listing(ix, facts));
    }
    let tree = if head.starts_with(b"\x7fELF") {
        elf(&mut f, &name)
    } else if head.starts_with(b"MZ") {
        pe(&mut f, path, &name)
    } else if head.starts_with(b"\0asm") {
        wasm(&mut f, &name)
    } else if fat(&head) {
        universal(&mut f, &name)
    } else if macho_magic(&head).is_some() {
        let len = f.len;
        macho(&mut f, 0, len, &name).map(|(nodes, facts)| Tree::made(&name, nodes, facts))
    } else {
        Err("Not a program or library Filescape can read".into())
    };
    tree.map(Shown::Tree)
}

/// The file, read at offsets with every read checked against its length.
struct Src {
    file: std::fs::File,
    len: u64,
}

impl Src {
    fn open(path: &Path) -> Result<Src, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        Ok(Src { file, len })
    }

    /// `n` bytes from `off`, or fewer at the end of the file; None past the end or over the cap.
    fn at(&mut self, off: u64, n: u64) -> Option<Vec<u8>> {
        if off >= self.len || n > MAX_TABLE {
            return None;
        }
        let n = n.min(self.len - off);
        self.file.seek(SeekFrom::Start(off)).ok()?;
        let mut b = vec![0u8; n as usize];
        self.file.read_exact(&mut b).ok()?;
        Some(b)
    }
}

/// Reads numbers from a table in either byte order.
#[derive(Clone, Copy)]
struct End(bool);

impl End {
    fn u16(self, d: &[u8], o: usize) -> Option<u16> {
        let b: [u8; 2] = d.get(o..o + 2)?.try_into().ok()?;
        Some(if self.0 { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }
    fn u32(self, d: &[u8], o: usize) -> Option<u32> {
        let b: [u8; 4] = d.get(o..o + 4)?.try_into().ok()?;
        Some(if self.0 { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }
    fn u64(self, d: &[u8], o: usize) -> Option<u64> {
        let b: [u8; 8] = d.get(o..o + 8)?.try_into().ok()?;
        Some(if self.0 { u64::from_le_bytes(b) } else { u64::from_be_bytes(b) })
    }
}

/// A NUL-terminated string at `o`, at most 4 KB.
fn cstr(d: &[u8], o: usize) -> Option<String> {
    let rest = d.get(o..)?;
    let end = rest.iter().take(4096).position(|&b| b == 0).unwrap_or(rest.len().min(4096));
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", n, if n == 1 { one } else { many })
}

fn list(key: &str, names: Vec<String>, one: &str, many: &str) -> Option<Node> {
    if names.is_empty() {
        return None;
    }
    let n = names.len();
    let children = names.into_iter().take(MAX_LIST).enumerate().map(|(i, s)| Node::leaf((i + 1).to_string(), s, Shape::Text)).collect::<Vec<_>>();
    let value = if n > MAX_LIST { format!("{} ({} listed)", plural(n, one, many), MAX_LIST) } else { plural(n, one, many) };
    Some(Node::group(key, Some(value), children))
}

/// Sections as "name: size", with the total.
fn sections_node(key: &str, secs: &[(String, u64)]) -> Option<Node> {
    if secs.is_empty() {
        return None;
    }
    let total: u64 = secs.iter().map(|s| s.1).sum();
    let children = secs.iter().take(MAX_LIST).map(|(n, s)| Node::leaf(n.clone(), crate::scan::human(*s), Shape::Number)).collect();
    Some(Node::group(key, Some(format!("{}, {}", plural(secs.len(), "section", "sections"), crate::scan::human(total))), children))
}

// ---------- Mach-O ----------

fn cpu_name(cpu: u32, sub: u32) -> String {
    match cpu {
        0x0100_000c if sub & 0xff == 2 => "arm64e (Apple silicon)".into(),
        0x0100_000c => "arm64 (Apple silicon)".into(),
        0x0200_000c => "arm64_32 (Apple Watch)".into(),
        0x0100_0007 if sub & 0xff == 8 => "x86_64h (Intel Haswell)".into(),
        0x0100_0007 => "x86_64 (Intel)".into(),
        7 => "i386 (32-bit Intel)".into(),
        12 => "ARM (32-bit)".into(),
        18 => "PowerPC".into(),
        0x0100_0012 => "PowerPC 64".into(),
        _ => format!("Processor type {cpu:#x}"),
    }
}

fn filetype(t: u32) -> &'static str {
    match t {
        1 => "Object file (not linked yet)",
        2 => "Program",
        4 => "Core dump",
        6 => "Dynamic library",
        7 => "Dynamic linker",
        8 => "Plug-in bundle",
        9 => "Library stub",
        10 => "Debug symbols (dSYM)",
        11 => "Kernel extension",
        12 => "Kernel file set",
        _ => "Mach-O file",
    }
}

fn platform(p: u32) -> &'static str {
    match p {
        1 => "macOS",
        2 => "iOS",
        3 => "tvOS",
        4 => "watchOS",
        5 => "bridgeOS",
        6 => "Mac Catalyst",
        7 => "iOS Simulator",
        8 => "tvOS Simulator",
        9 => "watchOS Simulator",
        10 => "DriverKit",
        11 => "visionOS",
        12 => "visionOS Simulator",
        _ => "Apple platform",
    }
}

/// A packed version number, xxxx.yy.zz: "14.2" or "14.2.1".
fn ver(v: u32) -> String {
    let (a, b, c) = (v >> 16, (v >> 8) & 0xff, v & 0xff);
    if c == 0 { format!("{a}.{b}") } else { format!("{a}.{b}.{c}") }
}

/// A universal binary: each architecture's parts under its name.
fn universal(f: &mut Src, name: &str) -> Result<Tree, String> {
    let h = f.at(0, 8).ok_or("Too short")?;
    let be = End(false);
    let wide = h[3] == 0xbf;
    let n = be.u32(&h, 4).unwrap_or(0) as usize;
    let step = if wide { 32 } else { 20 };
    let table = f.at(8, (n * step) as u64).ok_or("The table of architectures is cut off")?;
    let mut slices = Vec::new();
    let mut archs = Vec::new();
    let mut facts = vec![("Format", format!("Universal binary ({})", plural(n, "architecture", "architectures")))];
    let mut first_facts = None;
    for i in 0..n {
        let o = i * step;
        let (cpu, sub) = (be.u32(&table, o).unwrap_or(0), be.u32(&table, o + 4).unwrap_or(0));
        let (off, size) = if wide { (be.u64(&table, o + 8).unwrap_or(0), be.u64(&table, o + 16).unwrap_or(0)) } else { (be.u32(&table, o + 8).unwrap_or(0) as u64, be.u32(&table, o + 12).unwrap_or(0) as u64) };
        let arch = cpu_name(cpu, sub);
        archs.push(arch.split(' ').next().unwrap_or("").to_string());
        match macho(f, off, size, name) {
            Ok((nodes, sf)) => {
                first_facts.get_or_insert(sf);
                slices.push(Node::group(arch, Some(crate::scan::human(size)), nodes));
            }
            Err(e) => slices.push(Node::leaf(arch, e, Shape::Text)),
        }
    }
    facts.push(("Architectures", archs.join(", ")));
    // The rest from the first architecture (they're almost always the same program).
    if let Some(sf) = first_facts {
        facts.extend(sf.into_iter().filter(|f| f.0 != "Format" && f.0 != "Architecture"));
    }
    Ok(Tree::made(name, vec![Node::group("Architectures", None, slices)], facts))
}

/// One Mach-O image at `base`: its parts and facts.
fn macho(f: &mut Src, base: u64, size: u64, _name: &str) -> Result<(Vec<Node>, Vec<(&'static str, String)>), String> {
    let h = f.at(base, 32).ok_or("The header is cut off")?;
    let (wide, le) = macho_magic(&h).ok_or("Not a Mach-O file")?;
    let e = End(le);
    let cpu = e.u32(&h, 4).unwrap_or(0);
    let sub = e.u32(&h, 8).unwrap_or(0);
    let ftype = e.u32(&h, 12).unwrap_or(0);
    let ncmds = e.u32(&h, 16).unwrap_or(0) as usize;
    let sizeofcmds = e.u32(&h, 20).unwrap_or(0) as u64;
    let flags = e.u32(&h, 24).unwrap_or(0);
    let hsize = if wide { 32 } else { 28 };
    if sizeofcmds > size.max(hsize) {
        return Err("The load commands run past the end of the file".into());
    }
    let cmds = f.at(base + hsize, sizeofcmds).ok_or("The load commands are cut off")?;
    let mut libs = Vec::new();
    let mut rpaths = Vec::new();
    let mut segs: Vec<Node> = Vec::new();
    let mut built = Vec::new();
    let mut facts: Vec<(&'static str, String)> = vec![("Format", format!("Mach-O {} ({})", filetype(ftype).to_lowercase(), if wide { "64-bit" } else { "32-bit" }))];
    facts.push(("Architecture", cpu_name(cpu, sub)));
    let mut uuid = None;
    let mut signed = false;
    let mut encrypted = false;
    let mut id = None;
    let mut o = 0usize;
    for _ in 0..ncmds.min(100_000) {
        let (Some(cmd), Some(len)) = (e.u32(&cmds, o), e.u32(&cmds, o + 4)) else { break };
        let len = len as usize;
        if len < 8 || o + len > cmds.len() {
            break;
        }
        let c = &cmds[o..o + len];
        match cmd {
            0x1 | 0x19 => {
                let seg = cstr(&c[..c.len().min(24)], 8).unwrap_or_default();
                let (nsects, first, step) = if cmd == 0x19 { (e.u32(c, 64).unwrap_or(0), 72, 80) } else { (e.u32(c, 48).unwrap_or(0), 56, 68) };
                let vmsize = if cmd == 0x19 { e.u64(c, 32).unwrap_or(0) } else { e.u32(c, 28).unwrap_or(0) as u64 };
                let mut secs = Vec::new();
                for s in 0..nsects as usize {
                    let so = first + s * step;
                    let Some(sname) = c.get(so..so + 16).map(|b| cstr(b, 0).unwrap_or_default()) else { break };
                    let ssize = if cmd == 0x19 { e.u64(c, so + 40) } else { e.u32(c, so + 36).map(u64::from) }.unwrap_or(0);
                    secs.push(Node::leaf(sname, crate::scan::human(ssize), Shape::Number));
                }
                let value = format!("{}, {}", plural(secs.len(), "section", "sections"), crate::scan::human(vmsize));
                segs.push(Node::group(if seg.is_empty() { "(unnamed)".to_string() } else { seg }, Some(value), secs));
            }
            0xc | 0x8000_0018 | 0x8000_001f | 0x20 | 0x8000_0023 | 0xd => {
                let at = e.u32(c, 8).unwrap_or(0) as usize;
                let lib = cstr(c, at).unwrap_or_default();
                let cur = e.u32(c, 16).unwrap_or(0);
                if cmd == 0xd {
                    id = Some((lib, cur));
                } else {
                    let how = match cmd {
                        0x8000_0018 => " (optional)",
                        0x8000_001f => " (re-exported)",
                        0x20 => " (loaded when first used)",
                        _ => "",
                    };
                    libs.push(format!("{lib}{how}"));
                }
            }
            0x8000_001c => rpaths.push(cstr(c, e.u32(c, 8).unwrap_or(0) as usize).unwrap_or_default()),
            0x1b if c.len() >= 24 => uuid = Some(c[8..24].iter().map(|b| format!("{b:02X}")).collect::<String>()),
            0x1d => signed = true,
            0x21 | 0x2c => encrypted |= e.u32(c, 16).unwrap_or(0) != 0,
            0x32 => {
                let (p, min, sdk) = (e.u32(c, 8).unwrap_or(0), e.u32(c, 12).unwrap_or(0), e.u32(c, 16).unwrap_or(0));
                built.push((platform(p).to_string(), ver(min), ver(sdk)));
            }
            0x24 | 0x25 | 0x2f | 0x30 => {
                let p = match cmd {
                    0x24 => "macOS",
                    0x25 => "iOS",
                    0x2f => "tvOS",
                    _ => "watchOS",
                };
                built.push((p.to_string(), ver(e.u32(c, 8).unwrap_or(0)), ver(e.u32(c, 12).unwrap_or(0))));
            }
            _ => {}
        }
        o += len;
    }
    let mut nodes = Vec::new();
    if !built.is_empty() {
        let kids = built.iter().map(|(p, min, sdk)| Node::leaf(p.clone(), format!("{min} or later (built with the {sdk} SDK)"), Shape::Text)).collect();
        nodes.push(Node::group("Built for", Some(built.iter().map(|b| b.0.clone()).collect::<Vec<_>>().join(", ")), kids));
        let (p, min, _) = &built[0];
        facts.push(("Runs on", format!("{p} {min} or later")));
    }
    if let Some((lib, v)) = &id {
        facts.push(("Install name", lib.clone()));
        if *v != 0 {
            facts.push(("Version", ver(*v)));
        }
    }
    facts.push(("Libraries", libs.len().to_string()));
    nodes.extend(list("Libraries it uses", libs, "library", "libraries"));
    if !segs.is_empty() {
        let n = segs.len();
        nodes.push(Node::group("Segments", Some(plural(n, "segment", "segments")), segs));
    }
    nodes.extend(list("Library search paths", rpaths, "path", "paths"));
    if let Some(u) = uuid {
        nodes.push(Node::leaf("UUID", format!("{}-{}-{}-{}-{}", &u[..8], &u[8..12], &u[12..16], &u[16..20], &u[20..]), Shape::Text));
    }
    facts.push(("Code signature", if signed { "Present (checked by macOS when it runs)".into() } else { "None".into() }));
    if encrypted {
        facts.push(("Encrypted", "Yes (App Store encryption): its code can't be read".into()));
    }
    if flags & 0x0020_0000 != 0 && ftype == 2 {
        facts.push(("Position independent", "Yes".into()));
    }
    Ok((nodes, facts))
}

// ---------- ELF ----------

fn machine(m: u16) -> String {
    match m {
        3 => "x86 (32-bit)".into(),
        62 => "x86-64".into(),
        40 => "ARM (32-bit)".into(),
        183 => "ARM64 (AArch64)".into(),
        243 => "RISC-V".into(),
        8 => "MIPS".into(),
        20 => "PowerPC".into(),
        21 => "PowerPC 64".into(),
        22 => "IBM S/390".into(),
        2 | 18 | 43 => "SPARC".into(),
        247 => "BPF".into(),
        258 => "LoongArch".into(),
        164 => "Qualcomm Hexagon".into(),
        _ => format!("Machine {m}"),
    }
}

fn elf(f: &mut Src, name: &str) -> Result<Tree, String> {
    let h = f.at(0, 64).ok_or("The header is cut off")?;
    let wide = match h.get(4) {
        Some(1) => false,
        Some(2) => true,
        _ => return Err("Not an ELF file".into()),
    };
    let e = End(h.get(5) != Some(&2));
    let osabi = h.get(7).copied().unwrap_or(0);
    let etype = e.u16(&h, 16).unwrap_or(0);
    let mach = e.u16(&h, 18).unwrap_or(0);
    let (phoff, shoff, phent, phnum, shent, shnum, shstr) = if wide {
        (e.u64(&h, 32), e.u64(&h, 40), e.u16(&h, 54), e.u16(&h, 56), e.u16(&h, 58), e.u16(&h, 60), e.u16(&h, 62))
    } else {
        (e.u32(&h, 28).map(u64::from), e.u32(&h, 32).map(u64::from), e.u16(&h, 42), e.u16(&h, 44), e.u16(&h, 46), e.u16(&h, 48), e.u16(&h, 50))
    };
    let (phoff, shoff) = (phoff.unwrap_or(0), shoff.unwrap_or(0));
    let (phent, phnum, shent, shnum, shstr) = (phent.unwrap_or(0) as usize, phnum.unwrap_or(0) as usize, shent.unwrap_or(0) as usize, shnum.unwrap_or(0) as usize, shstr.unwrap_or(0) as usize);
    // The program headers: an interpreter makes it a program, not a library.
    let mut interp = None;
    if phoff > 0 && phent >= if wide { 56 } else { 32 } {
        if let Some(ph) = f.at(phoff, (phent * phnum) as u64) {
            for i in 0..phnum {
                let o = i * phent;
                if e.u32(&ph, o) == Some(3) {
                    let (off, sz) = if wide { (e.u64(&ph, o + 8), e.u64(&ph, o + 32)) } else { (e.u32(&ph, o + 4).map(u64::from), e.u32(&ph, o + 16).map(u64::from)) };
                    if let (Some(off), Some(sz)) = (off, sz) {
                        interp = f.at(off, sz.min(4096)).and_then(|b| cstr(&b, 0));
                    }
                }
            }
        }
    }
    // The section headers, with their names.
    struct Sec {
        name: String,
        kind: u32,
        off: u64,
        size: u64,
        link: usize,
    }
    let mut secs: Vec<Sec> = Vec::new();
    if shoff > 0 && shent >= if wide { 64 } else { 40 } && shnum > 0 {
        if let Some(sh) = f.at(shoff, (shent * shnum) as u64) {
            let field = |i: usize, w: usize, n: usize| -> u64 {
                let o = i * shent;
                if wide { e.u64(&sh, o + w).unwrap_or(0) } else { e.u32(&sh, o + n).unwrap_or(0) as u64 }
            };
            let raw: Vec<(u32, u32, u64, u64, usize)> = (0..shnum).map(|i| (e.u32(&sh, i * shent).unwrap_or(0), e.u32(&sh, i * shent + 4).unwrap_or(0), field(i, 24, 16), field(i, 32, 20), e.u32(&sh, i * shent + if wide { 40 } else { 24 }).unwrap_or(0) as usize)).collect();
            let names = raw.get(shstr).and_then(|s| f.at(s.2, s.3)).unwrap_or_default();
            secs = raw.iter().map(|&(n, kind, off, size, link)| Sec { name: cstr(&names, n as usize).unwrap_or_default(), kind, off, size, link }).collect();
        }
    }
    let mut needed = Vec::new();
    let mut soname = None;
    let mut runpath = Vec::new();
    if let Some(dynsec) = secs.iter().find(|s| s.kind == 6) {
        let strtab = secs.get(dynsec.link).and_then(|s| f.at(s.off, s.size)).unwrap_or_default();
        if let Some(d) = f.at(dynsec.off, dynsec.size) {
            let step = if wide { 16 } else { 8 };
            for i in 0..d.len() / step {
                let o = i * step;
                let (tag, val) = if wide { (e.u64(&d, o).unwrap_or(0), e.u64(&d, o + 8).unwrap_or(0)) } else { (e.u32(&d, o).unwrap_or(0) as u64, e.u32(&d, o + 4).unwrap_or(0) as u64) };
                let s = || cstr(&strtab, val as usize).unwrap_or_default();
                match tag {
                    0 => break,
                    1 => needed.push(s()),
                    14 => soname = Some(s()),
                    15 | 29 => runpath.extend(s().split(':').filter(|p| !p.is_empty()).map(str::to_string)),
                    _ => {}
                }
            }
        }
    }
    let small = |f: &mut Src, n: &str, cap: u64| secs.iter().find(|s| s.name == n && s.size <= cap).and_then(|s| f.at(s.off, s.size));
    let comment = small(f, ".comment", 8192).map(|b| b.split(|&c| c == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect::<Vec<_>>()).unwrap_or_default();
    let build_id = small(f, ".note.gnu.build-id", 256).and_then(|b| {
        let namesz = e.u32(&b, 0)? as usize;
        let descsz = e.u32(&b, 4)? as usize;
        let at = 12 + namesz.div_ceil(4) * 4;
        Some(b.get(at..at + descsz)?.iter().map(|x| format!("{x:02x}")).collect::<String>())
    });
    let modinfo = small(f, ".modinfo", 65536).map(|b| b.split(|&c| c == 0).filter(|s| !s.is_empty()).filter_map(|s| String::from_utf8_lossy(s).split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect::<Vec<_>>()).unwrap_or_default();
    let what = match etype {
        1 if !modinfo.is_empty() => "Linux kernel module",
        1 => "Object file (not linked yet)",
        2 => "Program",
        3 if interp.is_some() => "Program (position independent)",
        3 => "Shared library",
        4 => "Core dump",
        _ => "ELF file",
    };
    let mut facts: Vec<(&'static str, String)> = vec![("Format", format!("ELF {} ({})", what.to_lowercase(), if wide { "64-bit" } else { "32-bit" })), ("Architecture", machine(mach))];
    let os = match osabi {
        3 => Some("Linux (GNU)"),
        9 => Some("FreeBSD"),
        12 => Some("OpenBSD"),
        2 => Some("NetBSD"),
        6 => Some("Solaris"),
        _ => None,
    };
    if let Some(os) = os {
        facts.push(("System", os.into()));
    }
    if let Some(i) = &interp {
        facts.push(("Loader", i.clone()));
    }
    if let Some(s) = &soname {
        facts.push(("Library name", s.clone()));
    }
    facts.push(("Libraries", needed.len().to_string()));
    if let Some(c) = comment.first() {
        facts.push(("Built with", c.clone()));
    }
    if !secs.is_empty() && !secs.iter().any(|s| s.name == ".symtab") {
        facts.push(("Symbols", "Stripped".into()));
    }
    let mut nodes = Vec::new();
    nodes.extend(list("Libraries it uses", needed, "library", "libraries"));
    nodes.extend(list("Library search paths", runpath, "path", "paths"));
    if !modinfo.is_empty() {
        for (k, v) in &modinfo {
            match k.as_str() {
                "description" => facts.push(("Description", v.clone())),
                "license" => facts.push(("Licence", v.clone())),
                "author" => facts.push(("Author", v.clone())),
                _ => {}
            }
        }
        let kids = modinfo.into_iter().take(MAX_LIST).map(|(k, v)| Node::leaf(k, v, Shape::Text)).collect();
        nodes.push(Node::group("Module information", None, kids));
    }
    let shown: Vec<(String, u64)> = secs.iter().filter(|s| !s.name.is_empty() && s.kind != 0).map(|s| (s.name.clone(), if s.kind == 8 { 0 } else { s.size })).collect();
    nodes.extend(sections_node("Sections", &shown));
    nodes.extend(list("Compilers", comment, "note", "notes"));
    if let Some(b) = build_id {
        nodes.push(Node::leaf("Build ID", b, Shape::Text));
    }
    Ok(Tree::made(name, nodes, facts))
}

// ---------- PE (Windows) ----------

fn pe(f: &mut Src, path: &Path, name: &str) -> Result<Tree, String> {
    let le = End(true);
    let dos = f.at(0, 64).ok_or("Too short")?;
    let at = le.u32(&dos, 0x3c).unwrap_or(0) as u64;
    let h = f.at(at, 24 + 240).ok_or("Not a Windows program (an MS-DOS one, perhaps)")?;
    if h.get(..4) != Some(b"PE\0\0") {
        return Err("An MS-DOS program, or not a program at all".into());
    }
    let nsec = le.u16(&h, 6).unwrap_or(0) as usize;
    let optsize = le.u16(&h, 20).unwrap_or(0) as u64;
    let chars = le.u16(&h, 22).unwrap_or(0);
    let opt = 24usize;
    let plus = le.u16(&h, opt) == Some(0x20b);
    let subsystem = le.u16(&h, opt + 68).unwrap_or(0);
    let dirs_at = opt + if plus { 112 } else { 96 };
    let ndirs = le.u32(&h, dirs_at - 4).unwrap_or(0).min(16) as usize;
    let dir = |i: usize| if i < ndirs { (le.u32(&h, dirs_at + i * 8).unwrap_or(0), le.u32(&h, dirs_at + i * 8 + 4).unwrap_or(0)) } else { (0, 0) };
    let table = f.at(at + 24 + optsize, (nsec * 40) as u64).unwrap_or_default();
    // (name, virtual address, virtual size, file offset, size in the file)
    let secs: Vec<(String, u32, u32, u32, u32)> = (0..nsec.min(table.len() / 40))
        .map(|i| {
            let o = i * 40;
            (cstr(&table[o..o + 8], 0).unwrap_or_default(), le.u32(&table, o + 12).unwrap_or(0), le.u32(&table, o + 8).unwrap_or(0), le.u32(&table, o + 20).unwrap_or(0), le.u32(&table, o + 16).unwrap_or(0))
        })
        .collect();
    let offset_of = |rva: u32| secs.iter().find(|s| rva >= s.1 && rva < s.1 + s.2.max(s.4)).map(|s| (rva - s.1) as u64 + s.3 as u64);
    // Reads a NUL-terminated name at an address.
    let name_at = |f: &mut Src, rva: u32| offset_of(rva).and_then(|o| f.at(o, 512)).and_then(|b| cstr(&b, 0));
    let mut imports = Vec::new();
    let (irva, isize_) = dir(1);
    if irva != 0 {
        if let Some(d) = offset_of(irva).and_then(|o| f.at(o, (isize_ as u64).clamp(20, 1 << 20))) {
            for i in 0..d.len() / 20 {
                let nrva = le.u32(&d, i * 20 + 12).unwrap_or(0);
                if nrva == 0 {
                    break;
                }
                if let Some(n) = name_at(f, nrva) {
                    imports.push(n);
                }
                if imports.len() >= MAX_LIST {
                    break;
                }
            }
        }
    }
    let mut exports = Vec::new();
    let mut export_name = None;
    let (erva, _) = dir(0);
    if erva != 0 {
        if let Some(d) = offset_of(erva).and_then(|o| f.at(o, 40)) {
            export_name = le.u32(&d, 12).and_then(|r| name_at(f, r));
            let n = le.u32(&d, 24).unwrap_or(0) as usize;
            let names = le.u32(&d, 32).unwrap_or(0);
            if let Some(arr) = offset_of(names).and_then(|o| f.at(o, (n.min(MAX_LIST) * 4) as u64)) {
                for i in 0..arr.len() / 4 {
                    if let Some(s) = le.u32(&arr, i * 4).and_then(|r| name_at(f, r)) {
                        exports.push(s);
                    }
                }
            }
        }
    }
    let dotnet = dir(14).0 != 0;
    let dll = chars & 0x2000 != 0;
    let program = crate::apps::pe::program_file(path).unwrap_or_default();
    let what = match (dotnet, dll, subsystem) {
        (_, _, 1) if !dll => "driver",
        (_, _, 10..=12) => "EFI program",
        (true, true, _) => ".NET library",
        (true, false, _) => ".NET program",
        (false, true, _) => "library (DLL)",
        (false, false, 3) => "command-line program",
        _ => "program",
    };
    let mut facts: Vec<(&'static str, String)> = vec![("Format", format!("Windows {what} ({})", if plus { "64-bit" } else { "32-bit" }))];
    if let Some(a) = &program.arch {
        facts.push(("Architecture", a.clone()));
    }
    for (k, v) in [("Product", &program.product), ("Description", &program.description), ("Company", &program.company), ("Version", &program.product_version), ("Copyright", &program.copyright)] {
        if let Some(v) = v {
            facts.push((k, v.clone()));
        }
    }
    facts.push(("Libraries", imports.len().to_string()));
    if !exports.is_empty() {
        facts.push(("Exports", exports.len().to_string()));
    }
    facts.push(("Signature", if program.signed { "Present (Windows checks it when it runs)".into() } else { "None".into() }));
    let mut nodes = Vec::new();
    nodes.extend(list("Libraries it uses", imports, "library", "libraries"));
    if let Some(n) = export_name.filter(|n| !n.is_empty()) {
        nodes.push(Node::leaf("Exported as", n, Shape::Text));
    }
    nodes.extend(list("Functions it exports", exports, "function", "functions"));
    let shown: Vec<(String, u64)> = secs.iter().map(|s| (s.0.clone(), s.4 as u64)).collect();
    nodes.extend(sections_node("Sections", &shown));
    Ok(Tree::made(name, nodes, facts))
}

// ---------- WebAssembly ----------

/// An unsigned LEB128 number at `*o`.
fn leb(d: &[u8], o: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *d.get(*o)?;
        *o += 1;
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

fn wname(d: &[u8], o: &mut usize) -> Option<String> {
    let n = leb(d, o)? as usize;
    let s = d.get(*o..*o + n)?;
    *o += n;
    Some(String::from_utf8_lossy(s).into_owned())
}

/// Limits (tables and memories): (minimum, maximum).
fn limits(d: &[u8], o: &mut usize) -> Option<(u64, Option<u64>)> {
    let flag = *d.get(*o)?;
    *o += 1;
    let min = leb(d, o)?;
    let max = if flag & 1 != 0 { Some(leb(d, o)?) } else { None };
    Some((min, max))
}

fn wasm(f: &mut Src, name: &str) -> Result<Tree, String> {
    let h = f.at(0, 8).ok_or("Too short")?;
    let version = u32::from_le_bytes(h[4..8].try_into().unwrap());
    let mut off = 8u64;
    let mut secs: Vec<(String, u64)> = Vec::new();
    let mut imports: Vec<Node> = Vec::new();
    let mut exports: Vec<Node> = Vec::new();
    let mut producers: Vec<Node> = Vec::new();
    let mut language = None;
    let (mut funcs, mut imported_funcs) = (0u64, 0u64);
    let mut memory = None;
    let mut modules = std::collections::BTreeSet::new();
    let kind = |k: u8| match k {
        0 => "function",
        1 => "table",
        2 => "memory",
        3 => "global",
        4 => "tag",
        _ => "other",
    };
    while off < f.len && secs.len() < 10_000 {
        let Some(hb) = f.at(off, 11) else { break };
        let id = hb[0];
        let mut o = 1;
        let Some(size) = leb(&hb, &mut o) else { break };
        let body = off + o as u64;
        let label = match id {
            0 => None,
            1 => Some("Types"),
            2 => Some("Imports"),
            3 => Some("Functions"),
            4 => Some("Tables"),
            5 => Some("Memory"),
            6 => Some("Globals"),
            7 => Some("Exports"),
            8 => Some("Start"),
            9 => Some("Elements"),
            10 => Some("Code"),
            11 => Some("Data"),
            12 => Some("Data count"),
            13 => Some("Tags"),
            _ => Some("Unknown"),
        };
        match id {
            0 => {
                // A custom section: its name, and what made the module.
                let d = f.at(body, size.min(1 << 20)).unwrap_or_default();
                let mut p = 0;
                let cname = wname(&d, &mut p).unwrap_or_default();
                if cname == "producers" {
                    let n = leb(&d, &mut p).unwrap_or(0);
                    for _ in 0..n.min(64) {
                        let Some(field) = wname(&d, &mut p) else { break };
                        let m = leb(&d, &mut p).unwrap_or(0);
                        let mut vals = Vec::new();
                        for _ in 0..m.min(64) {
                            let (Some(v), Some(ver)) = (wname(&d, &mut p), wname(&d, &mut p)) else { break };
                            vals.push(if ver.is_empty() { v } else { format!("{v} {ver}") });
                        }
                        if field == "language" {
                            language = vals.first().cloned();
                        }
                        let key = match field.as_str() {
                            "language" => "Language",
                            "processed-by" => "Made by",
                            "sdk" => "SDK",
                            _ => "Other",
                        };
                        producers.push(Node::leaf(key, vals.join(", "), Shape::Text));
                    }
                }
                secs.push((format!("Custom: {cname}"), size));
            }
            2 | 7 => {
                let d = f.at(body, size).ok_or("A section is cut off")?;
                let mut p = 0;
                let n = leb(&d, &mut p).unwrap_or(0);
                for _ in 0..n.min(1_000_000) {
                    if id == 2 {
                        let (Some(m), Some(field)) = (wname(&d, &mut p), wname(&d, &mut p)) else { break };
                        let Some(&k) = d.get(p) else { break };
                        p += 1;
                        let ok = match k {
                            0 => {
                                imported_funcs += 1;
                                leb(&d, &mut p).is_some()
                            }
                            1 => {
                                p += 1;
                                limits(&d, &mut p).is_some()
                            }
                            2 => match limits(&d, &mut p) {
                                Some(l) => {
                                    memory.get_or_insert(l);
                                    true
                                }
                                None => false,
                            },
                            3 => {
                                p += 2;
                                true
                            }
                            4 => {
                                p += 1;
                                leb(&d, &mut p).is_some()
                            }
                            _ => false,
                        };
                        if !ok {
                            break;
                        }
                        if imports.len() < MAX_LIST {
                            imports.push(Node::leaf(format!("{m}.{field}"), kind(k), Shape::Text));
                        }
                        modules.insert(m);
                    } else {
                        let Some(field) = wname(&d, &mut p) else { break };
                        let Some(&k) = d.get(p) else { break };
                        p += 1;
                        if leb(&d, &mut p).is_none() {
                            break;
                        }
                        if exports.len() < MAX_LIST {
                            exports.push(Node::leaf(field, kind(k), Shape::Text));
                        }
                    }
                }
            }
            3 => {
                let d = f.at(body, 10).unwrap_or_default();
                funcs = leb(&d, &mut 0).unwrap_or(0);
            }
            5 => {
                let d = f.at(body, 32).unwrap_or_default();
                let mut p = 0;
                if leb(&d, &mut p).unwrap_or(0) > 0 {
                    memory = limits(&d, &mut p).or(memory);
                }
            }
            _ => {}
        }
        if let Some(l) = label {
            secs.push((l.to_string(), size));
        }
        off = body + size;
    }
    let mut facts: Vec<(&'static str, String)> = vec![("Format", format!("WebAssembly module (version {version})"))];
    if let Some(l) = &language {
        facts.push(("Language", l.clone()));
    }
    facts.push(("Functions", format!("{} ({} imported)", funcs + imported_funcs, imported_funcs)));
    facts.push(("Imports", format!("{} from {}", imports.len(), plural(modules.len(), "module", "modules"))));
    facts.push(("Exports", exports.len().to_string()));
    if let Some((min, max)) = memory {
        let pages = |p: u64| crate::scan::human(p * 65536);
        facts.push(("Memory", match max { Some(m) => format!("{} to start, up to {}", pages(min), pages(m)), None => format!("{} to start", pages(min)) }));
    }
    let mut nodes = Vec::new();
    if !producers.is_empty() {
        nodes.push(Node::group("Made with", None, producers));
    }
    if !imports.is_empty() {
        let n = imports.len();
        nodes.push(Node::group("Imports", Some(plural(n, "import", "imports")), imports));
    }
    if !exports.is_empty() {
        let n = exports.len();
        nodes.push(Node::group("Exports", Some(plural(n, "export", "exports")), exports));
    }
    nodes.extend(sections_node("Sections", &secs));
    Ok(Tree::made(name, nodes, facts))
}

// ---------- asar ----------

/// An Electron `.asar` archive's file list, from the JSON table at its start.
fn asar(f: &mut Src) -> Result<(crate::fsys::archive::Index, Vec<(&'static str, String)>), String> {
    let h = f.at(0, 16).ok_or("Too short")?;
    let le = End(true);
    if le.u32(&h, 0) != Some(4) {
        return Err("Not an Electron archive".into());
    }
    let len = le.u32(&h, 12).unwrap_or(0) as u64;
    let json = f.at(16, len).ok_or("The archive's table of contents is cut off or too large")?;
    let v: serde_json::Value = serde_json::from_slice(&json).map_err(|e| format!("Couldn't read the table of contents: {e}"))?;
    let mut ix = crate::fsys::archive::Index { items: Vec::new(), unsafe_names: 0, encrypted: 0 };
    let mut unpacked = 0usize;
    let mut links = 0usize;
    fn walk(v: &serde_json::Value, prefix: &str, ix: &mut crate::fsys::archive::Index, unpacked: &mut usize, links: &mut usize, depth: usize) {
        let Some(files) = v.get("files").and_then(|f| f.as_object()) else { return };
        for (name, e) in files {
            if ix.items.len() >= 1_000_000 || depth > 64 {
                return;
            }
            if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
                ix.unsafe_names += 1;
                continue;
            }
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if e.get("files").is_some() {
                ix.items.push(crate::fsys::archive::Item { path: path.clone(), is_dir: true, size: 0, modified: 0, packed: None });
                walk(e, &path, ix, unpacked, links, depth + 1);
            } else {
                if e.get("link").is_some() {
                    *links += 1;
                }
                if e.get("unpacked").and_then(|u| u.as_bool()) == Some(true) {
                    *unpacked += 1;
                }
                let size = e.get("size").and_then(|s| s.as_u64().or_else(|| s.as_str()?.parse().ok())).unwrap_or(0);
                ix.items.push(crate::fsys::archive::Item { path, is_dir: false, size, modified: 0, packed: None });
            }
        }
    }
    walk(&v, "", &mut ix, &mut unpacked, &mut links, 0);
    let mut facts = vec![("Format", "Electron app archive (asar), not compressed".to_string())];
    if unpacked > 0 {
        facts.push(("Kept outside", format!("{} in the .asar.unpacked folder beside it", plural(unpacked, "file is", "files are"))));
    }
    if links > 0 {
        facts.push(("Links", plural(links, "link", "links")));
    }
    Ok((ix, facts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(path: &Path) -> Tree {
        match read(path).unwrap() {
            Shown::Tree(t) => t,
            Shown::Listing(..) => panic!("a listing"),
        }
    }

    fn fact<'a>(t: &'a Tree, k: &str) -> &'a str {
        t.facts.iter().find(|f| f.0 == k).map(|f| f.1.as_str()).unwrap_or_else(|| panic!("no {k} in {:?}", t.facts))
    }

    /// A thin 64-bit Mach-O library with a build version, one library and a segment.
    fn macho_lib() -> Vec<u8> {
        let mut cmds = Vec::new();
        // LC_ID_DYLIB
        let name = b"@rpath/libdemo.dylib\0\0\0\0";
        cmds.extend(0xdu32.to_le_bytes());
        cmds.extend(((24 + name.len()) as u32).to_le_bytes());
        cmds.extend(24u32.to_le_bytes());
        cmds.extend(0u32.to_le_bytes());
        cmds.extend(0x0001_0200u32.to_le_bytes());
        cmds.extend(0x0001_0000u32.to_le_bytes());
        cmds.extend(name);
        // LC_LOAD_DYLIB
        let lib = b"/usr/lib/libSystem.B.dylib\0\0\0\0\0\0";
        cmds.extend(0xcu32.to_le_bytes());
        cmds.extend(((24 + lib.len()) as u32).to_le_bytes());
        cmds.extend(24u32.to_le_bytes());
        cmds.extend([0u8; 12]);
        cmds.extend(lib);
        // LC_BUILD_VERSION: macOS 13.0, SDK 14.2
        cmds.extend(0x32u32.to_le_bytes());
        cmds.extend(24u32.to_le_bytes());
        cmds.extend(1u32.to_le_bytes());
        cmds.extend(0x000d_0000u32.to_le_bytes());
        cmds.extend(0x000e_0200u32.to_le_bytes());
        cmds.extend(0u32.to_le_bytes());
        // LC_SEGMENT_64 __TEXT with one section __text
        cmds.extend(0x19u32.to_le_bytes());
        cmds.extend((72u32 + 80).to_le_bytes());
        let mut seg = [0u8; 16];
        seg[..6].copy_from_slice(b"__TEXT");
        cmds.extend(seg);
        cmds.extend(0u64.to_le_bytes());
        cmds.extend(0x4000u64.to_le_bytes());
        cmds.extend([0u8; 16]);
        cmds.extend([0u8; 8]);
        cmds.extend(1u32.to_le_bytes());
        cmds.extend(0u32.to_le_bytes());
        let mut sect = [0u8; 80];
        sect[..6].copy_from_slice(b"__text");
        sect[16..22].copy_from_slice(b"__TEXT");
        sect[40..48].copy_from_slice(&1234u64.to_le_bytes());
        cmds.extend(sect);
        let mut m = Vec::new();
        m.extend([0xcf, 0xfa, 0xed, 0xfe]);
        m.extend(0x0100_000cu32.to_le_bytes());
        m.extend(0u32.to_le_bytes());
        m.extend(6u32.to_le_bytes());
        m.extend(4u32.to_le_bytes());
        m.extend((cmds.len() as u32).to_le_bytes());
        m.extend(0u32.to_le_bytes());
        m.extend(0u32.to_le_bytes());
        m.extend(cmds);
        m
    }

    #[test]
    fn reads_mach_o_and_universal() {
        let dir = std::env::temp_dir().join(format!("fs-prog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lib = macho_lib();
        assert!(signed(&lib));
        let p = dir.join("libdemo.dylib");
        std::fs::write(&p, &lib).unwrap();
        let t = tree(&p);
        assert_eq!(fact(&t, "Format"), "Mach-O dynamic library (64-bit)");
        assert_eq!(fact(&t, "Architecture"), "arm64 (Apple silicon)");
        assert_eq!(fact(&t, "Runs on"), "macOS 13.0 or later");
        assert_eq!(fact(&t, "Install name"), "@rpath/libdemo.dylib");
        assert_eq!(fact(&t, "Version"), "1.2");
        let libs = t.root.children.iter().find(|n| n.key == "Libraries it uses").unwrap();
        assert_eq!(libs.children[0].value, "/usr/lib/libSystem.B.dylib");
        let segs = t.root.children.iter().find(|n| n.key == "Segments").unwrap();
        assert_eq!(segs.children[0].children[0].key, "__text");

        // The same library twice in a universal binary.
        let mut fat = Vec::new();
        fat.extend([0xca, 0xfe, 0xba, 0xbe]);
        fat.extend(2u32.to_be_bytes());
        for (i, cpu) in [0x0100_0007u32, 0x0100_000c].iter().enumerate() {
            fat.extend(cpu.to_be_bytes());
            fat.extend(3u32.to_be_bytes());
            fat.extend((4096u32 * (i as u32 + 1)).to_be_bytes());
            fat.extend((lib.len() as u32).to_be_bytes());
            fat.extend(12u32.to_be_bytes());
        }
        fat.resize(4096, 0);
        fat.extend(&lib);
        fat.resize(8192, 0);
        fat.extend(&lib);
        assert!(signed(&fat));
        let p = dir.join("demo");
        std::fs::write(&p, &fat).unwrap();
        let t = tree(&p);
        assert_eq!(fact(&t, "Architectures"), "x86_64, arm64");
        assert_eq!(fact(&t, "Install name"), "@rpath/libdemo.dylib");
        assert_eq!(t.root.children[0].children.len(), 2);
        // A Java class file isn't a universal binary.
        assert!(!signed(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_elf_libraries() {
        // The test program itself, on Linux.
        let exe = std::env::current_exe().unwrap();
        let head = std::fs::read(&exe).map(|b| b[..64].to_vec()).unwrap_or_default();
        if !head.starts_with(b"\x7fELF") {
            return;
        }
        let t = tree(&exe);
        assert!(fact(&t, "Format").starts_with("ELF program"), "{:?}", t.facts);
        assert!(t.root.children.iter().any(|n| n.key == "Libraries it uses" && n.children.iter().any(|c| c.value.starts_with("libc.so"))));
        assert!(t.root.children.iter().any(|n| n.key == "Sections" && n.children.iter().any(|c| c.key == ".text")));
    }

    #[test]
    fn reads_wasm_and_asar() {
        let dir = std::env::temp_dir().join(format!("fs-wasm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut w = b"\0asm\x01\0\0\0".to_vec();
        // Types: one () -> ()
        w.extend([1, 4, 1, 0x60, 0, 0]);
        // Imports: env.log (function 0), env.memory (memory, 1 page min)
        let mut imp = vec![2u8];
        imp.extend([3, b'e', b'n', b'v', 3, b'l', b'o', b'g', 0, 0]);
        imp.extend([3, b'e', b'n', b'v', 6, b'm', b'e', b'm', b'o', b'r', b'y', 2, 0, 1]);
        w.push(2);
        w.push(imp.len() as u8);
        w.extend(&imp);
        // Functions: two
        w.extend([3, 3, 2, 0, 0]);
        // Exports: run (function 1)
        w.extend([7, 7, 1, 3, b'r', b'u', b'n', 0, 1]);
        // producers: language Rust
        let mut prod = vec![9u8];
        prod.extend(b"producers");
        prod.extend([1, 8]);
        prod.extend(b"language");
        prod.extend([1, 4]);
        prod.extend(b"Rust");
        prod.push(0);
        w.push(0);
        w.push(prod.len() as u8);
        w.extend(&prod);
        let p = dir.join("demo.wasm");
        std::fs::write(&p, &w).unwrap();
        let t = tree(&p);
        assert_eq!(fact(&t, "Language"), "Rust");
        assert_eq!(fact(&t, "Functions"), "3 (1 imported)");
        assert_eq!(fact(&t, "Imports"), "2 from 1 module");
        assert_eq!(fact(&t, "Exports"), "1");
        assert_eq!(fact(&t, "Memory"), "64.0 KB to start");

        let json = br#"{"files":{"package.json":{"size":120,"offset":"0"},"dist":{"files":{"main.js":{"size":"4000","offset":"120"},"native.node":{"size":9,"unpacked":true}}},"../evil":{"size":1,"offset":"0"}}}"#;
        let mut a = Vec::new();
        a.extend(4u32.to_le_bytes());
        a.extend((json.len() as u32 + 8).to_le_bytes());
        a.extend((json.len() as u32 + 4).to_le_bytes());
        a.extend((json.len() as u32).to_le_bytes());
        a.extend(json);
        let p = dir.join("app.asar");
        std::fs::write(&p, &a).unwrap();
        let Shown::Listing(ix, facts) = read(&p).unwrap() else { panic!() };
        assert_eq!(ix.items.len(), 4);
        assert_eq!(ix.unsafe_names, 1);
        assert!(ix.items.iter().any(|i| i.path == "dist/main.js" && i.size == 4000));
        assert!(facts.iter().any(|f| f.0 == "Kept outside"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
