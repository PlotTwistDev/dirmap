//! Folders on servers: SFTP, FTP (and FTPS) and WebDAV, browsed and changed as if they were on
//! disk.
//!
//! A remote path is the server's address followed by the path there, for example
//! `sftp://rich@render01/home/rich/shots`. `PathBuf` keeps it (as `sftp:/rich@render01/…`, which
//! is relative on every system, so local file calls never touch it by accident); `split` reads it
//! back. Every function here can wait on the network, so call them from worker threads only.
//!
//! One connection per server is kept open and shared. Questions for the user (an unknown server
//! key, a password) go through `set_asker`, which the UI answers in a window while the worker
//! waits. Passwords are never written to dirmap's own files: they are kept only in the system
//! keychain, and only when the user ticks "Remember".

mod dav;
pub mod edit;
mod ftp;
mod sftp;

use super::listing::Entry;
use crate::transfer::Ctl;
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The kinds of server dirmap can talk to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum Scheme {
    Sftp,
    Ftp,
    Ftps,
    Dav,
    Davs,
}

impl Scheme {
    pub const ALL: [Scheme; 5] = [Scheme::Sftp, Scheme::Ftp, Scheme::Ftps, Scheme::Dav, Scheme::Davs];

    pub fn prefix(self) -> &'static str {
        match self {
            Scheme::Sftp => "sftp",
            Scheme::Ftp => "ftp",
            Scheme::Ftps => "ftps",
            Scheme::Dav => "dav",
            Scheme::Davs => "davs",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Scheme::Sftp => "SFTP (SSH)",
            Scheme::Ftp => "FTP (not encrypted)",
            Scheme::Ftps => "FTPS (FTP over TLS)",
            Scheme::Dav => "WebDAV (http, not encrypted)",
            Scheme::Davs => "WebDAV (https)",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Scheme::Sftp => 22,
            Scheme::Ftp | Scheme::Ftps => 21,
            Scheme::Dav => 80,
            Scheme::Davs => 443,
        }
    }

    /// Sends passwords and files unencrypted.
    pub fn insecure(self) -> bool {
        matches!(self, Scheme::Ftp | Scheme::Dav)
    }

    fn from_prefix(s: &str) -> Option<Scheme> {
        Some(match s.to_ascii_lowercase().as_str() {
            "sftp" | "ssh" | "scp" => Scheme::Sftp,
            "ftp" => Scheme::Ftp,
            "ftps" | "ftpes" => Scheme::Ftps,
            "dav" | "webdav" | "http" => Scheme::Dav,
            "davs" | "webdavs" | "https" => Scheme::Davs,
            _ => return None,
        })
    }
}

/// A server and the account on it.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Site {
    pub scheme: Scheme,
    pub user: String,
    pub host: String,
    pub port: u16,
}

impl Site {
    /// `sftp://rich@render01` (the port only when it isn't the usual one).
    pub fn url(&self) -> String {
        let user = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
        let port = if self.port == self.scheme.default_port() { String::new() } else { format!(":{}", self.port) };
        format!("{}://{user}{}{port}", self.scheme.prefix(), self.host)
    }

    /// `rich@render01`, for messages.
    pub fn short(&self) -> String {
        if self.user.is_empty() { self.host.clone() } else { format!("{}@{}", self.user, self.host) }
    }

    /// The keychain account a password for this site is kept under.
    fn account(&self) -> String {
        format!("{}://{}@{}:{}", self.scheme.prefix(), self.user, self.host, self.port)
    }
}

/// The user's name on this computer, used when an SFTP address names no user (as ssh does).
pub fn local_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default()
}

/// Parse `user@host:port` for a scheme.
fn parse_authority(scheme: Scheme, auth: &str) -> Option<Site> {
    let (user, hostport) = match auth.rsplit_once('@') {
        Some((u, h)) => (u.to_string(), h),
        None => (if scheme == Scheme::Sftp { local_user() } else { String::new() }, auth),
    };
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        // [::1]:22
        let (h, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':').map(|p| p.parse().ok()).unwrap_or(Some(scheme.default_port()))?;
        (format!("[{h}]"), port)
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') => (h.to_string(), p.parse().ok()?),
            _ => (hostport.to_string(), scheme.default_port()),
        }
    };
    if host.is_empty() || host.contains(['/', '\\', ' ']) {
        return None;
    }
    // `user:password@host`: the password is kept in memory for this run and taken out of the
    // address, so it never reaches the address bar, history, Recent, saved sites or the log.
    let (user, password) = match user.split_once(':') {
        Some((u, p)) => (u.to_string(), Some(percent_decode(p))),
        None => (user, None),
    };
    let site = Site { scheme, user, host: host.to_ascii_lowercase(), port };
    if let Some(p) = password.filter(|p| !p.is_empty()) {
        keep_session_secret(&site.account(), &p);
    }
    Some(site)
}

/// For a remote path: the server and the path on it (always starting with '/'). Decided by the
/// first two parts of the path, so it works with either kind of slash.
pub fn split(path: &Path) -> Option<(Site, String)> {
    let mut comps = path.components();
    let Some(Component::Normal(first)) = comps.next() else { return None };
    let first = first.to_str()?;
    let scheme = Scheme::from_prefix(first.strip_suffix(':')?)?;
    let Some(Component::Normal(auth)) = comps.next() else { return None };
    let site = parse_authority(scheme, auth.to_str()?)?;
    let mut rest = String::new();
    for c in comps {
        if let Component::Normal(n) = c {
            rest.push('/');
            rest.push_str(&n.to_string_lossy());
        }
    }
    if rest.is_empty() {
        rest.push('/');
    }
    Some((site, rest))
}

pub fn is_remote(path: &Path) -> bool {
    split(path).is_some()
}

/// The path for a place on a server.
pub fn path_of(site: &Site, remote: &str) -> PathBuf {
    let r = remote.trim_end_matches('/');
    let r = if r.is_empty() || r.starts_with('/') { r.to_string() } else { format!("/{r}") };
    PathBuf::from(format!("{}{}", site.url(), if r.is_empty() { "/" } else { &r }))
}

/// A remote path as an address to show and type: `sftp://rich@render01/home/rich`.
pub fn show(path: &Path) -> Option<String> {
    let (site, p) = split(path)?;
    Some(format!("{}{}", site.url(), p))
}

/// The server's top folder (`sftp://rich@render01/`): it has no parent.
pub fn is_root(path: &Path) -> bool {
    split(path).is_some_and(|(_, p)| p == "/")
}

/// The folder above, staying on the server.
pub fn parent(path: &Path) -> Option<PathBuf> {
    let (site, p) = split(path)?;
    if p == "/" {
        return None;
    }
    let up = p.rsplit_once('/').map(|(a, _)| a).unwrap_or("");
    Some(path_of(&site, up))
}

/// Read a typed address (`sftp://host/dir`, `ftp://user@host`, `https://host/dav`) as a remote
/// path. `None` if it isn't one.
pub fn parse(s: &str) -> Option<PathBuf> {
    let s = s.trim();
    let (scheme, rest) = s.split_once("://")?;
    let scheme = Scheme::from_prefix(scheme)?;
    let (auth, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let site = parse_authority(scheme, auth)?;
    let path = percent_decode(path);
    Some(path_of(&site, &path))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Items and what the server says about each: (name or relative path, meta).
pub type Listed = Vec<(String, Meta)>;

/// What a server says about one item.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meta {
    pub is_dir: bool,
    pub is_link: bool,
    pub len: u64,
    /// Seconds since the Unix epoch, 0 when unknown.
    pub modified: i64,
    /// Unix permission bits (0o755), when the server says.
    pub mode: Option<u32>,
    /// Owner and group ids, when the server says.
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

impl Meta {
    pub fn modified_time(&self) -> Option<SystemTime> {
        (self.modified > 0).then(|| UNIX_EPOCH + Duration::from_secs(self.modified as u64))
    }
}

/// One way of talking to a server. Paths are absolute paths there, with '/'.
trait Backend: Send + Sync {
    fn stat(&self, p: &str) -> io::Result<Meta>;
    fn list(&self, p: &str) -> io::Result<Vec<(String, Meta)>>;
    fn mkdir(&self, p: &str) -> io::Result<()>;
    fn rmdir(&self, p: &str) -> io::Result<()>;
    fn rm(&self, p: &str) -> io::Result<()>;
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    /// Download, calling `tick` with each piece's size; it returns false to stop.
    fn get(&self, p: &str, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()>;
    /// Upload (replacing what's there).
    fn put(&self, p: &str, input: &mut dyn Read, len: u64, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()>;
    /// Read from `offset` on, to continue a download. Unsupported where the server can't.
    fn get_from(&self, p: &str, offset: u64, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
        if offset == 0 { self.get(p, out, tick) } else { Err(io::Error::new(io::ErrorKind::Unsupported, "can't continue part-way")) }
    }
    /// Write from `offset` on, to continue an upload. Unsupported where the server can't.
    fn put_at(&self, p: &str, offset: u64, input: &mut dyn Read, len: u64, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
        if offset == 0 { self.put(p, input, len, tick) } else { Err(io::Error::new(io::ErrorKind::Unsupported, "can't continue part-way")) }
    }
    /// Change an item's Unix permission bits.
    fn chmod(&self, _p: &str, _mode: u32) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "This kind of server can't change permissions."))
    }
    /// Where a symbolic link points.
    fn readlink(&self, _p: &str) -> io::Result<String> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "This kind of server doesn't say where links point."))
    }
    /// Set the modified time, where the server allows it.
    fn touch(&self, _p: &str, _modified: i64) -> io::Result<()> {
        Ok(())
    }
    /// The folder the account starts in.
    fn home(&self) -> io::Result<String>;
    /// Still connected.
    fn alive(&self) -> bool;
}

// ---------------------------------------------------------------------------------------------
// Questions for the user.

/// What a worker needs the user to decide.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// The first connection to an SSH server: is this its key?
    NewHostKey { site: String, algorithm: String, fingerprint: String },
    /// The server's key isn't the one seen before. Never connected; this only explains why.
    ChangedHostKey { site: String, algorithm: String, fingerprint: String, known_hosts: String },
    /// A password for the account (`retry` after a wrong one).
    Password { site: String, retry: bool },
    /// The passphrase for an SSH key file.
    Passphrase { key: String, retry: bool },
    /// The protocol sends the password and files unencrypted (FTP, http WebDAV): connect
    /// anyway? `Trust { always }` remembers the answer for this site.
    Insecure { site: String },
    /// A file being edited here was saved, but the server's copy changed since it was
    /// fetched: send it anyway (`Trust`)?
    Overwrite { site: String, name: String },
    /// A server file is opened to edit, and a copy of it from an earlier session is already
    /// here, which may hold changes that were never sent (Q-007). Answered `Copy(..)` or Cancel.
    EditCopy { site: String, name: String, local: String },
}

/// The user's answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Go ahead (a server's key): once, or remember it.
    Trust { always: bool },
    /// A password or passphrase, and whether to keep it in the system keychain.
    Secret { text: String, remember: bool },
    /// What to do with an edit copy already here (`Ask::EditCopy`).
    Copy(edit::KeepCopy),
    Cancel,
}

type Asker = Box<dyn Fn(Ask) -> Answer + Send + Sync>;

fn asker() -> &'static Mutex<Option<Arc<Asker>>> {
    static A: OnceLock<Mutex<Option<Arc<Asker>>>> = OnceLock::new();
    A.get_or_init(|| Mutex::new(None))
}

/// Who answers questions (the UI). Without one, every question is answered Cancel.
pub fn set_asker(f: impl Fn(Ask) -> Answer + Send + Sync + 'static) {
    *asker().lock().unwrap() = Some(Arc::new(Box::new(f)));
}

/// Ask the user, waiting for the answer. Only one question at a time.
fn ask(q: Ask) -> Answer {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let f = asker().lock().unwrap().clone();
    match f {
        Some(f) => f(q),
        None => Answer::Cancel,
    }
}

// ---------------------------------------------------------------------------------------------
// The system keychain (Windows Credential Manager, macOS Keychain, the Secret Service on Linux).

const KEYCHAIN_SERVICE: &str = "dirmap";

/// Run off any async runtime: the keychain libraries may start their own.
fn off_runtime<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| s.spawn(f).join().expect("keychain thread"))
}

pub fn keychain_get(account: &str) -> Option<String> {
    let account = account.to_string();
    off_runtime(move || keyring::Entry::new(KEYCHAIN_SERVICE, &account).ok()?.get_password().ok())
}

pub fn keychain_set(account: &str, secret: &str) -> Result<(), String> {
    let (account, secret) = (account.to_string(), secret.to_string());
    off_runtime(move || {
        keyring::Entry::new(KEYCHAIN_SERVICE, &account).and_then(|e| e.set_password(&secret)).map_err(|e| format!("The system keychain didn't take it: {e}"))
    })
}

pub fn keychain_forget(account: &str) {
    let account = account.to_string();
    off_runtime(move || {
        if let Ok(e) = keyring::Entry::new(KEYCHAIN_SERVICE, &account) {
            let _ = e.delete_credential();
        }
    })
}

/// Forget the saved password for a server address, if there is one.
pub fn forget_password(url: &str) {
    if let Some((site, _)) = parse(url).as_deref().and_then(split) {
        keychain_forget(&site.account());
    }
}

/// The password for a site: the keychain's, else the user's (kept if they say so). `tried`
/// is the one that just failed, so it isn't offered again.
/// Passwords and passphrases given while dirmap runs, so the extra connections made for
/// transfers don't ask again. Only in memory: never written anywhere.
fn session() -> &'static Mutex<HashMap<String, String>> {
    static S: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub(super) fn session_secret(account: &str) -> Option<String> {
    session().lock().unwrap_or_else(|e| e.into_inner()).get(account).cloned()
}

pub(super) fn keep_session_secret(account: &str, secret: &str) {
    session().lock().unwrap_or_else(|e| e.into_inner()).insert(account.to_string(), secret.to_string());
}

fn password_for(site: &Site, tried: Option<&str>) -> Option<String> {
    if tried.is_none()
        && let Some(p) = session_secret(&site.account())
    {
        return Some(p);
    }
    if tried.is_some() {
        session().lock().unwrap_or_else(|e| e.into_inner()).remove(&site.account());
    }
    if tried.is_none()
        && let Some(p) = keychain_get(&site.account())
    {
        return Some(p);
    }
    if tried.is_some() {
        // A wrong saved password is forgotten.
        if keychain_get(&site.account()).as_deref() == tried {
            keychain_forget(&site.account());
        }
    }
    match ask(Ask::Password { site: site.url(), retry: tried.is_some() }) {
        Answer::Secret { text, remember } => {
            if remember {
                let _ = keychain_set(&site.account(), &text);
            }
            keep_session_secret(&site.account(), &text);
            Some(text)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Connections.

/// Settings for a site that aren't in its address.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// An SSH key file to try first.
    pub key: Option<PathBuf>,
    /// The user has agreed to connect to this site although it isn't encrypted.
    pub allow_insecure: bool,
}

fn options() -> &'static Mutex<HashMap<String, Options>> {
    static O: OnceLock<Mutex<HashMap<String, Options>>> = OnceLock::new();
    O.get_or_init(Default::default)
}

/// Tell connections to this address (`sftp://rich@render01`) what else to use.
pub fn set_options(url: &str, o: Options) {
    if let Some((site, _)) = parse(url).as_deref().and_then(split) {
        options().lock().unwrap().insert(site.url(), o);
    }
}

type Slot = Arc<Mutex<Option<Arc<dyn Backend>>>>;

fn pool() -> &'static Mutex<HashMap<(Site, u8), Slot>> {
    static P: OnceLock<Mutex<HashMap<(Site, u8), Slot>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

thread_local! {
    /// Which of a site's connections this thread uses: 0 for browsing, 1… for transfers, so a
    /// long download never makes the file list wait.
    static LANE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// Use connection `lane` (1… for transfer workers) for every server call from this thread.
pub fn set_lane(lane: u8) {
    LANE.with(|l| l.set(lane));
}

/// The open connection to a site, connecting (and asking for what's needed) first if there
/// isn't one. Connections to one site are made one at a time.
fn conn(site: &Site) -> io::Result<Arc<dyn Backend>> {
    let lane = LANE.with(|l| l.get());
    let slot = pool().lock().unwrap().entry((site.clone(), lane)).or_default().clone();
    let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = s.as_ref()
        && c.alive()
    {
        return Ok(c.clone());
    }
    *s = None;
    let c = open(site)?;
    *s = Some(c.clone());
    Ok(c)
}

/// A new connection to a site (not kept in the pool), after the unencrypted-protocol check.
fn open(site: &Site) -> io::Result<Arc<dyn Backend>> {
    let opts = options().lock().unwrap().get(&site.url()).cloned().unwrap_or_default();
    if site.scheme.insecure() && !opts.allow_insecure && !insecure_allowed(site) {
        match ask(Ask::Insecure { site: site.url() }) {
            Answer::Trust { .. } => allow_insecure(site),
            _ => return Err(io::Error::new(io::ErrorKind::Interrupted, "Not connected: the connection wouldn't be encrypted.")),
        }
    }
    note(site, false, format!("Connecting to {} ({})…", site.short(), site.scheme.title()));
    let t = std::time::Instant::now();
    let r: io::Result<Arc<dyn Backend>> = match site.scheme {
        Scheme::Sftp => sftp::Sftp::connect(site, &opts).map(|c| Arc::new(c) as Arc<dyn Backend>),
        Scheme::Ftp | Scheme::Ftps => ftp::Ftp::connect(site).map(|c| Arc::new(c) as Arc<dyn Backend>),
        Scheme::Dav | Scheme::Davs => dav::Dav::connect(site).map(|c| Arc::new(c) as Arc<dyn Backend>),
    };
    match &r {
        Ok(_) => note(site, false, format!("Connected in {} ms", t.elapsed().as_millis())),
        Err(e) => note(site, true, format!("Couldn't connect: {}", describe(e))),
    }
    r.map(|inner| Arc::new(Tracked { inner, site: site.clone() }) as Arc<dyn Backend>)
}

// ---------------------------------------------------------------------------------------------
// Listing cache: Back, Forward and returning to a folder don't ask the server again for a
// minute, unless dirmap changed something on that server meanwhile (any connection, any
// lane) or the user refreshes (`forget`).

/// How long a listing is reused.
const LISTING_FRESH: Duration = Duration::from_secs(60);
/// Folders kept, and names across them (a few big folders, or many small ones).
const LISTING_FOLDERS: usize = 32;
const LISTING_NAMES: usize = 400_000;

struct Cached {
    at: std::time::Instant,
    items: Arc<Vec<(String, Meta)>>,
}

#[derive(Default)]
struct ListingCache {
    folders: HashMap<(Site, String), Cached>,
    /// Bumped whenever dirmap changes something on the site.
    generation: HashMap<Site, u64>,
}

fn listing_cache() -> &'static Mutex<ListingCache> {
    static C: OnceLock<Mutex<ListingCache>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// dirmap changed `p` on `site`: drop the listings of its folder and of it and anything under
/// it (a folder renamed or removed), and don't keep listings that were being read meanwhile.
fn changed_on(site: &Site, p: &str) {
    let mut c = listing_cache().lock().unwrap_or_else(|e| e.into_inner());
    *c.generation.entry(site.clone()).or_default() += 1;
    let parent = p.rsplit_once('/').map(|(d, _)| if d.is_empty() { "/" } else { d }).unwrap_or("/");
    let under = format!("{}/", p.trim_end_matches('/'));
    c.folders.retain(|(s, f), _| s != site || (f != parent && f != p && !f.starts_with(&under)));
}

/// Read a folder again next time (Refresh): its site's listings are dropped.
pub fn forget(path: &Path) {
    if let Some((site, _)) = split(path) {
        let mut c = listing_cache().lock().unwrap_or_else(|e| e.into_inner());
        c.folders.retain(|(s, _), _| *s != site);
    }
}

fn cached(site: &Site, p: &str) -> Option<Arc<Vec<(String, Meta)>>> {
    let c = listing_cache().lock().unwrap_or_else(|e| e.into_inner());
    c.folders.get(&(site.clone(), p.to_string())).filter(|e| e.at.elapsed() < LISTING_FRESH).map(|e| e.items.clone())
}

fn keep(site: &Site, p: &str, generation: u64, items: Arc<Vec<(String, Meta)>>) {
    let mut c = listing_cache().lock().unwrap_or_else(|e| e.into_inner());
    if c.generation.get(site).copied().unwrap_or(0) != generation {
        return;
    }
    c.folders.retain(|_, e| e.at.elapsed() < LISTING_FRESH);
    c.folders.insert((site.clone(), p.to_string()), Cached { at: std::time::Instant::now(), items });
    // Oldest out first, while over either limit.
    while c.folders.len() > LISTING_FOLDERS || c.folders.values().map(|e| e.items.len()).sum::<usize>() > LISTING_NAMES {
        let Some(k) = c.folders.iter().min_by_key(|(_, e)| e.at).map(|(k, _)| k.clone()) else { break };
        c.folders.remove(&k);
    }
}

fn generation_of(site: &Site) -> u64 {
    listing_cache().lock().unwrap_or_else(|e| e.into_inner()).generation.get(site).copied().unwrap_or(0)
}

/// A connection that notes every change it makes, so cached listings of that site are
/// read again.
struct Tracked {
    inner: Arc<dyn Backend>,
    site: Site,
}

impl Tracked {
    fn changed<T>(&self, p: &str, r: io::Result<T>) -> io::Result<T> {
        changed_on(&self.site, p);
        r
    }
}

impl Backend for Tracked {
    fn stat(&self, p: &str) -> io::Result<Meta> {
        self.inner.stat(p)
    }
    fn list(&self, p: &str) -> io::Result<Vec<(String, Meta)>> {
        self.inner.list(p)
    }
    fn mkdir(&self, p: &str) -> io::Result<()> {
        self.changed(p, self.inner.mkdir(p))
    }
    fn rmdir(&self, p: &str) -> io::Result<()> {
        self.changed(p, self.inner.rmdir(p))
    }
    fn rm(&self, p: &str) -> io::Result<()> {
        self.changed(p, self.inner.rm(p))
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        changed_on(&self.site, from);
        self.changed(to, self.inner.rename(from, to))
    }
    fn get(&self, p: &str, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
        self.inner.get(p, out, tick)
    }
    fn put(&self, p: &str, input: &mut dyn Read, len: u64, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
        changed_on(&self.site, p);
        self.changed(p, self.inner.put(p, input, len, tick))
    }
    fn get_from(&self, p: &str, offset: u64, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
        self.inner.get_from(p, offset, out, tick)
    }
    fn put_at(&self, p: &str, offset: u64, input: &mut dyn Read, len: u64, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
        changed_on(&self.site, p);
        self.changed(p, self.inner.put_at(p, offset, input, len, tick))
    }
    fn chmod(&self, p: &str, mode: u32) -> io::Result<()> {
        self.changed(p, self.inner.chmod(p, mode))
    }
    fn readlink(&self, p: &str) -> io::Result<String> {
        self.inner.readlink(p)
    }
    fn touch(&self, p: &str, modified: i64) -> io::Result<()> {
        self.changed(p, self.inner.touch(p, modified))
    }
    fn home(&self) -> io::Result<String> {
        self.inner.home()
    }
    fn alive(&self) -> bool {
        self.inner.alive()
    }
}

/// Sites the user agreed to use unencrypted, while dirmap runs (saved sites keep it in
/// their profile and pass it through `Options`).
fn insecure_ok() -> &'static Mutex<std::collections::HashSet<String>> {
    static S: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn insecure_allowed(site: &Site) -> bool {
    insecure_ok().lock().unwrap().contains(&site.url())
}

fn allow_insecure(site: &Site) {
    insecure_ok().lock().unwrap().insert(site.url());
}

/// What a server can do, by protocol (the UI greys out the rest, saying why).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Caps {
    /// Change permissions (chmod).
    pub chmod: bool,
    /// Open an SSH terminal on it.
    pub ssh: bool,
    /// Say where symbolic links point.
    pub links: bool,
}

pub fn caps(path: &Path) -> Caps {
    match split(path).map(|(s, _)| s.scheme) {
        Some(Scheme::Sftp) => Caps { chmod: true, ssh: true, links: true },
        Some(Scheme::Ftp | Scheme::Ftps) => Caps { chmod: true, ssh: false, links: true },
        _ => Caps::default(),
    }
}

/// Change an item's permission bits (and, with `deep`, everything inside a folder: folders get
/// `dir_mode`, files `mode`).
pub fn chmod(path: &Path, mode: u32, deep: Option<u32>) -> io::Result<u64> {
    let (site, p) = site_path(path)?;
    let c = conn(&site)?;
    fn walk(c: &dyn Backend, p: &str, mode: u32, dir_mode: u32, n: &mut u64) -> io::Result<()> {
        for (name, m) in c.list(p)?.into_iter().filter(|(n, _)| safe_name(n)) {
            let q = join(p, &name);
            if m.is_link {
                continue;
            }
            if m.is_dir {
                c.chmod(&q, dir_mode)?;
                *n += 1;
                walk(c, &q, mode, dir_mode, n)?;
            } else {
                c.chmod(&q, mode)?;
                *n += 1;
            }
        }
        Ok(())
    }
    let m = c.stat(&p)?;
    let mut n = 1;
    match deep {
        Some(dir_mode) if m.is_dir => {
            c.chmod(&p, dir_mode)?;
            walk(&*c, &p, mode, dir_mode, &mut n)?;
        }
        _ => c.chmod(&p, mode)?,
    }
    note(&site, false, format!("Permissions of {p} set to {:o}{}", deep.filter(|_| m.is_dir).unwrap_or(mode), if n > 1 { format!(" ({n} items)") } else { String::new() }));
    Ok(n)
}

/// Where a link on a server points.
pub fn link_target(path: &Path) -> io::Result<String> {
    let (site, p) = site_path(path)?;
    with(&site, |c| c.readlink(&p))
}

/// The command line for `ssh` to open a shell on a server in a folder: the arguments after
/// `ssh`. SFTP servers only.
pub fn ssh_args(path: &Path) -> Option<Vec<String>> {
    let (site, p) = split(path)?;
    if site.scheme != Scheme::Sftp {
        return None;
    }
    let mut a = vec!["-t".to_string()];
    if site.port != 22 {
        a.push("-p".into());
        a.push(site.port.to_string());
    }
    if let Some(k) = options().lock().unwrap().get(&site.url()).and_then(|o| o.key.clone()) {
        a.push("-i".into());
        a.push(k.display().to_string());
    }
    let host = site.host.trim_start_matches('[').trim_end_matches(']');
    a.push(if site.user.is_empty() { host.to_string() } else { format!("{}@{host}", site.user) });
    // The folder, quoted for the server's shell.
    let quoted = format!("'{}'", p.replace('\'', "'\\''"));
    a.push(format!("cd {quoted} && exec \"${{SHELL:-/bin/sh}}\" -l"));
    Some(a)
}

/// Try a server: connect afresh (asking for what's needed), list the folder, and disconnect.
/// Returns a line for the user: how long it took and what's there.
pub fn test(path: &Path) -> Result<String, String> {
    let (site, p) = split(path).ok_or("That isn't a server address.")?;
    let c = open(&site).map_err(|e| describe(&e))?;
    let dir = if p == "/" { c.home().unwrap_or_else(|_| "/".into()) } else { p };
    let t = std::time::Instant::now();
    let items = c.list(&dir).map_err(|e| format!("Connected, but couldn't list {dir}: {}", describe(&e)))?;
    let n = items.iter().filter(|(n, _)| n != "." && n != "..").count();
    Ok(format!(
        "Connected and signed in. {dir} lists {n} item{} in {} ms.{}",
        if n == 1 { "" } else { "s" },
        t.elapsed().as_millis().max(1),
        if site.scheme.insecure() { " Not encrypted." } else { "" }
    ))
}

// ---------------------------------------------------------------------------------------------
// The connection log and latency, per site. Only what was done and how long it took: never a
// password, passphrase, key or anything typed in answer to a question.

/// One line of a site's log.
#[derive(Clone, Debug)]
pub struct LogLine {
    pub at: SystemTime,
    pub error: bool,
    pub text: String,
}

#[derive(Default)]
struct SiteLog {
    lines: std::collections::VecDeque<LogLine>,
    /// The last few round trips of small requests, for the latency shown.
    trips: std::collections::VecDeque<Duration>,
}

const LOG_LINES: usize = 500;

fn logs() -> &'static Mutex<HashMap<String, SiteLog>> {
    static L: OnceLock<Mutex<HashMap<String, SiteLog>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

fn note(site: &Site, error: bool, text: String) {
    let mut l = logs().lock().unwrap_or_else(|e| e.into_inner());
    let log = l.entry(site.url()).or_default();
    if log.lines.len() >= LOG_LINES {
        log.lines.pop_front();
    }
    log.lines.push_back(LogLine { at: SystemTime::now(), error, text });
}

fn trip(site: &Site, d: Duration) {
    let mut l = logs().lock().unwrap_or_else(|e| e.into_inner());
    let log = l.entry(site.url()).or_default();
    if log.trips.len() >= 5 {
        log.trips.pop_front();
    }
    log.trips.push_back(d);
}

/// A site's log (`sftp://rich@render01`), oldest first.
pub fn log_of(site_url: &str) -> Vec<LogLine> {
    logs().lock().unwrap_or_else(|e| e.into_inner()).get(site_url).map(|l| l.lines.iter().cloned().collect()).unwrap_or_default()
}

/// The quickest of the last few small requests to a site: about one round trip.
pub fn latency(site_url: &str) -> Option<Duration> {
    logs().lock().unwrap_or_else(|e| e.into_inner()).get(site_url).and_then(|l| l.trips.iter().min().copied())
}

/// The site part of a remote path (`sftp://rich@render01`), for the log and latency.
pub fn site_url(path: &Path) -> Option<String> {
    split(path).map(|(s, _)| s.url())
}

/// Run `f` on a site's connection, connecting again once if the connection had dropped.
fn with<T>(site: &Site, mut f: impl FnMut(&dyn Backend) -> io::Result<T>) -> io::Result<T> {
    let c = conn(site)?;
    match f(&*c) {
        Err(e) if !c.alive() => {
            note(site, true, format!("The connection dropped ({}); connecting again", describe(&e)));
            let c = conn(site)?;
            f(&*c)
        }
        r => r,
    }
}

/// A name a server listed is used as one name: never `.`, `..`, or anything with a slash or
/// NUL in it, which would reach outside the folder.
fn safe_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains(['/', '\0'])
}

/// A server's name for an item as a name on this computer. Refuses names that this system
/// would read as more than one name (`a\b` on Windows, `C:x`), so a download never writes
/// outside the folder it was asked to.
pub fn local_name(n: &str) -> io::Result<&str> {
    let mut comps = Path::new(n).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(c)), None) if c == std::ffi::OsStr::new(n) => Ok(n),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, format!("The server listed a name that can't be used on this computer: {n:?}"))),
    }
}

/// A folder's items, without names that aren't safe.
fn listed(site: &Site, p: &str) -> io::Result<Vec<(String, Meta)>> {
    if let Some(items) = cached(site, p) {
        return Ok((*items).clone());
    }
    let generation = generation_of(site);
    let items = listed_fresh(site, p)?;
    keep(site, p, generation, Arc::new(items.clone()));
    Ok(items)
}

/// `listed`, always asking the server.
fn listed_fresh(site: &Site, p: &str) -> io::Result<Vec<(String, Meta)>> {
    let t = std::time::Instant::now();
    let r = with(site, |c| c.list(p));
    match &r {
        Ok(items) => {
            let d = t.elapsed();
            if items.len() < 200 {
                trip(site, d);
            }
            note(site, false, format!("Listed {p}: {} items in {} ms", items.len(), d.as_millis()));
        }
        Err(e) => note(site, true, format!("Couldn't list {p}: {}", describe(e))),
    }
    let mut items = r?;
    let odd = items.iter().filter(|(n, _)| n != "." && n != ".." && !safe_name(n)).count();
    if odd > 0 {
        note(site, true, format!("Left out {odd} item(s) in {p} with names that aren't safe to use"));
    }
    items.retain(|(n, _)| safe_name(n));
    Ok(items)
}

/// Connect (asking for what's needed) and return the folder the account starts in.
pub fn connect(path: &Path) -> Result<PathBuf, String> {
    let (site, p) = split(path).ok_or("That isn't a server address.")?;
    let c = conn(&site).map_err(|e| e.to_string())?;
    if p != "/" {
        return Ok(path.to_path_buf());
    }
    let home = c.home().unwrap_or_else(|_| "/".into());
    Ok(path_of(&site, &home))
}

/// Close the connection to a site (open windows on it connect again when used).
pub fn disconnect(path: &Path) {
    if let Some((site, _)) = split(path) {
        pool().lock().unwrap().retain(|(s, _), _| *s != site);
    }
}

/// The sites with a connection open now.
pub fn connected() -> Vec<String> {
    let p = pool().lock().unwrap();
    let mut out: Vec<String> = p
        .iter()
        .filter(|(_, slot)| slot.try_lock().ok().is_some_and(|s| s.as_ref().is_some_and(|c| c.alive())))
        .map(|((site, _), _)| site.url())
        .collect();
    out.sort();
    out.dedup();
    out
}

// ---------------------------------------------------------------------------------------------
// File operations, by path.

fn site_path(path: &Path) -> io::Result<(Site, String)> {
    split(path).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a server path"))
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

/// What's at a path (an error of kind NotFound when nothing is).
pub fn meta(path: &Path) -> io::Result<Meta> {
    let (site, p) = site_path(path)?;
    with(&site, |c| c.stat(&p))
}

/// A folder's items, for the file list.
pub fn list(path: &Path) -> Result<Vec<Entry>, String> {
    list_with(path, listed)
}

/// `list`, always asking the server (Compare, which must see changes made elsewhere).
pub fn list_fresh(path: &Path) -> Result<Vec<Entry>, String> {
    list_with(path, listed_fresh)
}

fn list_with(path: &Path, how: fn(&Site, &str) -> io::Result<Vec<(String, Meta)>>) -> Result<Vec<Entry>, String> {
    let (site, p) = site_path(path).map_err(|e| e.to_string())?;
    let items = how(&site, &p).map_err(|e| describe(&e))?;
    Ok(items
        .into_iter()
        .map(|(name, m)| Entry { hidden: name.starts_with('.'), name: name.into(), is_dir: m.is_dir, is_link: m.is_link, size: if m.is_dir { 0 } else { m.len }, alloc: if m.is_dir { 0 } else { m.len }, flags: crate::scan::store::NO_ALLOC, modified: m.modified, bundle: 0 })
        .collect())
}

/// The paths of a folder's items.
pub fn read_dir(path: &Path) -> io::Result<Vec<PathBuf>> {
    let (site, p) = site_path(path)?;
    let items = listed_fresh(&site, &p)?;
    Ok(items.into_iter().map(|(n, _)| path_of(&site, &join(&p, &n))).collect())
}

pub fn create_dir(path: &Path) -> io::Result<()> {
    let (site, p) = site_path(path)?;
    with(&site, |c| c.mkdir(&p))
}

/// Make a folder and any missing above it.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    match meta(path) {
        Ok(m) if m.is_dir => return Ok(()),
        Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, "a file is in the way")),
        Err(_) => {}
    }
    if let Some(up) = parent(path) {
        create_dir_all(&up)?;
    }
    create_dir(path)
}

/// Remove an empty folder.
pub fn remove_dir(path: &Path) -> io::Result<()> {
    let (site, p) = site_path(path)?;
    with(&site, |c| c.rmdir(&p))
}

/// Rename or move within one server.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let (a, pa) = site_path(from)?;
    let (b, pb) = site_path(to)?;
    if a != b {
        return Err(io::Error::new(io::ErrorKind::CrossesDevices, "different servers"));
    }
    with(&a, |c| c.rename(&pa, &pb))
}

/// Whether two paths are on the same server (so a move is a rename there).
pub fn same_site(a: &Path, b: &Path) -> bool {
    matches!((split(a), split(b)), (Some((x, _)), Some((y, _))) if x == y)
}

/// Delete for good, folder contents and all. Links are removed, not followed.
pub fn delete(path: &Path) -> io::Result<()> {
    let (site, p) = site_path(path)?;
    let c = conn(&site)?;
    fn walk(c: &dyn Backend, p: &str) -> io::Result<()> {
        let m = c.stat(p)?;
        if m.is_dir && !m.is_link {
            for (n, _) in c.list(p)?.into_iter().filter(|(n, _)| safe_name(n)) {
                if n != "." && n != ".." {
                    walk(c, &join(p, &n))?;
                }
            }
            c.rmdir(p)
        } else {
            c.rm(p)
        }
    }
    walk(&*c, &p)
}

/// Bytes in the files under a path.
pub fn bytes_in(path: &Path, ctl: &Ctl) -> u64 {
    let Ok((site, p)) = site_path(path) else { return 0 };
    let Ok(c) = conn(&site) else { return 0 };
    fn walk(c: &dyn Backend, p: &str, m: Meta, ctl: &Ctl) -> u64 {
        if !m.is_dir || m.is_link {
            return m.len;
        }
        let Ok(items) = c.list(p) else { return 0 };
        let mut sum = 0;
        for (n, m) in items {
            if ctl.stop.load(Ordering::Relaxed) {
                break;
            }
            if safe_name(&n) {
                sum += walk(c, &join(p, &n), m, ctl);
            }
        }
        sum
    }
    match c.stat(&p) {
        Ok(m) => walk(&*c, &p, m, ctl),
        Err(_) => 0,
    }
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "stopped")
}

fn set_current(ctl: &Ctl, name: &str) {
    if let Ok(mut c) = ctl.current.lock() {
        *c = name.to_string();
    }
}

/// Copy a file or folder tree where either end (or both) is on a server. Archive items are
/// extracted to a temporary folder first.
pub fn copy_tree(src: &Path, dest: &Path, ctl: &Ctl) -> io::Result<()> {
    copy_tree_in(src, dest, ctl, None, &mut Vec::new())
}

/// What an upload made on a server, so a failed one removes only that.
enum Mine {
    /// A folder it made (made with a call that fails if the name is taken).
    Dir,
    /// A file it put in place.
    File,
}

/// Copy to `dest` on a server, a name that was free when looked at (P-012), from here, an
/// archive or a server. Nothing is sent over anything: a file is put in place only if nothing
/// has taken its name meanwhile (see `publish_sent`), and folders are made with a call that
/// fails if the name is taken. A failed copy removes only the empty folders it made, last first.
/// The files it had copied stay (F-028): a server can't show that a name still holds the copy's
/// own file (size and time don't), so removing them by name could remove someone else's. What
/// was left is named in the error. (WebDAV removes a folder with everything in it, so a folder
/// is looked in first; something put into it between that look and the removal isn't covered.)
pub fn send_new(src: &Path, dest: &Path, ctl: &Ctl) -> io::Result<()> {
    let mut made = Vec::new();
    let r = copy_tree_in(src, dest, ctl, None, &mut made);
    let Err(e) = r else { return Ok(()) };
    let left = tidy_sent(&made);
    if left.is_empty() {
        return Err(e);
    }
    // Not the failure's own kind unless it was stopped: a kind is shown as a short phrase
    // (`transfer::why`), which would drop the list.
    let kind = if e.kind() == io::ErrorKind::Interrupted { e.kind() } else { io::ErrorKind::Other };
    Err(io::Error::new(kind, format!("{}; what it had copied, or folders now holding something, were left on the server: {}", describe(&e), left.join(", "))))
}

/// Remove the empty folders a failed upload made, last first. Returns the paths left.
fn tidy_sent(made: &[(Site, String, Mine)]) -> Vec<String> {
    let mut left = Vec::new();
    for (s, p, k) in made.iter().rev() {
        let gone = match k {
            Mine::File => false,
            // Looked in first: WebDAV removes a folder with everything in it.
            Mine::Dir => with(s, |c| c.list(p)).is_ok_and(|l| l.iter().all(|(n, _)| n == "." || n == "..")) && with(s, |c| c.rmdir(p)).is_ok(),
        };
        if !gone {
            left.push(path_of(s, p).display().to_string());
        }
    }
    left
}

/// Upload a file to a name that was free, noting what it made in `made`.
fn send_file(src: &Path, site: &Site, p: &str, ctl: &Ctl, made: &mut Vec<(Site, String, Mine)>) -> io::Result<()> {
    upload_to(src, site, p, ctl, false)?;
    made.push((site.clone(), p.to_string(), Mine::File));
    Ok(())
}

/// Copy a server file or folder to `to` here, a name that was free when looked at (P-012). A file
/// is put there only if nothing has taken the name meanwhile, and a failed one leaves nothing
/// there. A folder (and each one inside it) is made with a call that fails if the name is
/// taken. Each file and folder the copy made is noted with its identity, and a failed copy
/// removes only those, last first, each only while its name still holds that same item, and
/// folders only when empty: anything something else put inside them stays, with the folders
/// that hold it. (A swap between that check and the removal by name isn't covered.) A folder
/// whose identity couldn't be taken safely (see `make_dir`) is left, and the error says so.
pub fn download_new(src: &Path, to: &Path, ctl: &Ctl) -> io::Result<()> {
    if !ctl.go_on() {
        return Err(stopped());
    }
    let (site, p) = site_path(src)?;
    let m = with(&site, |c| c.stat(&p))?;
    if !m.is_dir || m.is_link {
        return download_file(&site, &p, to, m, ctl);
    }
    let mut made = Made::default();
    let r = download_tree(&site, &p, to, m, ctl, &mut made);
    let Err(e) = r else { return r };
    for (path, id, dir) in made.items.iter().rev() {
        if fs::symlink_metadata(path).is_ok_and(|now| ident(&now) == Some(*id)) {
            let _ = if *dir { fs::remove_dir(path) } else { fs::remove_file(path) };
        }
    }
    if made.unproven.is_empty() {
        return Err(e);
    }
    let list = made.unproven.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
    Err(io::Error::new(
        e.kind(),
        format!("{e}. The folders it made ({list}) were left in place: this drive can't show they are still the ones Filescape made"),
    ))
}

/// What a folder download made: each item with its identity (path, identity, whether it's a
/// folder), and the folders it made whose identity couldn't be taken safely.
#[derive(Default)]
struct Made {
    items: Vec<(PathBuf, Ident, bool)>,
    unproven: Vec<PathBuf>,
}

/// A hidden name next to `to`, for a folder before it's put at `to`: one no other program
/// would think to use (process, time and a count), so what's found there just after it's made
/// is the folder made. It doesn't include `to`'s own name, so it stays short (76 bytes at most)
/// however long that is: any name the drive takes for `to` can be downloaded to (F-022).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn private_name(to: &Path) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    to.with_file_name(format!(".dirmap-dir-{}-{t:x}-{n}", std::process::id()))
}

/// Make the folder `to`, only if the name is free (P-012), and say what it is, if that can be
/// known safely. Making a folder doesn't give back a handle to it, so looking at `to` after
/// making it could find another program's folder that took the name just then (F-008). So it's
/// made under a private name (`private_name`), looked at there, and renamed to `to` with a
/// rename that refuses a taken name; then `to` must still be that folder.
///
/// Where that rename isn't available (exFAT, FAT; or not macOS or Linux) the folder is made at `to`
/// directly and `None` says nothing is known about it, so it's never removed as the download's.
fn make_dir(to: &Path) -> io::Result<Option<Ident>> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let tmp = private_name(to);
        fs::create_dir(&tmp)?;
        let Some(id) = fs::symlink_metadata(&tmp).ok().as_ref().and_then(ident) else {
            let _ = fs::remove_dir(&tmp);
            return Err(io::Error::other(format!("couldn't look at the folder just made at {}", tmp.display())));
        };
        let tidy = || {
            if fs::symlink_metadata(&tmp).is_ok_and(|now| ident(&now) == Some(id)) {
                let _ = fs::remove_dir(&tmp);
            }
        };
        match crate::transfer::rename_no_replace(&tmp, to) {
            Ok(()) => {
                #[cfg(test)]
                made_hook::run(to);
                if fs::symlink_metadata(to).is_ok_and(|now| ident(&now) == Some(id)) {
                    return Ok(Some(id));
                }
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} was replaced by something else just after Filescape made it, so it was left alone and the download stopped", to.display()),
                ))
            }
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                tidy();
                fs::create_dir(to)?;
                Ok(None)
            }
            Err(e) => {
                tidy();
                Err(e)
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        fs::create_dir(to)?;
        Ok(None)
    }
}

/// What a file or folder was when this copy made it: device and inode (Unix only; elsewhere
/// nothing is known, so nothing is ever removed as this copy's).
type Ident = (u64, u64, u64);

fn ident(m: &fs::Metadata) -> Option<Ident> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((m.dev(), m.ino(), crate::transfer::born(m)))
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        None
    }
}

/// `download_new` for a folder and what's in it, noting in `made` each item it made itself.
fn download_tree(site: &Site, p: &str, to: &Path, m: Meta, ctl: &Ctl, made: &mut Made) -> io::Result<()> {
    if !ctl.go_on() {
        return Err(stopped());
    }
    if !m.is_dir || m.is_link {
        if let Some(id) = download_to(site, p, to, m, ctl, false, false)? {
            made.items.push((to.to_path_buf(), id, false));
        }
        return Ok(());
    }
    match make_dir(to)? {
        Some(id) => made.items.push((to.to_path_buf(), id, true)),
        None => made.unproven.push(to.to_path_buf()),
    }
    for (n, _) in listed_fresh(site, p)? {
        if n != "." && n != ".." {
            let q = join(p, &n);
            let m = with(site, |c| c.stat(&q))?;
            download_tree(site, &q, &to.join(local_name(&n)?), m, ctl, made)?;
        }
    }
    Ok(())
}

/// Two looks at a name found the same file system entry.
fn same_entry(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino() && crate::transfer::born(a) == crate::transfer::born(b)
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        false
    }
}

/// `copy_tree`, with `root` the local folder being uploaded once inside one: a link in it is
/// followed only when what it points to is inside that folder too, so a link to a private
/// file elsewhere (`~/.ssh/id_ed25519`) left in a folder isn't sent to a server with it. A
/// link chosen on its own is followed as usual.
fn copy_tree_in(src: &Path, dest: &Path, ctl: &Ctl, root: Option<&Path>, made: &mut Vec<(Site, String, Mine)>) -> io::Result<()> {
    if !ctl.go_on() {
        return Err(stopped());
    }
    match (split(src), split(dest)) {
        (Some((ss, sp)), Some((ds, dp))) => {
            let m = with(&ss, |c| c.stat(&sp))?;
            if m.is_dir && !m.is_link {
                create_dir(dest)?;
                made.push((ds.clone(), dp.clone(), Mine::Dir));
                for (n, _) in listed_fresh(&ss, &sp)? {
                    if n != "." && n != ".." {
                        copy_tree_in(&path_of(&ss, &join(&sp, &n)), &path_of(&ds, &join(&dp, &n)), ctl, None, made)?;
                    }
                }
                Ok(())
            } else {
                // Server to server, through a temporary file here.
                let tmp = temp_file(src);
                // Only a download that succeeded put its file at `tmp`, so only then is it removed:
                // after a failure, whatever has that name isn't this copy's (P-012).
                download_file(&ss, &sp, &tmp, m, ctl)?;
                // The bytes are counted once.
                ctl.bytes_done.fetch_sub(m.len.min(ctl.bytes_done.load(Ordering::Relaxed)), Ordering::Relaxed);
                let r = send_file(&tmp, &ds, &dp, ctl, made);
                let _ = fs::remove_file(&tmp);
                r
            }
        }
        (Some((ss, sp)), None) => {
            let m = with(&ss, |c| c.stat(&sp))?;
            if m.is_dir && !m.is_link {
                fs::create_dir(dest)?;
                for (n, _) in listed_fresh(&ss, &sp)? {
                    copy_tree(&path_of(&ss, &join(&sp, &n)), &dest.join(local_name(&n)?), ctl)?;
                }
                Ok(())
            } else {
                download_file(&ss, &sp, dest, m, ctl)
            }
        }
        (None, Some((ds, dp))) => {
            if super::archive::inside(src) {
                // Out of an archive: extracted here first.
                let dir = temp_dir().join(format!("x{}", unique()));
                fs::create_dir_all(&dir)?;
                let name = src.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                let local = dir.join(&name);
                let r = super::archive::extract_path(src, &local, ctl).and_then(|_| copy_tree_in(&local, dest, ctl, None, made));
                let _ = fs::remove_dir_all(&dir);
                return r;
            }
            let md = fs::symlink_metadata(src)?;
            if md.is_dir() || (root.is_none() && fs::metadata(src).is_ok_and(|m| m.is_dir())) {
                create_dir(dest)?;
                made.push((ds.clone(), dp.clone(), Mine::Dir));
                let top = match root {
                    Some(r) => r.to_path_buf(),
                    None => fs::canonicalize(src)?,
                };
                // A folder lists its items in an order that depends on the drive (APFS by name,
                // ext4/XFS/btrfs by hash), so they're sent in name order: the same everywhere.
                let mut entries: Vec<io::Result<fs::DirEntry>> = fs::read_dir(src)?.collect();
                entries.sort_by_key(|e| e.as_ref().ok().map(|e| e.file_name()));
                for e in entries {
                    let e = e?;
                    let n = e.file_name().to_string_lossy().to_string();
                    copy_tree_in(&e.path(), &path_of(&ds, &join(&dp, &n)), ctl, Some(&top), made)?;
                }
                Ok(())
            } else if md.file_type().is_symlink() {
                // Links can't be made on most servers: the file it points to is copied, when
                // it's a file inside the folder being sent (or the link was chosen itself).
                let to = fs::canonicalize(src);
                let inside = match (root, &to) {
                    (None, _) => true,
                    (Some(r), Ok(t)) => t.starts_with(r),
                    (Some(_), Err(_)) => false,
                };
                if !inside || to.as_ref().is_ok_and(|t| t.is_dir()) {
                    note(&ds, false, format!("Skipped {}: a link to something outside the folder being sent, or to a folder", src.display()));
                    return Ok(());
                }
                send_file(src, &ds, &dp, ctl, made)
            } else {
                send_file(src, &ds, &dp, ctl, made)
            }
        }
        (None, None) => Err(io::Error::new(io::ErrorKind::InvalidInput, "neither path is on a server")),
    }
}

/// Errors worth trying the file again for: a dropped or stalled connection. Not a refusal, a
/// missing file, or the user stopping.
fn worth_retry(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    !matches!(
        e.kind(),
        NotFound | PermissionDenied | Interrupted | Unsupported | InvalidInput | InvalidData | AlreadyExists | StorageFull | QuotaExceeded | FileTooLarge | ReadOnlyFilesystem | DirectoryNotEmpty | IsADirectory | NotADirectory
    )
}

/// How many times a file is tried again after a dropped connection.
const RETRIES: u32 = 3;

/// Forget this lane's connection to a site, so the next call connects afresh.
fn drop_conn(site: &Site) {
    let lane = LANE.with(|l| l.get());
    if let Some(slot) = pool().lock().unwrap().get(&(site.clone(), lane)).cloned() {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Wait before trying again (1, 2, 4 s), unless stopped. False once stopped.
fn back_off(attempt: u32, ctl: &Ctl) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(1 << attempt.min(4));
    while std::time::Instant::now() < until {
        if !ctl.go_on() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    ctl.go_on()
}

fn was_stopped(e: &io::Error, ctl: &Ctl) -> bool {
    ctl.stop.load(Ordering::Relaxed) || (e.kind() == io::ErrorKind::Interrupted && e.to_string() == "stopped")
}

/// The name a download is written under until it's complete: `.name.dirmap-part`, next to
/// where it goes. A part left by a failed download is continued by the next try.
pub fn part_name(dest: &Path) -> PathBuf {
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    dest.with_file_name(format!(".{name}.dirmap-part"))
}

/// The name an upload is written under until it's complete, in the server folder it goes to:
/// `.<random>.dirmap-part`, new for each upload, so it never continues or writes over a part
/// that another upload (or anything else) left there (F-027). Bytes found under it on a retry
/// were written by this upload. It doesn't hold the file's name, so it's never longer than any
/// name the server takes.
fn new_part(p: &str) -> String {
    use std::hash::{BuildHasher, Hasher};
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // RandomState is keyed from the system's random source, once per process.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(N.fetch_add(1, Ordering::Relaxed));
    h.write_u32(std::process::id());
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let dir = p.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    format!("{dir}/.{:016x}.dirmap-part", h.finish())
}

/// Why a part name was left alone: something there that this download didn't make.
fn not_ours(part: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{} is in the way of the download and isn't a part file Filescape made, so it was left alone", part.display()),
    )
}

/// What a part file Filescape makes is labelled with (an extended attribute), so a later try
/// can tell it's this download's own and not a stranger's file that happens to have its name
/// (F-018): which file on which server it holds. Its size, time and type can't show that.
fn part_label(site: &Site, p: &str) -> Vec<u8> {
    format!("filescape-part/1\n{}\n{p}", site.url()).into_bytes()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
const LABEL: &std::ffi::CStr = c"user.filescape.part";

/// Label a part file this download has just made.
fn set_label(f: &fs::File, label: &[u8]) -> io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: a valid descriptor, a NUL-terminated name and a buffer of the given length.
        #[cfg(target_os = "macos")]
        let r = unsafe { libc::fsetxattr(f.as_raw_fd(), LABEL.as_ptr(), label.as_ptr().cast(), label.len(), 0, libc::XATTR_CREATE) };
        #[cfg(target_os = "linux")]
        let r = unsafe { libc::fsetxattr(f.as_raw_fd(), LABEL.as_ptr(), label.as_ptr().cast(), label.len(), libc::XATTR_CREATE) };
        if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (f, label);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Whether an open file carries exactly this label.
fn has_label(f: &fs::File, label: &[u8]) -> bool {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::fd::AsRawFd;
        let mut buf = vec![0u8; label.len() + 1];
        // SAFETY: a valid descriptor, a NUL-terminated name and a buffer of the given length.
        #[cfg(target_os = "macos")]
        let n = unsafe { libc::fgetxattr(f.as_raw_fd(), LABEL.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0) };
        #[cfg(target_os = "linux")]
        let n = unsafe { libc::fgetxattr(f.as_raw_fd(), LABEL.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        n >= 0 && buf[..n as usize] == *label
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (f, label);
        false
    }
}

/// Open the download's part file as its own regular file: never through a symbolic link, never
/// a file that also has another name (a hard link), which writing would change too, and never a
/// file someone else put there (F-018). A new part is made and labelled as this download's; one
/// already there is continued only if it carries this download's label. The second value says
/// whether the label stuck: if it didn't (a drive that can't hold one), a later try couldn't
/// tell the part was Filescape's, so it isn't kept after a failure.
fn open_part(part: &Path, label: &[u8]) -> io::Result<(fs::File, bool)> {
    let opts = |create: bool| {
        let mut o = fs::OpenOptions::new();
        // Readable too, so a drive without exclusive rename can be given a copy (P-012).
        o.read(true).write(true).truncate(false).create_new(create);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Not blocking matters only for a pipe, which is refused below anyway.
            o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        o
    };
    match opts(true).open(part) {
        Ok(f) => {
            let kept = set_label(&f, label).is_ok();
            return Ok((f, kept));
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let f = opts(false).open(part).map_err(|e| {
        #[cfg(unix)]
        if e.raw_os_error() == Some(libc::ELOOP) {
            return not_ours(part);
        }
        e
    })?;
    let d = f.metadata()?;
    #[cfg(unix)]
    let linked = {
        use std::os::unix::fs::MetadataExt;
        d.nlink() != 1
    };
    #[cfg(not(unix))]
    let linked = false;
    if !d.is_file() || linked || !has_label(&f, label) {
        return Err(not_ours(part));
    }
    Ok((f, true))
}

/// The part name still holds the file `f` was opened as (and nothing else links to it).
fn still_ours(part: &Path, f: &fs::File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (now, mine) = (fs::symlink_metadata(part)?, f.metadata()?);
        if now.dev() != mine.dev() || now.ino() != mine.ino() || mine.nlink() != 1 {
            return Err(not_ours(part));
        }
    }
    #[cfg(not(unix))]
    let _ = (part, f);
    Ok(())
}

/// Remove this download's own part; whatever has taken its name is left alone.
fn discard_part(part: &Path, f: &fs::File) {
    if still_ours(part, f).is_ok() {
        let _ = fs::remove_file(part);
    }
}

/// Download one file. It's written to a part file next to `dest` and renamed into place only
/// once all of it has arrived and its size matches the server's, so a cut-off download never
/// looks like a finished file. A dropped connection is tried again (continuing where it got to,
/// where the server allows); a part left by a failure is continued next time.
///
/// It's put in place only if nothing is at `dest` by then (P-012): something that appeared there
/// while it downloaded is left alone and the download fails with `AlreadyExists`.
fn download_file(site: &Site, p: &str, dest: &Path, m: Meta, ctl: &Ctl) -> io::Result<()> {
    download_to(site, p, dest, m, ctl, false, true).map(|_| ())
}

/// `download_file` into Filescape's own private temporary folder (a preview's copy, a copy to
/// edit), where a copy left from before is replaced.
fn download_replacing(site: &Site, p: &str, dest: &Path, m: Meta, ctl: &Ctl) -> io::Result<()> {
    download_to(site, p, dest, m, ctl, true, true).map(|_| ())
}

/// Returns the identity of the file it put at `dest` (where known). `resume`: a failed download
/// leaves its labelled part to be continued later. Inside a folder download it doesn't, since
/// that folder is always made afresh and its part could never be continued.
fn download_to(site: &Site, p: &str, dest: &Path, m: Meta, ctl: &Ctl, replace: bool, resume: bool) -> io::Result<Option<Ident>> {
    use std::io::{Seek, SeekFrom};
    set_current(ctl, p.rsplit('/').next().unwrap_or(p));
    let part = part_name(dest);
    // Bytes of this file counted in the progress so far.
    let counted = std::cell::Cell::new(0u64);
    let mut attempt = 0;
    // The part is only ever this download's own file (F-014, F-018), and every try writes to
    // that same open file: a try again never picks up whatever has the part's name by then.
    let (mut f, kept) = open_part(&part, &part_label(site, p))?;
    let f = loop {
        if attempt > 0 {
            still_ours(&part, &f)?;
        }
        // It's only continued if it's from the same version of the file (its modified time is
        // set to the server's after each try) and isn't longer than it.
        let have = f
            .metadata()
            .ok()
            .filter(|d| d.len() <= m.len && m.modified > 0 && d.modified().ok() == m.modified_time())
            .map(|d| d.len())
            .unwrap_or(0);
        f.set_len(have)?;
        f.seek(SeekFrom::End(0))?;
        if have != counted.get() {
            if have > counted.get() {
                ctl.bytes_done.fetch_add(have - counted.get(), Ordering::Relaxed);
            } else {
                ctl.bytes_done.fetch_sub((counted.get() - have).min(ctl.bytes_done.load(Ordering::Relaxed)), Ordering::Relaxed);
            }
            counted.set(have);
        }
        if have > 0 {
            note(site, false, format!("Continuing {} from {}", p, crate::scan::human(have)));
        }
        let r = conn(site).and_then(|c| {
            let mut tick = |n: u64| {
                counted.set(counted.get() + n);
                ctl.bytes_done.fetch_add(n, Ordering::Relaxed);
                ctl.go_on()
            };
            match c.get_from(p, have, &mut f, &mut tick) {
                // Can't continue part-way here: from the start instead.
                Err(e) if have > 0 && e.kind() == io::ErrorKind::Unsupported => {
                    f.set_len(0)?;
                    f.seek(SeekFrom::Start(0))?;
                    ctl.bytes_done.fetch_sub(have.min(ctl.bytes_done.load(Ordering::Relaxed)), Ordering::Relaxed);
                    counted.set(counted.get() - have);
                    c.get(p, &mut f, &mut tick)
                }
                r => r,
            }
        });
        let r = r.and_then(|_| f.flush());
        match r {
            Ok(()) => break f,
            Err(e) if was_stopped(&e, ctl) => {
                discard_part(&part, &f);
                return Err(e);
            }
            Err(e) => {
                let _ = f.flush();
                if let Some(t) = m.modified_time() {
                    let _ = f.set_modified(t);
                }
                if attempt < RETRIES && worth_retry(&e) {
                    note(site, true, format!("{p}: {} (trying again, {} of {RETRIES})", describe(&e), attempt + 1));
                    drop_conn(site);
                    if !back_off(attempt, ctl) {
                        discard_part(&part, &f);
                        return Err(stopped());
                    }
                    attempt += 1;
                    continue;
                }
                // A part without the label couldn't be continued later, so it isn't left behind.
                if !kept || !resume {
                    discard_part(&part, &f);
                }
                return Err(e);
            }
        }
    };
    let got = f.metadata()?.len();
    if got != m.len {
        discard_part(&part, &f);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{p} arrived as {} but the server says it's {}; it may have changed while it was copied", crate::scan::human(got), crate::scan::human(m.len)),
        ));
    }
    if let Some(t) = m.modified_time() {
        let _ = f.set_modified(t);
    }
    // Only this download's own part is put in place, never whatever took its name meanwhile.
    still_ours(&part, &f)?;
    if replace {
        fs::rename(&part, dest)?;
        return Ok(f.metadata().ok().as_ref().and_then(ident));
    }
    match publish_new(&part, &f, dest) {
        // The only complete copy of the download: kept, and the error says where (F-020).
        Err(Publish::KeepPart(e)) => Err(e),
        r => {
            // Left at the part's name only if the drive needed a copy, or it couldn't be put
            // in place; removed only while it's still this download's own.
            discard_part(&part, &f);
            r.map_err(|e| match e {
                Publish::Failed(e) | Publish::KeepPart(e) => e,
            })
        }
    }
}

/// Why `publish_new` didn't put the download in place, and whether its part must be kept.
enum Publish {
    Failed(io::Error),
    KeepPart(io::Error),
}

/// Something appeared where a download was going while it downloaded.
fn appeared(dest: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{} appeared while it was downloading, so it was left alone and the download wasn't put there", dest.display()),
    )
}

/// Put a complete part `f` (at `part`) at `dest`, never over anything (P-012). The rename itself
/// refuses a taken name; then what arrived at `dest` is checked to be `f`. A stranger could have
/// taken the part's name after the last check, and then it's the stranger that was renamed to
/// `dest`. It's left there and the error says so: moving it back by name could move yet
/// another item that has taken `dest` or the part's name since. Nothing is deleted or
/// overwritten either way.
///
/// A drive that can't rename exclusively (exFAT, FAT) gets a new file made only if the name is
/// free, with `f`'s bytes. It counts as done only if, once written, `dest` is still that new
/// file; otherwise the part is kept, as the only complete copy (F-020).
fn publish_new(part: &Path, f: &fs::File, dest: &Path) -> Result<Option<Ident>, Publish> {
    let mine = f.metadata().ok();
    match crate::transfer::rename_no_replace(part, dest) {
        Ok(()) => {
            #[cfg(test)]
            made_hook::run(dest);
            if fs::symlink_metadata(dest).is_ok_and(|now| mine.as_ref().is_some_and(|m| same_entry(&now, m))) {
                return Ok(mine.as_ref().and_then(ident));
            }
            Err(Publish::Failed(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "{} was replaced by something else just before the download was put in place, so that item is now at {}. Nothing was deleted or overwritten; the download wasn't put there",
                    part.display(),
                    dest.display()
                ),
            )))
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(Publish::Failed(appeared(dest))),
        Err(e) if e.kind() == io::ErrorKind::Unsupported => copy_new(f, dest, part),
        Err(e) => Err(Publish::Failed(e)),
    }
}

/// `f`'s bytes into a new file at `dest`, made only if nothing is there, and done only if `dest`
/// is still that file once written (F-020). If not, what's there is left alone, and the part
/// (`f`, at `part`) must be kept.
fn copy_new(f: &fs::File, dest: &Path, part: &Path) -> Result<Option<Ident>, Publish> {
    copy_new_into(f, dest).map_err(Publish::Failed)?.map_err(|_| {
        Publish::KeepPart(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} was changed by something else while the download was being copied there, so it was left alone. The downloaded copy is kept at {}",
                dest.display(),
                part.display()
            ),
        ))
    })
}

/// `copy_new`'s copy: the outer error is a failed copy (nothing of it left); the inner one
/// means it was written but `dest` no longer holds it.
fn copy_new_into(f: &fs::File, dest: &Path) -> io::Result<Result<Option<Ident>, ()>> {
    use std::io::{Seek, SeekFrom};
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW);
    }
    let mut out = o.open(dest).map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { appeared(dest) } else { e })?;
    let mut from = f;
    let r = from.seek(SeekFrom::Start(0)).and_then(|_| io::copy(&mut from, &mut out)).and_then(|_| out.flush());
    #[cfg(test)]
    copy_hook::run(dest);
    if let Err(e) = r {
        // Only the file made here is removed, not whatever has taken its name since.
        if still_ours(dest, &out).is_ok() {
            let _ = fs::remove_file(dest);
        }
        return Err(e);
    }
    if let Ok(t) = f.metadata().and_then(|d| d.modified()) {
        let _ = out.set_modified(t);
    }
    // The bytes went into the file opened here; another program could have unlinked or
    // renamed it meanwhile and put its own at `dest`. A Move deletes its source after this,
    // so it counts only if `dest` holds this file, complete, now.
    let complete = out.metadata().is_ok_and(|o| f.metadata().is_ok_and(|i| o.len() == i.len()));
    if !complete || still_ours(dest, &out).is_err() {
        return Ok(Err(()));
    }
    Ok(Ok(out.metadata().ok().as_ref().and_then(ident)))
}

/// Tests run something once `copy_new` has written its file and before it's checked, as if
/// another program had changed the destination during the copy.
#[cfg(test)]
mod copy_hook {
    use std::cell::RefCell;
    use std::path::Path;
    type Hook = Box<dyn FnMut(&Path)>;
    thread_local!(static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) });
    pub(super) struct Set;
    impl Drop for Set {
        fn drop(&mut self) {
            HOOK.with(|c| *c.borrow_mut() = None);
        }
    }
    #[must_use]
    pub(super) fn set(h: impl FnMut(&Path) + 'static) -> Set {
        HOOK.with(|c| *c.borrow_mut() = Some(Box::new(h)));
        Set
    }
    pub(super) fn run(dest: &Path) {
        let h = HOOK.with(|c| c.borrow_mut().take());
        if let Some(mut h) = h {
            h(dest);
        }
    }
}

/// Tests run something once a download has put a file or folder at its name and before that is
/// checked, as if another program had changed the name just then.
#[cfg(test)]
mod made_hook {
    use std::cell::RefCell;
    use std::path::Path;
    type Hook = Box<dyn FnMut(&Path)>;
    thread_local!(static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) });
    pub(super) struct Set;
    impl Drop for Set {
        fn drop(&mut self) {
            HOOK.with(|c| *c.borrow_mut() = None);
        }
    }
    #[must_use]
    pub(super) fn set(h: impl FnMut(&Path) + 'static) -> Set {
        HOOK.with(|c| *c.borrow_mut() = Some(Box::new(h)));
        Set
    }
    /// Runs the hook each time (it stays set), so a test can pick which name to act on.
    pub(super) fn run(dest: &Path) {
        let h = HOOK.with(|c| c.borrow_mut().take());
        if let Some(mut h) = h {
            h(dest);
            HOOK.with(|c| {
                let mut c = c.borrow_mut();
                if c.is_none() {
                    *c = Some(h);
                }
            });
        }
    }
}

/// Upload one file over what's at `p` (an edited file saved back). It's written to a part of its
/// own in the server folder (`new_part`) and renamed over the target only once complete and the
/// right size, so a cut-off upload never replaces a good file. A dropped connection is tried
/// again, continuing where this upload got to on SFTP. A failed upload removes its part.
fn upload_file(src: &Path, site: &Site, p: &str, ctl: &Ctl) -> io::Result<()> {
    upload_to(src, site, p, ctl, true)
}

/// `upload_file`; unless `replace`, `p` was free and the finished file is put there only if it
/// still is (`publish_sent`).
fn upload_to(src: &Path, site: &Site, p: &str, ctl: &Ctl, replace: bool) -> io::Result<()> {
    use std::io::{Seek, SeekFrom};
    set_current(ctl, &src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    let md = fs::metadata(src)?;
    let secs = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
    let tmp = new_part(p);
    let counted = std::cell::Cell::new(0u64);
    let mut attempt = 0;
    loop {
        // On a retry, what's at this upload's own part name is what it wrote: continue from there.
        let have = if attempt == 0 {
            0
        } else {
            conn(site).and_then(|c| c.stat(&tmp)).ok().filter(|t| !t.is_dir && t.len <= md.len()).map(|t| t.len).unwrap_or(0)
        };
        if have != counted.get() {
            if have > counted.get() {
                ctl.bytes_done.fetch_add(have - counted.get(), Ordering::Relaxed);
            } else {
                ctl.bytes_done.fetch_sub((counted.get() - have).min(ctl.bytes_done.load(Ordering::Relaxed)), Ordering::Relaxed);
            }
            counted.set(have);
        }
        let r = conn(site).and_then(|c| {
            let mut f = fs::File::open(src)?;
            let mut tick = |n: u64| {
                counted.set(counted.get() + n);
                ctl.bytes_done.fetch_add(n, Ordering::Relaxed);
                ctl.go_on()
            };
            let r = if have > 0 {
                f.seek(SeekFrom::Start(have))?;
                note(site, false, format!("Continuing {} from {}", p, crate::scan::human(have)));
                c.put_at(&tmp, have, &mut f, md.len() - have, &mut tick)
            } else {
                Err(io::Error::new(io::ErrorKind::Unsupported, ""))
            };
            match r {
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                    f.seek(SeekFrom::Start(0))?;
                    ctl.bytes_done.fetch_sub(counted.get().min(ctl.bytes_done.load(Ordering::Relaxed)), Ordering::Relaxed);
                    counted.set(0);
                    c.put(&tmp, &mut f, md.len(), &mut tick)
                }
                r => r,
            }
        });
        match r {
            Ok(()) => break,
            Err(e) if was_stopped(&e, ctl) => {
                let _ = with(site, |c| c.rm(&tmp));
                return Err(e);
            }
            Err(e) => {
                if attempt < RETRIES && worth_retry(&e) {
                    note(site, true, format!("{p}: {} (trying again, {} of {RETRIES})", describe(&e), attempt + 1));
                    drop_conn(site);
                    if !back_off(attempt, ctl) {
                        let _ = with(site, |c| c.rm(&tmp));
                        return Err(stopped());
                    }
                    attempt += 1;
                    continue;
                }
                if with(site, |c| c.rm(&tmp)).is_err() && with(site, |c| c.stat(&tmp)).is_ok() {
                    return Err(io::Error::new(e.kind(), format!("{}; its unfinished copy was left on the server at {tmp}", describe(&e))));
                }
                return Err(e);
            }
        }
    }
    let sent = with(site, |c| c.stat(&tmp))?;
    if sent.len != md.len() {
        let _ = with(site, |c| c.rm(&tmp));
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{p} reached the server as {} but is {} here; it may have changed while it was copied", crate::scan::human(sent.len), crate::scan::human(md.len())),
        ));
    }
    if replace {
        replace_with(site, &tmp, p)?;
    } else {
        publish_sent(site, &tmp, p)?;
    }
    if secs > 0 {
        let _ = with(site, |c| c.touch(p, secs));
    }
    Ok(())
}

/// Rename `tmp` to `p`, a name that was free: never over anything. Something put there
/// meanwhile (by another program or person on the server) stays, and the upload's part is
/// removed. SFTP and WebDAV (`Overwrite: F`) refuse to rename over an item; FTP servers may
/// not, so the name is looked at first, and something arriving between that look and the
/// rename isn't covered there.
fn publish_sent(site: &Site, tmp: &str, p: &str) -> io::Result<()> {
    let c = conn(site)?;
    let taken = || {
        let _ = c.rm(tmp);
        io::Error::new(io::ErrorKind::AlreadyExists, format!("something else was put at {p} while it was being sent, so that was left there and this copy wasn't put in its place"))
    };
    if c.stat(p).is_ok() {
        return Err(taken());
    }
    match c.rename(tmp, p) {
        Ok(()) => Ok(()),
        Err(_) if c.stat(p).is_ok() => Err(taken()),
        Err(e) => Err(e),
    }
}

/// Rename `tmp` over `p`. Servers that won't rename over an item get the old one moved aside
/// first, then removed once the new one is in place (or put back if that fails).
fn replace_with(site: &Site, tmp: &str, p: &str) -> io::Result<()> {
    let c = conn(site)?;
    let Err(e) = c.rename(tmp, p) else { return Ok(()) };
    if c.stat(p).is_err() {
        return Err(e);
    }
    let old = format!("{}.old", tmp.trim_end_matches(".dirmap-part"));
    let old = format!("{old}.dirmap-part");
    let _ = c.rm(&old);
    c.rename(p, &old)?;
    match c.rename(tmp, p) {
        Ok(()) => {
            let _ = c.rm(&old);
            Ok(())
        }
        Err(e) => {
            let _ = c.rename(&old, p);
            Err(e)
        }
    }
}

/// Write bytes to a new file on a server.
pub fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    let (site, p) = site_path(path)?;
    with(&site, |c| c.put(&p, &mut io::Cursor::new(contents), contents.len() as u64, &mut |_| true))
}

/// dirmap's folder for files fetched from servers to preview, open or edit. On Unix it's
/// one per user, readable only by them (0700), since /tmp is shared: a folder someone else
/// made, or a link put there in its place, isn't used.
pub fn temp_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(private_temp).clone()
}

#[cfg(not(unix))]
fn private_temp() -> PathBuf {
    // %TEMP% is already the user's own on Windows.
    std::env::temp_dir().join("dirmap-remote")
}

#[cfg(unix)]
fn private_temp() -> PathBuf {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let uid = unsafe { libc::getuid() };
    let base = std::env::temp_dir();
    let ours = |d: &Path| {
        let _ = fs::DirBuilder::new().mode(0o700).create(d);
        match fs::symlink_metadata(d) {
            Ok(m) if m.is_dir() && m.uid() == uid => {
                if m.mode() & 0o077 != 0 {
                    fs::set_permissions(d, fs::Permissions::from_mode(0o700)).is_ok()
                } else {
                    true
                }
            }
            _ => false,
        }
    };
    let dir = base.join(format!("dirmap-remote-{uid}"));
    if ours(&dir) {
        return dir;
    }
    // Taken by someone else: a fresh one of our own instead.
    let mut d = dir;
    for _ in 0..20 {
        d = base.join(format!("dirmap-remote-{uid}-{:x}", unique()));
        if fs::DirBuilder::new().mode(0o700).create(&d).is_ok() {
            break;
        }
    }
    d
}

fn unique() -> u64 {
    use std::sync::atomic::AtomicU64;
    static N: AtomicU64 = AtomicU64::new(0);
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    t ^ (N.fetch_add(1, Ordering::Relaxed) << 48) ^ std::process::id() as u64
}

fn temp_file(src: &Path) -> PathBuf {
    let dir = temp_dir();
    let _ = fs::create_dir_all(&dir);
    let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    dir.join(format!("{}-{name}", unique()))
}

/// Fetch a server file into a temporary copy (to preview or open it), refusing ones over `max`
/// bytes. The copy keeps the file's name, in a folder of its own, so apps show the right name.
pub fn fetch(path: &Path, max: u64) -> io::Result<PathBuf> {
    let (site, p) = site_path(path)?;
    let m = with(&site, |c| c.stat(&p))?;
    if m.is_dir {
        return Err(io::Error::other("it's a folder"));
    }
    if m.len > max {
        return Err(io::Error::other(format!("it's {}, too big to fetch for this", crate::scan::human(m.len))));
    }
    // The same file, unchanged since it was fetched, isn't fetched again.
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        site.hash(&mut h);
        p.hash(&mut h);
        m.len.hash(&mut h);
        m.modified.hash(&mut h);
        h.finish()
    };
    let dir = temp_dir().join(format!("{key:016x}"));
    let name = p.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("file");
    let dest = dir.join(name);
    if fs::metadata(&dest).is_ok_and(|d| d.len() == m.len) {
        return Ok(dest);
    }
    fs::create_dir_all(&dir)?;
    download_replacing(&site, &p, &dest, m, &Ctl::default())?;
    Ok(dest)
}

/// Read a whole server file into memory (frames for the sequence player), refusing ones over
/// `max` bytes.
pub fn read_bytes(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let (site, p) = site_path(path)?;
    let m = with(&site, |c| c.stat(&p))?;
    if m.len > max {
        return Err(io::Error::other(format!("it's {}, too big", crate::scan::human(m.len))));
    }
    with(&site, |c| {
        let mut out = Vec::with_capacity(m.len as usize);
        c.get(&p, &mut out, &mut |_| true)?;
        Ok(out)
    })
}

/// Every item under a folder on a server, for analysing it: (path relative to `path`, meta),
/// folders before what's in them. `seen` is told each folder's items as it's read.
pub fn walk(path: &Path, stop: &std::sync::atomic::AtomicBool, seen: &mut dyn FnMut(&str, &Listed)) -> io::Result<Listed> {
    let (site, p) = site_path(path)?;
    let c = conn(&site)?;
    let mut out = Vec::new();
    let mut todo = vec![String::new()];
    while let Some(rel) = todo.pop() {
        if stop.load(Ordering::Relaxed) {
            return Err(stopped());
        }
        let abs = if rel.is_empty() { p.clone() } else { join(&p, &rel) };
        let items = match c.list(&abs) {
            Ok(v) => v,
            Err(e) if rel.is_empty() => return Err(e),
            Err(_) => continue,
        };
        let items: Vec<(String, Meta)> = items.into_iter().filter(|(n, _)| safe_name(n)).collect();
        seen(&rel, &items);
        for (n, m) in items {
            let r = if rel.is_empty() { n } else { format!("{rel}/{n}") };
            if m.is_dir && !m.is_link {
                todo.push(r.clone());
            }
            out.push((r, m));
        }
    }
    Ok(out)
}

/// A plain message for an error from a server.
pub fn describe(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "It isn't there (the server says no such file or folder).".into(),
        io::ErrorKind::PermissionDenied => format!("The server refused: {e}"),
        _ => e.to_string(),
    }
}

/// Map a message to an io::Error, guessing its kind from the words servers use.
fn err(msg: impl std::fmt::Display) -> io::Error {
    let m = msg.to_string();
    let l = m.to_lowercase();
    let kind = if l.contains("no such file") || l.contains("not found") || l.contains("550") && l.contains("no such") {
        io::ErrorKind::NotFound
    } else if l.contains("permission denied") || l.contains("forbidden") {
        io::ErrorKind::PermissionDenied
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(kind, m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_cache_drops_only_touched_folders() {
        let site = Site { scheme: Scheme::Sftp, user: "cache".into(), host: "cache.test".into(), port: 22 };
        let one = Arc::new(vec![("a".to_string(), Meta::default())]);
        for f in ["/w", "/w/sub", "/w/sub/deep", "/other"] {
            keep(&site, f, generation_of(&site), one.clone());
        }
        // A change in /w/sub/x drops /w/sub (its folder) but not /w or /other.
        changed_on(&site, "/w/sub/x");
        assert!(cached(&site, "/w/sub").is_none());
        assert!(cached(&site, "/w").is_some() && cached(&site, "/other").is_some());
        // Removing /w/sub drops /w and everything under /w/sub.
        keep(&site, "/w/sub", generation_of(&site), one.clone());
        changed_on(&site, "/w/sub");
        assert!(cached(&site, "/w").is_none() && cached(&site, "/w/sub").is_none() && cached(&site, "/w/sub/deep").is_none());
        assert!(cached(&site, "/other").is_some());
        // A listing begun before a change isn't kept.
        let g = generation_of(&site);
        changed_on(&site, "/elsewhere/y");
        keep(&site, "/late", g, one.clone());
        assert!(cached(&site, "/late").is_none());
        forget(Path::new("sftp:/cache@cache.test:22/other"));
        assert!(cached(&site, "/other").is_none());
    }

    #[test]
    fn unsafe_names_are_refused() {
        for bad in ["", ".", "..", "a/b", "../etc", "/etc/passwd", "a\0b"] {
            assert!(!safe_name(bad), "{bad:?}");
        }
        for good in ["shot.1001.exr", ".hidden", "12:30 notes.txt", "..."] {
            assert!(safe_name(good), "{good:?}");
        }
        assert!(local_name("plate.exr").is_ok());
        assert!(local_name("a/b").is_err());
        if cfg!(windows) {
            assert!(local_name("..\\up").is_err());
            assert!(local_name("C:x").is_err());
        }
    }

    #[test]
    fn passwords_in_addresses_are_taken_out() {
        let p = parse("sftp://rich:hunter%402@pwtest:2200/srv").unwrap();
        assert!(!p.to_string_lossy().contains("hunter"));
        assert_eq!(show(&p).unwrap(), "sftp://rich@pwtest:2200/srv");
        let (site, _) = split(&p).unwrap();
        assert_eq!(site.user, "rich");
        assert_eq!(session_secret(&site.account()).as_deref(), Some("hunter@2"));
    }

    #[test]
    fn log_never_holds_passwords() {
        let site = Site { scheme: Scheme::Sftp, user: "rich".into(), host: "logtest".into(), port: 22 };
        note(&site, false, format!("Connecting to {}…", site.short()));
        trip(&site, Duration::from_millis(12));
        let lines = log_of(&site.url());
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].text.contains("password"));
        assert_eq!(latency(&site.url()), Some(Duration::from_millis(12)));
    }

    #[test]
    fn paths_round_trip() {
        let p = parse("sftp://rich@Render01:2222/home/rich/shots").unwrap();
        let (site, rest) = split(&p).unwrap();
        assert_eq!(site, Site { scheme: Scheme::Sftp, user: "rich".into(), host: "render01".into(), port: 2222 });
        assert_eq!(rest, "/home/rich/shots");
        assert_eq!(show(&p).unwrap(), "sftp://rich@render01:2222/home/rich/shots");
        // Joining works, with either slash.
        let j = p.join("A001.exr");
        assert_eq!(split(&j).unwrap().1, "/home/rich/shots/A001.exr");
        assert_eq!(parent(&j).unwrap(), p);
        let top = parse("ftp://host").unwrap();
        assert!(is_root(&top));
        assert_eq!(parent(&top), None);
        assert_eq!(show(&top).unwrap(), "ftp://host/");
        assert_eq!(split(&parse("ftp://host/a%20b").unwrap()).unwrap().1, "/a b");
        assert_eq!(split(&parse("https://u@dav.example.com/remote.php/dav").unwrap()).unwrap().0.scheme, Scheme::Davs);
        assert!(parse("C:/Users").is_none());
        assert!(!is_remote(Path::new("/home/rich/sftp:/x")));
        assert!(split(&parse("sftp://[::1]:2200/x").unwrap()).is_some_and(|(s, _)| s.host == "[::1]" && s.port == 2200));
        assert!(!Path::new("sftp:/h/x").is_absolute());
    }
}

/// Against real servers: `DIRMAP_TEST_SERVERS="sftp://tester@127.0.0.1:2222/home/tester ftp://…"`
/// and `DIRMAP_TEST_PASSWORD`, then `cargo test live_servers -- --ignored`.
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore]
    fn live_servers() {
        let urls = std::env::var("DIRMAP_TEST_SERVERS").expect("DIRMAP_TEST_SERVERS");
        let pw = std::env::var("DIRMAP_TEST_PASSWORD").unwrap_or_default();
        set_asker(move |q| match q {
            Ask::NewHostKey { .. } | Ask::Insecure { .. } => Answer::Trust { always: false },
            Ask::Password { retry: false, .. } => Answer::Secret { text: pw.clone(), remember: false },
            _ => Answer::Cancel,
        });
        let local = std::env::temp_dir().join(format!("dirmap-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&local);
        fs::create_dir_all(local.join("tree/sub")).unwrap();
        fs::write(local.join("tree/one.txt"), b"one").unwrap();
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
        fs::write(local.join("tree/sub/big.bin"), &big).unwrap();
        for url in urls.split_whitespace() {
            eprintln!("== {url}");
            let start = parse(url).unwrap();
            let home = connect(&start).unwrap();
            let names: Vec<String> = list(&home).unwrap().into_iter().map(|e| e.name.to_string()).collect();
            eprintln!("listed {names:?}");
            let dir = home.join(format!("dirmap-test-{}", std::process::id()));
            create_dir(&dir).unwrap();
            assert!(meta(&dir).unwrap().is_dir);
            let ctl = Ctl::default();
            copy_tree(&local.join("tree"), &dir.join("tree"), &ctl).unwrap();
            assert_eq!(ctl.bytes_done.load(Ordering::Relaxed), 3_000_003);
            assert_eq!(bytes_in(&dir.join("tree"), &ctl), 3_000_003);
            let m = meta(&dir.join("tree/sub/big.bin")).unwrap();
            assert_eq!(m.len, 3_000_000);
            rename(&dir.join("tree/one.txt"), &dir.join("tree/two.txt")).unwrap();
            assert_eq!(meta(&dir.join("tree/one.txt")).unwrap_err().kind(), io::ErrorKind::NotFound);
            // Back down again, and server to server.
            // Links in a folder being sent: one to a file inside goes, one leading out doesn't.
            #[cfg(unix)]
            {
                fs::create_dir_all(local.join("linky")).unwrap();
                fs::write(local.join("linky/real.txt"), b"real").unwrap();
                fs::write(local.join("secret.txt"), b"secret").unwrap();
                let _ = std::os::unix::fs::symlink(local.join("linky/real.txt"), local.join("linky/in.txt"));
                let _ = std::os::unix::fs::symlink(local.join("secret.txt"), local.join("linky/out.txt"));
                copy_tree(&local.join("linky"), &dir.join("linky"), &ctl).unwrap();
                assert_eq!(meta(&dir.join("linky/in.txt")).unwrap().len, 4);
                assert_eq!(meta(&dir.join("linky/out.txt")).unwrap_err().kind(), io::ErrorKind::NotFound);
                // Chosen on its own, a link is followed.
                copy_tree(&local.join("linky/out.txt"), &dir.join("chosen.txt"), &ctl).unwrap();
                assert_eq!(meta(&dir.join("chosen.txt")).unwrap().len, 6);
            }
            let back = local.join(format!("back-{}", url.split(':').next().unwrap()));
            copy_tree(&dir.join("tree"), &back, &ctl).unwrap();
            assert_eq!(fs::read(back.join("sub/big.bin")).unwrap(), big);
            assert_eq!(fs::read(back.join("two.txt")).unwrap(), b"one");
            copy_tree(&dir.join("tree"), &dir.join("copy"), &ctl).unwrap();
            assert_eq!(meta(&dir.join("copy/sub/big.bin")).unwrap().len, 3_000_000);
            let f = fetch(&dir.join("copy/two.txt"), 1 << 20).unwrap();
            assert_eq!(fs::read(&f).unwrap(), b"one");
            assert_eq!(read_bytes(&dir.join("copy/sub/big.bin"), 4 << 20).unwrap(), big);
            assert!(read_bytes(&dir.join("copy/sub/big.bin"), 1 << 20).is_err());
            let mut seen = 0;
            let all = walk(&dir, &std::sync::atomic::AtomicBool::new(false), &mut |_, items| seen += items.len()).unwrap();
            // tree, copy and their insides; on Unix also linky (with two files) and chosen.txt.
            let want = if cfg!(unix) { 12 } else { 8 };
            assert_eq!(seen, want);
            assert_eq!(all.len(), want, "{all:?}");
            // Through the file manager's copy and move, with a name clash and Undo.
            let t = crate::transfer::transfer_with(&[local.join("tree")], &dir, true, &mut |_| crate::transfer::Choice::KeepBoth, &ctl);
            assert!(t.errors.is_empty(), "{:?}", t.errors);
            assert_eq!(t.made, vec![dir.join("tree 2")]);
            let m = crate::transfer::transfer_with(&[dir.join("tree 2")], &dir.join("copy"), false, &mut |_| crate::transfer::Choice::Stop, &ctl);
            assert!(m.errors.is_empty(), "{:?}", m.errors);
            assert!(meta(&dir.join("copy/tree 2/sub/big.bin")).is_ok());
            // Q-009/F-036: a server gives no identity, so Undo never moves back what is at the
            // name; it says why, changes nothing and keeps the step.
            let u = crate::transfer::undo_kept(&m.steps, None);
            assert!(!u.errors.is_empty() && u.errors.iter().all(|e| e.contains("on a server")), "{u:?}");
            assert_eq!(u.left, m.steps);
            assert!(meta(&dir.join("copy/tree 2")).unwrap().is_dir && meta(&dir.join("tree 2")).is_err());
            crate::transfer::transfer_with(&[local.join("tree/one.txt")], &dir.join("tree"), true, &mut |_| crate::transfer::Choice::Stop, &ctl);
            let r = crate::transfer::transfer_with(&[local.join("tree/one.txt")], &dir.join("tree"), true, &mut |_| crate::transfer::Choice::Replace, &ctl);
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            assert!(r.steps.iter().any(|s| matches!(s, crate::transfer::Step::Deleted(_))), "{:?}", r.steps);
            let p = crate::actions::rename(&dir.join("tree/one.txt"), "renamed.txt").unwrap();
            assert_eq!(p, dir.join("tree/renamed.txt"));
            let nf = crate::actions::new_folder(&dir).unwrap();
            assert!(meta(&nf).unwrap().is_dir);
            write_new(&dir.join("new.txt"), b"made").unwrap();
            assert_eq!(meta(&dir.join("new.txt")).unwrap().len, 4);
            // Downloads continue from a part left by an earlier try, when it's from the same
            // version of the file; a stale part is started over.
            let (site, rp) = split(&dir.join("copy/sub/big.bin")).unwrap();
            let rm = meta(&dir.join("copy/sub/big.bin")).unwrap();
            let dest = local.join("resumed.bin");
            let part = part_name(&dest);
            // (Made by hand here, so labelled as this download's own, as Filescape does.)
            fs::write(&part, &big[..1_000_000]).unwrap();
            let f = fs::OpenOptions::new().write(true).open(&part).unwrap();
            set_label(&f, &part_label(&site, &rp)).unwrap();
            f.set_modified(rm.modified_time().unwrap()).unwrap();
            let c2 = Ctl::default();
            download_file(&site, &rp, &dest, rm, &c2).unwrap();
            assert_eq!(fs::read(&dest).unwrap(), big);
            assert!(!part.exists());
            assert_eq!(c2.bytes_done.load(Ordering::Relaxed), 3_000_000);
            assert!(log_of(&site.url()).iter().any(|l| l.text.contains("Continuing")), "no resume on {url}");
            fs::write(&part, vec![9u8; 1_000_000]).unwrap();
            set_label(&fs::OpenOptions::new().write(true).open(&part).unwrap(), &part_label(&site, &rp)).unwrap();
            fs::remove_file(&dest).unwrap();
            download_file(&site, &rp, &dest, rm, &Ctl::default()).unwrap();
            assert_eq!(fs::read(&dest).unwrap(), big, "a stale part was continued on {url}");
            // Stopped: nothing is left behind.
            let stop = Ctl::default();
            stop.stop.store(true, Ordering::Relaxed);
            assert!(download_file(&site, &rp, &local.join("stopped.bin"), rm, &stop).is_err());
            assert!(!part_name(&local.join("stopped.bin")).exists() && !local.join("stopped.bin").exists());
            // Uploads go to a part of their own and replace the target only when complete.
            let src = local.join("tree/sub/big.bin");
            let target = format!("{}/up.bin", split(&dir).unwrap().1);
            write_new(&path_of(&site, &target), b"old contents").unwrap();
            let secs = fs::metadata(&src).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
            // A part left at the name uploads used to share is never continued, nor removed (F-027).
            let stale = format!("{}/.up.bin.dirmap-part", split(&dir).unwrap().1);
            write_new(&path_of(&site, &stale), &[b'X'; 1_000_000]).unwrap();
            let _ = with(&site, |c| c.touch(&stale, secs));
            upload_file(&src, &site, &target, &Ctl::default()).unwrap();
            assert_eq!(read_bytes(&path_of(&site, &target), 4 << 20).unwrap(), big);
            assert_eq!(read_bytes(&path_of(&site, &stale), 4 << 20).unwrap(), vec![b'X'; 1_000_000]);
            assert!(list(&dir).unwrap().iter().all(|e| e.name.to_string() == ".up.bin.dirmap-part" || !e.name.to_string().contains("dirmap-part")));
            delete(&dir).unwrap();
            assert!(meta(&dir).is_err());
            // Nothing said about the session holds the password.
            let secret = std::env::var("DIRMAP_TEST_PASSWORD").unwrap_or_default();
            let lines = log_of(&site.url());
            assert!(lines.len() > 5);
            assert!(secret.is_empty() || lines.iter().all(|l| !l.text.contains(&secret)));
        }
        let _ = fs::remove_dir_all(&local);
    }
}

/// Signing in with key files: `DIRMAP_TEST_KEY_SERVER=sftp://tester@127.0.0.1:2222/`, with
/// `DIRMAP_TEST_KEY` (no passphrase) and `DIRMAP_TEST_KEY_LOCKED` (passphrase "phrase1").
#[cfg(test)]
mod live_keys {
    use super::*;

    #[test]
    #[ignore]
    fn live_key_sign_in() {
        let url = std::env::var("DIRMAP_TEST_KEY_SERVER").expect("DIRMAP_TEST_KEY_SERVER");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let a2 = asked.clone();
        set_asker(move |q| {
            a2.lock().unwrap().push(format!("{q:?}"));
            match q {
                Ask::NewHostKey { .. } | Ask::Insecure { .. } => Answer::Trust { always: false },
                Ask::Passphrase { retry: false, .. } => Answer::Secret { text: "wrong".into(), remember: false },
                Ask::Passphrase { retry: true, .. } => Answer::Secret { text: "phrase1".into(), remember: false },
                _ => Answer::Cancel,
            }
        });
        for (var, port_user) in [("DIRMAP_TEST_KEY", "tester"), ("DIRMAP_TEST_KEY_LOCKED", "tester")] {
            let key = PathBuf::from(std::env::var(var).unwrap());
            set_options(&url, Options { key: Some(key), allow_insecure: false });
            disconnect(&parse(&url).unwrap());
            let home = connect(&parse(&url).unwrap()).unwrap_or_else(|e| panic!("{var}: {e} {:?}", asked.lock().unwrap()));
            assert!(show(&home).unwrap().ends_with(&format!("/home/{port_user}")));
        }
        let asked = asked.lock().unwrap();
        assert!(asked.iter().all(|a| !a.starts_with("Password")), "{asked:?}");
        assert_eq!(asked.iter().filter(|a| a.starts_with("Passphrase")).count(), 2, "{asked:?}");
    }
}

/// Retries over a connection that drops: `DIRMAP_TEST_FLAKY=sftp://tester@127.0.0.1:2223/home/tester`
/// through a proxy that cuts the first few connections part-way, with `DIRMAP_TEST_PASSWORD`.
#[cfg(test)]
mod live_flaky {
    use super::*;

    #[test]
    #[ignore]
    fn live_retry_and_resume() {
        let url = std::env::var("DIRMAP_TEST_FLAKY").expect("DIRMAP_TEST_FLAKY");
        let pw = std::env::var("DIRMAP_TEST_PASSWORD").unwrap_or_default();
        set_asker(move |q| match q {
            Ask::NewHostKey { .. } | Ask::Insecure { .. } => Answer::Trust { always: false },
            Ask::Password { .. } => Answer::Secret { text: pw.clone(), remember: false },
            _ => Answer::Cancel,
        });
        let local = std::env::temp_dir().join(format!("dirmap-flaky-{}", std::process::id()));
        fs::create_dir_all(&local).unwrap();
        let big: Vec<u8> = (0..6_000_000u32).map(|i| (i * 13 % 253) as u8).collect();
        fs::write(local.join("big.bin"), &big).unwrap();
        let home = connect(&parse(&url).unwrap()).unwrap();
        let (site, hp) = split(&home).unwrap();
        let target = format!("{hp}/flaky-{}.bin", std::process::id());
        let ctl = Ctl::default();
        upload_file(&local.join("big.bin"), &site, &target, &ctl).unwrap();
        assert_eq!(ctl.bytes_done.load(Ordering::Relaxed), 6_000_000);
        let m = with(&site, |c| c.stat(&target)).unwrap();
        assert_eq!(m.len, 6_000_000);
        let ctl = Ctl::default();
        download_file(&site, &target, &local.join("back.bin"), m, &ctl).unwrap();
        assert_eq!(ctl.bytes_done.load(Ordering::Relaxed), 6_000_000);
        assert_eq!(fs::read(local.join("back.bin")).unwrap(), big);
        let log = log_of(&site.url());
        for l in &log {
            eprintln!("{}", l.text);
        }
        assert!(log.iter().any(|l| l.text.contains("trying again")));
        let _ = with(&site, |c| c.rm(&target));
        let _ = fs::remove_dir_all(&local);
    }
}

/// Edit with upload on save, against `DIRMAP_TEST_SERVERS` (each) and `DIRMAP_TEST_PASSWORD`.
#[cfg(test)]
mod live_edit {
    use super::*;

    #[test]
    #[ignore]
    fn live_edit_sends_saves() {
        let urls = std::env::var("DIRMAP_TEST_SERVERS").expect("DIRMAP_TEST_SERVERS");
        let pw = std::env::var("DIRMAP_TEST_PASSWORD").unwrap_or_default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let a2 = asked.clone();
        set_asker(move |q| {
            a2.lock().unwrap().push(format!("{q:?}"));
            match q {
                Ask::NewHostKey { .. } | Ask::Insecure { .. } => Answer::Trust { always: false },
                Ask::Password { .. } => Answer::Secret { text: pw.clone(), remember: false },
                // Someone else changed it: don't send.
                _ => Answer::Cancel,
            }
        });
        let wait_event = || -> (String, bool) {
            for _ in 0..100 {
                if let Some(e) = edit::take_events().pop() {
                    return e;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            panic!("no event");
        };
        for url in urls.split_whitespace() {
            let home = connect(&parse(url).unwrap()).unwrap();
            let p = home.join(format!("edit-{}.txt", std::process::id()));
            write_new(&p, b"first").unwrap();
            let local = edit::open_copy(&p).unwrap();
            assert_eq!(fs::read(&local).unwrap(), b"first");
            assert_eq!(edit::editing().len(), 1);
            // An app saves (FTP times are to the second: let them differ).
            std::thread::sleep(Duration::from_millis(1100));
            fs::write(&local, b"second, longer").unwrap();
            let (msg, err) = wait_event();
            assert!(!err, "{msg}");
            assert_eq!(read_bytes(&p, 1 << 20).unwrap(), b"second, longer");
            // The server's copy changes behind our back; the next save asks, and isn't sent.
            std::thread::sleep(Duration::from_millis(1100));
            let (site, rp) = split(&p).unwrap();
            with(&site, |c| c.put(&rp, &mut io::Cursor::new(b"theirs!".to_vec()), 7, &mut |_| true)).unwrap();
            fs::write(&local, b"third").unwrap();
            let (msg, err) = wait_event();
            assert!(err, "{msg}");
            assert!(asked.lock().unwrap().iter().any(|a| a.starts_with("Overwrite")));
            assert_eq!(read_bytes(&p, 1 << 20).unwrap(), b"theirs!");
            edit::stop(&p);
            assert!(edit::editing().is_empty());
            delete(&p).unwrap();
            asked.lock().unwrap().clear();
        }
    }
}

/// Timing a big folder: `DIRMAP_TEST_BIG="sftp://tester@127.0.0.1:2225/home/tester/big …"`
/// (through flaky-proxy.py with a delay, for a slow link), with `DIRMAP_TEST_PASSWORD`.
#[cfg(test)]
mod live_big {
    use super::*;

    #[test]
    #[ignore]
    fn live_big_listing() {
        let urls = std::env::var("DIRMAP_TEST_BIG").expect("DIRMAP_TEST_BIG");
        let pw = std::env::var("DIRMAP_TEST_PASSWORD").unwrap_or_default();
        set_asker(move |q| match q {
            Ask::NewHostKey { .. } | Ask::Insecure { .. } => Answer::Trust { always: false },
            Ask::Password { .. } => Answer::Secret { text: pw.clone(), remember: false },
            _ => Answer::Cancel,
        });
        for url in urls.split_whitespace() {
            let p = parse(url).unwrap();
            let t = std::time::Instant::now();
            connect(&p).unwrap();
            let connected = t.elapsed();
            let t = std::time::Instant::now();
            let items = list(&p).unwrap();
            let listed = t.elapsed();
            let t = std::time::Instant::now();
            let again = list(&p).unwrap();
            eprintln!("{url}: connect {connected:?}, {} items in {listed:?}, again in {:?}", items.len(), t.elapsed());
            assert_eq!(items.len(), again.len());
        }
    }
}

/// F-014: the download part is only ever this download's own regular file. A part name that
/// is a link (symbolic or hard) to something else is refused, and a part swapped while the
/// file arrives is never published, so nothing unrelated is overwritten or put in place.
#[cfg(all(test, unix))]
mod part_ownership {
    use super::*;

    type During = Box<dyn Fn() + Send + Sync>;

    /// A server holding one file, answered from memory; `during` runs mid-download.
    struct Fake {
        data: Vec<u8>,
        during: Option<During>,
        /// Fails the first transfer with this, half way, after `during`.
        fail: Mutex<Option<io::ErrorKind>>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        host: String,
    }

    /// Server files a fake was asked to remove: (host, path).
    static REMOVED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

    fn removed(site: &Site) -> Vec<String> {
        REMOVED.lock().unwrap().iter().filter(|(h, _)| *h == site.host).map(|(_, p)| p.clone()).collect()
    }

    impl Backend for Fake {
        fn stat(&self, _: &str) -> io::Result<Meta> {
            Ok(Meta { len: self.data.len() as u64, ..Meta::default() })
        }
        fn list(&self, _: &str) -> io::Result<Vec<(String, Meta)>> {
            Ok(vec![])
        }
        fn mkdir(&self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn rmdir(&self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn rm(&self, p: &str) -> io::Result<()> {
            // Only recorded: what a move would have removed from the server.
            REMOVED.lock().unwrap().push((self.host.clone(), p.to_string()));
            Ok(())
        }
        fn rename(&self, _: &str, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn get(&self, p: &str, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            self.get_from(p, 0, out, tick)
        }
        fn get_from(&self, _: &str, offset: u64, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let rest = &self.data[offset as usize..];
            let (a, b) = rest.split_at(rest.len() / 2);
            out.write_all(a)?;
            tick(a.len() as u64);
            if let Some(f) = &self.during {
                f();
            }
            if let Some(k) = self.fail.lock().unwrap().take() {
                return Err(k.into());
            }
            out.write_all(b)?;
            tick(b.len() as u64);
            Ok(())
        }
        fn put(&self, _: &str, _: &mut dyn Read, _: u64, _: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn home(&self) -> io::Result<String> {
            Ok("/".into())
        }
        fn alive(&self) -> bool {
            true
        }
    }

    const REMOTE: &[u8] = b"remote bytes";
    const KEEP: &[u8] = b"original irreplaceable bytes";

    fn setup(tag: &str, during: Option<During>) -> (Site, PathBuf, Meta) {
        setup_failing(tag, during, None).0
    }

    /// Also fails the first transfer with `fail`; counts the transfers asked for.
    fn setup_failing(tag: &str, during: Option<During>, fail: Option<io::ErrorKind>) -> ((Site, PathBuf, Meta), Arc<dyn Backend>, Arc<std::sync::atomic::AtomicUsize>) {
        let site = Site { scheme: Scheme::Sftp, user: "f014".into(), host: format!("{tag}.f014.test"), port: 22 };
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fake: Arc<dyn Backend> = Arc::new(Fake { data: REMOTE.to_vec(), during, fail: Mutex::new(fail), calls: calls.clone(), host: site.host.clone() });
        pool().lock().unwrap().insert((site.clone(), 0), Arc::new(Mutex::new(Some(fake.clone()))));
        let d = std::env::temp_dir().join(format!("dirmap-f014-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        ((site, d, Meta { len: REMOTE.len() as u64, modified: 1_700_000_000, ..Meta::default() }), fake, calls)
    }

    #[test]
    fn a_part_that_is_a_symlink_is_refused_and_its_target_kept() {
        let (site, d, m) = setup("symlink", None);
        let (keep, dest) = (d.join("unrelated"), d.join("download"));
        fs::write(&keep, KEEP).unwrap();
        std::os::unix::fs::symlink(&keep, part_name(&dest)).unwrap();
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        assert_eq!(fs::read(&keep).unwrap(), KEEP, "UNOWNED SOURCE MUST SURVIVE");
        assert!(fs::symlink_metadata(&dest).is_err(), "nothing is published");
        assert!(fs::symlink_metadata(part_name(&dest)).unwrap().is_symlink(), "the link is left alone");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_part_that_is_a_hard_link_is_refused_and_the_other_name_kept() {
        let (site, d, m) = setup("hardlink", None);
        let (keep, dest) = (d.join("unrelated"), d.join("download"));
        fs::write(&keep, KEEP).unwrap();
        fs::hard_link(&keep, part_name(&dest)).unwrap();
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        assert_eq!(fs::read(&keep).unwrap(), KEEP, "UNOWNED SOURCE MUST SURVIVE");
        assert!(fs::symlink_metadata(&dest).is_err(), "nothing is published");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_part_swapped_while_downloading_is_not_published() {
        let d0 = std::env::temp_dir().join(format!("dirmap-f014-swap-{}", std::process::id()));
        let (keep, dest) = (d0.join("unrelated"), d0.join("download"));
        let (k2, part) = (keep.clone(), part_name(&dest));
        let swap: During = Box::new(move || {
            fs::rename(&part, part.with_extension("moved-away")).unwrap();
            std::os::unix::fs::symlink(&k2, &part).unwrap();
        });
        let (site, d, m) = setup("swap", Some(swap));
        assert_eq!(d, d0);
        // The stranger's file is the download's size, so a size check alone can't catch it.
        let same_size = b"other 12 b!!";
        assert_eq!(same_size.len(), REMOTE.len());
        fs::write(&keep, same_size).unwrap();
        let before = fs::metadata(&keep).unwrap().modified().unwrap();
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        assert_eq!(fs::read(&keep).unwrap(), same_size, "UNOWNED SOURCE MUST SURVIVE");
        assert_eq!(fs::metadata(&keep).unwrap().modified().unwrap(), before, "its modified time too");
        assert!(fs::symlink_metadata(&dest).is_err(), "a swapped part is never put in place");
        assert!(fs::symlink_metadata(part_name(&dest)).unwrap().is_symlink(), "the stranger's link is left alone");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn own_parts_still_download_and_continue() {
        let (site, d, m) = setup("control", None);
        let dest = d.join("fresh");
        download_file(&site, "/remote", &dest, m, &Ctl::default()).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), REMOTE);
        assert!(!part_name(&dest).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_part_left_by_a_failed_download_is_continued_by_the_next() {
        // The first try fails half way with an error not worth trying again, leaving its part.
        let ((site, d, m), _, calls) = setup_failing("resume", None, Some(io::ErrorKind::PermissionDenied));
        let dest = d.join("resumed");
        assert!(download_file(&site, "/remote", &dest, m, &Ctl::default()).is_err());
        assert_eq!(fs::read(part_name(&dest)).unwrap(), &REMOTE[..REMOTE.len() / 2], "the part is kept");
        assert!(fs::symlink_metadata(&dest).is_err());
        download_file(&site, "/remote", &dest, m, &Ctl::default()).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), REMOTE);
        assert!(!part_name(&dest).exists());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(log_of(&site.url()).iter().any(|l| l.text.contains("Continuing")), "continued, not restarted");
        assert_eq!(fs::metadata(&dest).unwrap().modified().unwrap(), m.modified_time().unwrap());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_unrelated_regular_part_is_refused_and_kept() {
        let (site, d, m) = setup("regular", None);
        let dest = d.join("download");
        let part = part_name(&dest);
        fs::write(&part, KEEP).unwrap();
        // Even with the server's modified time, so it looks like a part of this version.
        fs::OpenOptions::new().write(true).open(&part).unwrap().set_modified(m.modified_time().unwrap()).unwrap();
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists), "{r:?}");
        assert_eq!(fs::read(&part).unwrap(), KEEP, "UNOWNED PART MUST SURVIVE");
        assert!(fs::symlink_metadata(&dest).is_err(), "nothing is published");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_part_of_another_server_file_is_refused_and_kept() {
        let ((site, d, m), _, _) = setup_failing("otherfile", None, Some(io::ErrorKind::PermissionDenied));
        let dest = d.join("download");
        // A part Filescape left for a different file on the server, at this name.
        assert!(download_file(&site, "/other", &dest, m, &Ctl::default()).is_err());
        let left = fs::read(part_name(&dest)).unwrap();
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        assert_eq!(fs::read(part_name(&dest)).unwrap(), left, "the other download's part is left alone");
        assert!(fs::symlink_metadata(&dest).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_regular_file_swapped_in_before_a_retry_is_left_alone() {
        let d0 = std::env::temp_dir().join(format!("dirmap-f014-retry-{}", std::process::id()));
        let part = part_name(&d0.join("download"));
        let (p2, once) = (part.clone(), std::sync::atomic::AtomicBool::new(false));
        // Only during the first transfer: someone puts their own file at the part's name.
        let swap: During = Box::new(move || {
            if !once.swap(true, Ordering::SeqCst) {
                fs::rename(&p2, p2.with_extension("moved-away")).unwrap();
                fs::write(&p2, KEEP).unwrap();
            }
        });
        let ((site, d, m), fake, calls) = setup_failing("retry", Some(swap), Some(io::ErrorKind::ConnectionReset));
        assert_eq!(d, d0);
        // A try again reconnects; it gets the same fake server, never a real one.
        let (s2, f2) = (site.clone(), fake.clone());
        let back = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            pool().lock().unwrap().insert((s2, 0), Arc::new(Mutex::new(Some(f2))));
        });
        let r = download_file(&site, "/remote", &d.join("download"), m, &Ctl::default());
        back.join().unwrap();
        assert!(r.is_err(), "{r:?}");
        assert_eq!(fs::read(&part).unwrap(), KEEP, "THE REPLACEMENT MUST SURVIVE");
        assert!(fs::symlink_metadata(d.join("download")).is_err(), "nothing is published");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "not tried again into the replacement");
        let _ = fs::remove_dir_all(&d);
    }

    // P-012: publication and cleanup. A download is put in place only where nothing is, and
    // what its caller tidies up after a failure is only what the download made.

    #[test]
    fn a_destination_made_while_downloading_is_left_alone() {
        let d0 = std::env::temp_dir().join(format!("dirmap-f014-late-{}", std::process::id()));
        let dest = d0.join("download");
        let d2 = dest.clone();
        let late: During = Box::new(move || fs::write(&d2, KEEP).unwrap());
        let (site, d, m) = setup("late", Some(late));
        assert_eq!(d, d0);
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists), "{r:?}");
        assert_eq!(fs::read(&dest).unwrap(), KEEP, "WHAT APPEARED AT THE DESTINATION MUST SURVIVE");
        assert!(fs::symlink_metadata(part_name(&dest)).is_err(), "the download's own part is tidied");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_part_swapped_at_publication_is_not_left_in_place() {
        let (site, d, m) = setup("pubswap", None);
        let dest = d.join("download");
        let part = part_name(&dest);
        let (p2, once) = (part.clone(), std::cell::Cell::new(false));
        // After the last ownership check, just before the rename: a stranger takes the part's name.
        let _h = crate::transfer::excl_hook::set(move |from, _| {
            if from == p2 && !once.replace(true) {
                fs::rename(&p2, p2.with_extension("moved-away")).unwrap();
                fs::write(&p2, KEEP).unwrap();
            }
            None
        });
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        // The rename moved the stranger to dest. It's left there, never moved again (a second
        // rename by name could move yet another item), and the error says where it is.
        assert_eq!(fs::read(&dest).unwrap(), KEEP, "THE STRANGER MUST SURVIVE");
        let msg = r.unwrap_err().to_string();
        assert!(msg.contains(&dest.display().to_string()), "THE ERROR MUST SAY WHERE THE STRANGER IS NOW: {msg}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_stranger_published_by_mistake_is_reported_where_it_is_even_when_its_old_name_is_taken() {
        let (site, d, m) = setup("pubswap2", None);
        let dest = d.join("download");
        let part = part_name(&dest);
        let (p2, once) = (part.clone(), std::cell::Cell::new(false));
        // A stranger takes the part's name just before it's put in place.
        let _h = crate::transfer::excl_hook::set(move |from, _| {
            if from == p2 && !once.replace(true) {
                fs::rename(&p2, p2.with_extension("moved-away")).unwrap();
                fs::write(&p2, KEEP).unwrap();
            }
            None
        });
        // Just after the rename, a second stranger takes the part's old name, before anything
        // could move the first one back.
        let (p3, dest3) = (part.clone(), dest.clone());
        let second = std::rc::Rc::new(std::cell::Cell::new(false));
        let s2 = second.clone();
        let _m = made_hook::set(move |at| {
            if at == dest3 && !s2.replace(true) {
                fs::write(&p3, b"second stranger").unwrap();
            }
        });
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        assert!(second.get(), "the second stranger was put there");
        assert_eq!(fs::read(&dest).unwrap(), KEEP, "THE FIRST STRANGER MUST SURVIVE");
        assert_eq!(fs::read(&part).unwrap(), b"second stranger", "THE SECOND STRANGER MUST SURVIVE");
        let msg = r.unwrap_err().to_string();
        assert!(msg.contains(&dest.display().to_string()), "THE ERROR MUST SAY WHERE THE FIRST STRANGER IS: {msg}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_move_to_a_drive_without_exclusive_rename_keeps_its_source_if_its_copy_is_replaced() {
        // F-020: on an exFAT-like drive (ENOTSUP injected) the download is copied into a new file.
        // Another program unlinks that file during the copy and puts its own there.
        let (site, d, _) = setup("f020", None);
        let dest = d.join("remote");
        let once = std::cell::Cell::new(false);
        let _h = crate::transfer::excl_hook::set(move |_, _| (!once.replace(true)).then_some(libc::ENOTSUP));
        let _c = copy_hook::set(|dest| {
            fs::remove_file(dest).unwrap();
            fs::write(dest, KEEP).unwrap();
        });
        let r = crate::transfer::move_path(&path_of(&site, "/remote"), &dest);
        assert!(r.is_err(), "THE MOVE MUST NOT REPORT SUCCESS: {r:?}");
        assert!(removed(&site).is_empty(), "THE SOURCE MUST NOT BE REMOVED: {:?}", removed(&site));
        assert_eq!(fs::read(&dest).unwrap(), KEEP, "WHAT REPLACED THE COPY MUST SURVIVE");
        assert_eq!(fs::read(part_name(&dest)).unwrap(), REMOTE, "THE DOWNLOADED BYTES ARE KEPT, AND THE ERROR SAYS WHERE");
        assert!(r.unwrap_err().contains(&part_name(&dest).display().to_string()));
        let _ = fs::remove_dir_all(&d);
        // Control: undisturbed, the same move completes and removes the source.
        let (site, d, _) = setup("f020ok", None);
        let dest = d.join("remote");
        let once = std::cell::Cell::new(false);
        let _h = crate::transfer::excl_hook::set(move |_, _| (!once.replace(true)).then_some(libc::ENOTSUP));
        crate::transfer::move_path(&path_of(&site, "/remote"), &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), REMOTE);
        assert_eq!(removed(&site), vec!["/remote".to_string()]);
        assert!(fs::symlink_metadata(part_name(&dest)).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_drive_without_exclusive_rename_gets_a_new_file_never_a_replacement() {
        // Control: a free destination still gets the download (exFAT-like ENOTSUP injected).
        let (site, d, m) = setup("enotsup", None);
        let dest = d.join("download");
        let once = std::cell::Cell::new(false);
        let h = crate::transfer::excl_hook::set(move |_, _| (!once.replace(true)).then_some(libc::ENOTSUP));
        download_file(&site, "/remote", &dest, m, &Ctl::default()).unwrap();
        drop(h);
        assert_eq!(fs::read(&dest).unwrap(), REMOTE);
        assert!(fs::symlink_metadata(part_name(&dest)).is_err());
        let _ = fs::remove_dir_all(&d);
        // And one that appeared meanwhile is never replaced.
        let d0 = std::env::temp_dir().join(format!("dirmap-f014-enotsup2-{}", std::process::id()));
        let dest = d0.join("download");
        let d2 = dest.clone();
        let late: During = Box::new(move || fs::write(&d2, KEEP).unwrap());
        let (site, d, m) = setup("enotsup2", Some(late));
        assert_eq!(d, d0);
        let once = std::cell::Cell::new(false);
        let _h = crate::transfer::excl_hook::set(move |_, _| (!once.replace(true)).then_some(libc::ENOTSUP));
        let r = download_file(&site, "/remote", &dest, m, &Ctl::default());
        assert!(r.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists), "{r:?}");
        assert_eq!(fs::read(&dest).unwrap(), KEEP, "WHAT APPEARED AT THE DESTINATION MUST SURVIVE");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_server_copy_never_removes_what_appeared_at_its_destination() {
        use crate::transfer::{transfer_with, Choice};
        // Fails half way, after something else is put where the copy was going.
        let d0 = std::env::temp_dir().join(format!("dirmap-f014-copyfail-{}", std::process::id()));
        let d2 = d0.join("remote");
        let late: During = Box::new(move || fs::write(&d2, KEEP).unwrap());
        let ((site, d, _), _, _) = setup_failing("copyfail", Some(late), Some(io::ErrorKind::PermissionDenied));
        assert_eq!(d, d0);
        let out = transfer_with(&[path_of(&site, "/remote")], &d, true, &mut |_| Choice::Stop, &Ctl::default());
        assert!(!out.errors.is_empty(), "{out:?}");
        assert_eq!(fs::read(d.join("remote")).unwrap(), KEEP, "A FAILED COPY MUST NOT DELETE WHAT IT DIDN'T MAKE");
        let _ = fs::remove_dir_all(&d);
        // Completes, with something put where it was going meanwhile.
        let d0 = std::env::temp_dir().join(format!("dirmap-f014-copylate-{}", std::process::id()));
        let d2 = d0.join("remote");
        let late: During = Box::new(move || fs::write(&d2, KEEP).unwrap());
        let (site, d, _) = setup("copylate", Some(late));
        assert_eq!(d, d0);
        let out = transfer_with(&[path_of(&site, "/remote")], &d, true, &mut |_| Choice::Stop, &Ctl::default());
        assert!(!out.errors.is_empty(), "{out:?}");
        assert_eq!(fs::read(d.join("remote")).unwrap(), KEEP, "A COPY MUST NOT REPLACE WHAT APPEARED");
        let _ = fs::remove_dir_all(&d);
        // Control: a free destination gets the file.
        let (site, d, _) = setup("copyok", None);
        let out = transfer_with(&[path_of(&site, "/remote")], &d, true, &mut |_| Choice::Stop, &Ctl::default());
        assert!(out.errors.is_empty(), "{out:?}");
        assert_eq!(fs::read(d.join("remote")).unwrap(), REMOTE);
        let _ = fs::remove_dir_all(&d);
    }

    /// The server-to-server copy's temporary file here, while it's being downloaded.
    fn s2s_temp(name: &str) -> Option<PathBuf> {
        let suffix = format!("-{name}.dirmap-part");
        fs::read_dir(temp_dir()).ok()?.flatten().map(|e| e.file_name().to_string_lossy().to_string()).find(|n| n.starts_with('.') && n.ends_with(&suffix)).map(|n| temp_dir().join(n[1..n.len() - ".dirmap-part".len()].to_string()))
    }

    #[test]
    fn a_server_to_server_copy_removes_only_its_own_temporary_file() {
        let name = format!("s2s-{}", std::process::id());
        let (n2, seen) = (name.clone(), Arc::new(Mutex::new(None::<PathBuf>)));
        let s2 = seen.clone();
        // Something else takes the temporary file's name while it downloads.
        let late: During = Box::new(move || {
            let t = s2s_temp(&n2).expect("the temporary part");
            fs::write(&t, KEEP).unwrap();
            *s2.lock().unwrap() = Some(t);
        });
        let (site, d, _) = setup("s2s", Some(late));
        let r = copy_tree(&path_of(&site, &format!("/{name}")), &path_of(&site, "/copy"), &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        let t = seen.lock().unwrap().clone().unwrap();
        assert_eq!(fs::read(&t).unwrap(), KEEP, "WHAT TOOK THE TEMPORARY NAME MUST SURVIVE");
        let _ = fs::remove_file(&t);
        let _ = fs::remove_dir_all(&d);
        // Control: its own temporary file is removed (the fake server refuses the upload).
        let name = format!("s2sok-{}", std::process::id());
        let (site, d, _) = setup("s2sok", None);
        assert!(copy_tree(&path_of(&site, &format!("/{name}")), &path_of(&site, "/copy"), &Ctl::default()).is_err());
        let left: Vec<_> = fs::read_dir(temp_dir()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(&name)).collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = fs::remove_dir_all(&d);
    }

    /// A server holding `/dir` with files `a` and `b`; `b` fails half way, after `during`.
    struct Tree {
        during: Option<During>,
    }

    impl Backend for Tree {
        fn stat(&self, p: &str) -> io::Result<Meta> {
            Ok(if p == "/dir" { Meta { is_dir: true, ..Meta::default() } } else { Meta { len: REMOTE.len() as u64, ..Meta::default() } })
        }
        fn list(&self, _: &str) -> io::Result<Vec<(String, Meta)>> {
            let m = Meta { len: REMOTE.len() as u64, ..Meta::default() };
            Ok(vec![("a".into(), m.clone()), ("b".into(), m)])
        }
        fn mkdir(&self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn rmdir(&self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn rm(&self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn rename(&self, _: &str, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn get(&self, p: &str, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            self.get_from(p, 0, out, tick)
        }
        fn get_from(&self, p: &str, _: u64, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            let (a, b) = REMOTE.split_at(REMOTE.len() / 2);
            out.write_all(a)?;
            tick(a.len() as u64);
            if p == "/dir/b" {
                if let Some(f) = &self.during {
                    f();
                }
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            out.write_all(b)?;
            tick(b.len() as u64);
            Ok(())
        }
        fn put(&self, _: &str, _: &mut dyn Read, _: u64, _: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn home(&self) -> io::Result<String> {
            Ok("/".into())
        }
        fn alive(&self) -> bool {
            true
        }
    }

    fn tree_site(tag: &str, during: Option<During>) -> (Site, PathBuf) {
        let site = Site { scheme: Scheme::Sftp, user: "f014".into(), host: format!("{tag}.tree.test"), port: 22 };
        let fake: Arc<dyn Backend> = Arc::new(Tree { during });
        pool().lock().unwrap().insert((site.clone(), 0), Arc::new(Mutex::new(Some(fake))));
        let d = std::env::temp_dir().join(format!("dirmap-tree-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        (site, d)
    }

    #[test]
    fn a_failed_folder_download_removes_only_what_it_made() {
        // Something else puts its own file in the folder while the download fills it.
        let d0 = std::env::temp_dir().join(format!("dirmap-tree-foreign-{}", std::process::id()));
        let theirs = d0.join("dir").join("theirs");
        let t2 = theirs.clone();
        let (site, d) = tree_site("foreign", Some(Box::new(move || fs::write(&t2, KEEP).unwrap())));
        assert_eq!(d, d0);
        let r = download_new(&path_of(&site, "/dir"), &d.join("dir"), &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        assert_eq!(fs::read(&theirs).unwrap(), KEEP, "WHAT SOMETHING ELSE PUT IN THE FOLDER MUST SURVIVE");
        assert!(fs::symlink_metadata(d.join("dir").join("a")).is_err(), "the download's own file is tidied");
        let _ = fs::remove_dir_all(&d);
        // Control: with nothing foreign, a failed folder download leaves nothing, not even a
        // hidden name it used on the way.
        let (site, d) = tree_site("clean", None);
        assert!(download_new(&path_of(&site, "/dir"), &d.join("dir"), &Ctl::default()).is_err());
        let left: Vec<_> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(left.is_empty(), "nothing is left: {left:?}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_folder_swapped_just_after_it_is_made_is_never_taken_for_the_downloads_own() {
        // Codex's F-008/P-012 residual: just after the download's folder appears at its name,
        // another program moves it away and makes its own empty folder there.
        let (site, d) = tree_site("dirswap", None);
        let (to, away) = (d.join("dir"), d.join("ours-moved-away"));
        let (t2, a2, once) = (to.clone(), away.clone(), std::cell::Cell::new(false));
        let _m = made_hook::set(move |at| {
            if at == t2 && !once.replace(true) {
                fs::rename(&t2, &a2).unwrap();
                fs::create_dir(&t2).unwrap();
            }
        });
        let r = download_new(&path_of(&site, "/dir"), &to, &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        assert!(fs::symlink_metadata(&to).is_ok_and(|m| m.is_dir()), "THE OTHER PROGRAM'S FOLDER MUST SURVIVE");
        assert!(fs::symlink_metadata(&away).is_ok_and(|m| m.is_dir()), "the moved folder is left where it was put");
        let _ = fs::remove_dir_all(&d);
    }

    /// A server holding `/dir` with one empty folder in it, named `inner`.
    struct Nest {
        inner: String,
    }

    impl Backend for Nest {
        fn stat(&self, _: &str) -> io::Result<Meta> {
            Ok(Meta { is_dir: true, ..Meta::default() })
        }
        fn list(&self, p: &str) -> io::Result<Vec<(String, Meta)>> {
            Ok(if p == "/dir" { vec![(self.inner.clone(), Meta { is_dir: true, ..Meta::default() })] } else { vec![] })
        }
        fn mkdir(&self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn rmdir(&self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn rm(&self, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn rename(&self, _: &str, _: &str) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn get(&self, _: &str, _: &mut dyn Write, _: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn get_from(&self, _: &str, _: u64, _: &mut dyn Write, _: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn put(&self, _: &str, _: &mut dyn Read, _: u64, _: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn home(&self) -> io::Result<String> {
            Ok("/".into())
        }
        fn alive(&self) -> bool {
            true
        }
    }

    #[test]
    fn folders_with_long_names_download() {
        // Codex's F-022: a folder name the drive accepts must still download, top level and
        // nested, in ASCII and in multi-byte Unicode (240 x U+754C is 720 UTF-8 bytes, which
        // APFS takes since it counts characters). The long name is tried at one level at a time:
        // two 720-byte names in one path pass the system's own path length limit.
        // Codex's F-024: whether the drive takes a name is the drive's business, not this
        // test's. A case whose control the drive itself refuses for the name (too long, or not
        // a name it can store) is skipped and listed; anything else the control hits still
        // fails. On macOS every case must run, so the APFS proof above can't quietly vanish.
        let cases = [("longa", "a".repeat(240)), ("longu", "\u{754C}".repeat(240))];
        let mut refused = vec![];
        let mut skipped = vec![];
        let mut ran = 0;
        for (tag, long) in cases {
            for (at, (top, inner)) in [("top", (long.clone(), "inner".to_string())), ("nested", ("dir".to_string(), long.clone()))] {
                let tag = format!("{tag}-{at}");
                let site = Site { scheme: Scheme::Sftp, user: "f022".into(), host: format!("{tag}.nest.test"), port: 22 };
                let fake: Arc<dyn Backend> = Arc::new(Nest { inner: inner.clone() });
                pool().lock().unwrap().insert((site.clone(), 0), Arc::new(Mutex::new(Some(fake))));
                let d = std::env::temp_dir().join(format!("dirmap-nest-{tag}-{}", std::process::id()));
                let _ = fs::remove_dir_all(&d);
                fs::create_dir_all(&d).unwrap();
                let to = d.join(&top);
                // Control: the drive takes these names itself.
                if let Err(e) = fs::create_dir_all(to.join(&inner)) {
                    let name_refused = e.kind() == io::ErrorKind::InvalidFilename
                        || matches!(e.raw_os_error(), Some(libc::ENAMETOOLONG | libc::EILSEQ));
                    assert!(name_refused, "{tag}: the control failed for a reason other than the name: {e}");
                    skipped.push(format!("{tag}: {e}"));
                    let _ = fs::remove_dir_all(&d);
                    continue;
                }
                fs::remove_dir_all(&to).unwrap();
                ran += 1;
                if let Err(e) = download_new(&path_of(&site, "/dir"), &to, &Ctl::default()) {
                    refused.push(format!("{tag}: {e}"));
                    let _ = fs::remove_dir_all(&d);
                    continue;
                }
                assert!(fs::symlink_metadata(to.join(&inner)).is_ok_and(|m| m.is_dir()), "{tag}: the inner folder is made");
                let left: Vec<_> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
                assert_eq!(left, vec![std::ffi::OsString::from(&top)], "{tag}: no hidden name is left");
                let inside: Vec<_> = fs::read_dir(&to).unwrap().map(|e| e.unwrap().file_name()).collect();
                assert_eq!(inside, vec![std::ffi::OsString::from(&inner)], "{tag}: no hidden name is left inside");
                let _ = fs::remove_dir_all(&d);
            }
        }
        if !skipped.is_empty() {
            eprintln!("names this drive itself refuses, not tried: {skipped:#?}");
        }
        assert!(refused.is_empty(), "LONG FOLDER NAMES MUST DOWNLOAD: {refused:#?}");
        assert!(ran > 0, "the drive took none of the names, so nothing was tested: {skipped:#?}");
        #[cfg(target_os = "macos")]
        assert!(skipped.is_empty(), "APFS takes all of these names: {skipped:#?}");
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_folder_that_cannot_be_shown_to_be_the_downloads_own_is_kept_and_reported() {
        // A drive that can't rename exclusively (ENOTSUP injected, as on exFAT): the folder is
        // made at its name directly, so nothing shows it's still the download's own later. A
        // failed download leaves it, and says so; its own files are still tidied.
        let (site, d) = tree_site("dirkeep", None);
        let to = d.join("dir");
        let _h = crate::transfer::excl_hook::set(|_, _| Some(libc::ENOTSUP));
        let r = download_new(&path_of(&site, "/dir"), &to, &Ctl::default());
        let msg = r.expect_err("the download fails at b").to_string();
        assert!(fs::symlink_metadata(&to).is_ok_and(|m| m.is_dir()), "THE UNPROVEN FOLDER MUST BE KEPT");
        assert!(msg.contains(&to.display().to_string()), "THE ERROR MUST SAY THE FOLDER WAS LEFT: {msg}");
        assert!(fs::symlink_metadata(to.join("a")).is_err(), "the download's own file is tidied");
        let _ = fs::remove_dir_all(&d);
    }
}

/// Uploads to a name that was free (Copy, Move, Keep Both, a new folder's contents) never
/// replace or remove anything else's: something that appears at the name while the file is
/// sent stays, and a failed upload tidies only the files and folders it made itself.
#[cfg(test)]
mod upload_ownership {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Clone, Debug, PartialEq)]
    enum Node {
        Dir,
        File(Vec<u8>, i64),
    }

    type Hook = Box<dyn FnOnce(&mut BTreeMap<String, Node>) + Send>;

    /// A server answered from memory, renaming as SFTP and WebDAV (Overwrite: F) do: never over
    /// an item. `during` runs once, when the upload to its key has arrived at a part (a hidden
    /// `.dirmap-part` in the key's folder, so tests upload one file per folder); `fail` then
    /// fails that upload before writing anything, and `cut` after writing that many bytes.
    /// `put_at` continues a part from an offset, as SFTP does; `resumed` lists those offsets.
    struct Mem {
        files: Mutex<BTreeMap<String, Node>>,
        during: Mutex<Option<(String, Hook)>>,
        fail: Mutex<Option<(String, io::ErrorKind)>>,
        cut: Mutex<Option<(String, usize, io::ErrorKind)>>,
        resumed: Mutex<Vec<u64>>,
    }

    fn part_for(p: &str, k: &str) -> bool {
        parent_of(p) == parent_of(k) && p.rsplit('/').next().is_some_and(|n| n.starts_with('.') && n.ends_with(".dirmap-part"))
    }

    fn parent_of(p: &str) -> &str {
        match p.rsplit_once('/') {
            Some(("", _)) | None => "/",
            Some((d, _)) => d,
        }
    }

    impl Backend for Mem {
        fn stat(&self, p: &str) -> io::Result<Meta> {
            match self.files.lock().unwrap().get(p) {
                Some(Node::Dir) => Ok(Meta { is_dir: true, ..Meta::default() }),
                Some(Node::File(b, t)) => Ok(Meta { len: b.len() as u64, modified: *t, ..Meta::default() }),
                None => Err(io::ErrorKind::NotFound.into()),
            }
        }
        fn list(&self, p: &str) -> io::Result<Vec<(String, Meta)>> {
            let names: Vec<String> = self.files.lock().unwrap().keys().filter(|k| k.as_str() != p && parent_of(k) == p).cloned().collect();
            names.into_iter().map(|k| Ok((k.rsplit('/').next().unwrap().to_string(), self.stat(&k)?))).collect()
        }
        fn mkdir(&self, p: &str) -> io::Result<()> {
            let mut f = self.files.lock().unwrap();
            if f.contains_key(p) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if f.get(parent_of(p)) != Some(&Node::Dir) {
                return Err(io::ErrorKind::NotFound.into());
            }
            f.insert(p.into(), Node::Dir);
            Ok(())
        }
        fn rmdir(&self, p: &str) -> io::Result<()> {
            let mut f = self.files.lock().unwrap();
            if f.keys().any(|k| k != p && parent_of(k) == p) {
                return Err(io::Error::other("folder not empty"));
            }
            f.remove(p).map(|_| ()).ok_or(io::ErrorKind::NotFound.into())
        }
        fn rm(&self, p: &str) -> io::Result<()> {
            let mut f = self.files.lock().unwrap();
            match f.get(p) {
                Some(Node::File(..)) => f.remove(p).map(|_| ()).ok_or(io::ErrorKind::NotFound.into()),
                Some(Node::Dir) => Err(io::Error::other("is a folder")),
                None => Err(io::ErrorKind::NotFound.into()),
            }
        }
        fn rename(&self, from: &str, to: &str) -> io::Result<()> {
            let mut f = self.files.lock().unwrap();
            if f.contains_key(to) {
                return Err(io::Error::other("Failure"));
            }
            let moved: Vec<String> = f.keys().filter(|k| *k == from || k.starts_with(&format!("{from}/"))).cloned().collect();
            if moved.is_empty() {
                return Err(io::ErrorKind::NotFound.into());
            }
            for k in moved {
                let n = f.remove(&k).unwrap();
                f.insert(format!("{to}{}", &k[from.len()..]), n);
            }
            Ok(())
        }
        fn get(&self, p: &str, out: &mut dyn Write, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            let Some(Node::File(b, _)) = self.files.lock().unwrap().get(p).cloned() else { return Err(io::ErrorKind::NotFound.into()) };
            out.write_all(&b)?;
            tick(b.len() as u64);
            Ok(())
        }
        fn put(&self, p: &str, input: &mut dyn Read, _: u64, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            let mut b = Vec::new();
            input.read_to_end(&mut b)?;
            if !tick(b.len() as u64) {
                return Err(stopped());
            }
            self.arrive(p, Vec::new(), b)
        }
        fn put_at(&self, p: &str, offset: u64, input: &mut dyn Read, _: u64, tick: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
            let mut b = Vec::new();
            input.read_to_end(&mut b)?;
            if !tick(b.len() as u64) {
                return Err(stopped());
            }
            let Some(Node::File(mut have, _)) = at(self, p) else { return Err(io::ErrorKind::NotFound.into()) };
            have.truncate(offset as usize);
            self.resumed.lock().unwrap().push(offset);
            self.arrive(p, have, b)
        }
        fn touch(&self, p: &str, t: i64) -> io::Result<()> {
            if let Some(Node::File(_, m)) = self.files.lock().unwrap().get_mut(p) {
                *m = t;
            }
            Ok(())
        }
        fn home(&self) -> io::Result<String> {
            Ok("/".into())
        }
        fn alive(&self) -> bool {
            true
        }
    }

    impl Mem {
        /// `b` arriving at `p` after `head`, the part's bytes kept from before.
        fn arrive(&self, p: &str, mut head: Vec<u8>, b: Vec<u8>) -> io::Result<()> {
            {
                let mut d = self.during.lock().unwrap();
                if d.as_ref().is_some_and(|(k, _)| part_for(p, k)) {
                    let (_, h) = d.take().unwrap();
                    h(&mut self.files.lock().unwrap());
                }
            }
            {
                let mut fl = self.fail.lock().unwrap();
                if fl.as_ref().is_some_and(|(k, _)| part_for(p, k)) {
                    let (_, kind) = fl.take().unwrap();
                    return Err(kind.into());
                }
            }
            let mut f = self.files.lock().unwrap();
            if f.get(parent_of(p)) != Some(&Node::Dir) {
                return Err(io::ErrorKind::NotFound.into());
            }
            let cut = self.cut.lock().unwrap().take_if(|(k, _, _)| part_for(p, k));
            if let Some((_, n, kind)) = cut {
                head.extend_from_slice(&b[..n.min(b.len())]);
                f.insert(p.into(), Node::File(head, 0));
                return Err(kind.into());
            }
            head.extend_from_slice(&b);
            f.insert(p.into(), Node::File(head, 0));
            Ok(())
        }
    }

    const MINE: &[u8] = b"the only copy of these bytes";
    const THEIRS: &[u8] = b"someone else's file";

    fn server(tag: &str, during: Option<(&str, Hook)>, fail: Option<(&str, io::ErrorKind)>) -> (Site, Arc<Mem>, PathBuf) {
        let site = Site { scheme: Scheme::Sftp, user: "up".into(), host: format!("{tag}.upload.test"), port: 22 };
        let mut files = BTreeMap::new();
        files.insert("/".to_string(), Node::Dir);
        files.insert("/up".to_string(), Node::Dir);
        let mem = Arc::new(Mem {
            files: Mutex::new(files),
            during: Mutex::new(during.map(|(k, h)| (k.to_string(), h))),
            fail: Mutex::new(fail.map(|(k, e)| (k.to_string(), e))),
            cut: Mutex::new(None),
            resumed: Mutex::new(Vec::new()),
        });
        let b: Arc<dyn Backend> = mem.clone();
        pool().lock().unwrap().insert((site.clone(), 0), Arc::new(Mutex::new(Some(b))));
        let d = std::env::temp_dir().join(format!("dirmap-upown-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        (site, mem, d)
    }

    fn at(mem: &Mem, p: &str) -> Option<Node> {
        mem.files.lock().unwrap().get(p).cloned()
    }

    fn parts(mem: &Mem) -> Vec<String> {
        mem.files.lock().unwrap().keys().filter(|k| k.contains("dirmap-part")).cloned().collect()
    }

    fn theirs_at(p: &'static str) -> Hook {
        Box::new(move |f| {
            f.insert(p.into(), Node::File(THEIRS.to_vec(), 7));
        })
    }

    #[test]
    fn a_move_never_replaces_a_file_that_appears_at_its_name_while_it_uploads() {
        for copy in [false, true] {
            let tag = if copy { "appear-copy" } else { "appear-move" };
            let (site, mem, d) = server(tag, Some(("/up/f", theirs_at("/up/f"))), None);
            let src = d.join("f");
            fs::write(&src, MINE).unwrap();
            let out = crate::transfer::transfer(std::slice::from_ref(&src), &path_of(&site, "/up"), copy, &mut |_| crate::transfer::Choice::Stop);
            assert_eq!(at(&mem, "/up/f"), Some(Node::File(THEIRS.to_vec(), 7)), "THE FILE THAT APPEARED MUST SURVIVE ({tag})");
            assert_eq!(fs::read(&src).unwrap(), MINE, "THE SOURCE MUST SURVIVE ({tag})");
            assert!(!out.errors.is_empty(), "the upload is refused and says so ({tag}): {out:?}");
            assert!(parts(&mem).is_empty(), "nothing of the upload's is left ({tag}): {:?}", parts(&mem));
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_failed_folder_upload_removes_only_what_it_made() {
        // While `a` is sent another client puts a file into the folder the upload just made;
        // then `b` fails. Its own empty folder goes; the other file, and the folder holding it,
        // stay. So does `a`, which the server can't show is still the upload's own (F-028).
        let (site, mem, d) = server("tidy", Some(("/up/tree/a", theirs_at("/up/tree/theirs"))), Some(("/up/tree/sub/b", io::ErrorKind::PermissionDenied)));
        let src = d.join("tree");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a"), MINE).unwrap();
        fs::write(src.join("sub/b"), MINE).unwrap();
        let out = crate::transfer::transfer(std::slice::from_ref(&src), &path_of(&site, "/up"), false, &mut |_| crate::transfer::Choice::Stop);
        assert!(!out.errors.is_empty(), "{out:?}");
        assert_eq!(at(&mem, "/up/tree/theirs"), Some(Node::File(THEIRS.to_vec(), 7)), "ANOTHER CLIENT'S FILE MUST SURVIVE");
        assert_eq!(at(&mem, "/up/tree"), Some(Node::Dir), "the folder holding it stays");
        assert!(matches!(at(&mem, "/up/tree/a"), Some(Node::File(b, _)) if b == MINE), "a copied file is kept, not removed by name");
        assert!(out.errors.iter().any(|e| e.contains("/up/tree/a")), "and named in the error: {out:?}");
        assert_eq!(at(&mem, "/up/tree/sub"), None, "the upload's own empty folder is tidied");
        assert!(parts(&mem).is_empty(), "{:?}", parts(&mem));
        assert_eq!(fs::read(src.join("sub/b")).unwrap(), MINE, "the source stays");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failed_upload_leaves_a_folder_that_appears_at_its_name() {
        // Something makes the folder's name between the check and the upload's own mkdir.
        let (site, mem, d) = server("dirappear", None, None);
        mem.files.lock().unwrap().insert("/up/tree".into(), Node::Dir);
        mem.files.lock().unwrap().insert("/up/tree/theirs".into(), Node::File(THEIRS.to_vec(), 7));
        let src = d.join("tree");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a"), MINE).unwrap();
        // Straight to the copy, as if the name had been free when `transfer` looked.
        let r = crate::transfer::copy_owned_for_test(&src, &path_of(&site, "/up/tree"), &Ctl::default());
        assert!(r.is_err(), "{r:?}");
        assert_eq!(at(&mem, "/up/tree/theirs"), Some(Node::File(THEIRS.to_vec(), 7)), "THE FOLDER THAT APPEARED MUST SURVIVE, WITH ITS CONTENTS");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn uploads_to_free_names_still_complete() {
        let (site, mem, d) = server("plain", None, None);
        fs::create_dir_all(d.join("tree/sub")).unwrap();
        fs::write(d.join("tree/a"), MINE).unwrap();
        fs::write(d.join("tree/sub/b"), MINE).unwrap();
        fs::write(d.join("f"), MINE).unwrap();
        let out = crate::transfer::transfer(&[d.join("tree"), d.join("f")], &path_of(&site, "/up"), false, &mut |_| crate::transfer::Choice::Stop);
        assert!(out.errors.is_empty(), "{out:?}");
        for p in ["/up/f", "/up/tree/a", "/up/tree/sub/b"] {
            assert!(matches!(at(&mem, p), Some(Node::File(b, _)) if b == MINE), "{p}");
        }
        assert!(!d.join("f").exists() && !d.join("tree").exists(), "a move removes the originals");
        assert!(parts(&mem).is_empty(), "{:?}", parts(&mem));
        // Saving an edited file back still replaces the file there (server refusing to rename over it).
        let e = d.join("edited");
        fs::write(&e, b"edited").unwrap();
        upload_file(&e, &site, "/up/f", &Ctl::default()).unwrap();
        assert!(matches!(at(&mem, "/up/f"), Some(Node::File(b, _)) if b == b"edited"));
        assert!(parts(&mem).is_empty(), "{:?}", parts(&mem));
        let _ = fs::remove_dir_all(&d);
    }

    /// Puts the fake back whenever a retry drops the connection (`drop_conn`), as reconnecting
    /// to a real server would; stops when the returned guard is dropped.
    struct Redial(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Redial {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    fn redial(site: &Site, mem: &Arc<Mem>) -> Redial {
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let slot = pool().lock().unwrap().get(&(site.clone(), 0)).cloned().unwrap();
        let (b, d): (Arc<dyn Backend>, _) = (mem.clone(), done.clone());
        std::thread::spawn(move || {
            while !d.load(Ordering::Relaxed) {
                {
                    let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
                    if s.is_none() {
                        *s = Some(b.clone());
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        Redial(done)
    }

    fn mtime(p: &Path) -> i64 {
        fs::metadata(p).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
    }

    fn move_one(site: &Site, src: &Path) -> crate::transfer::Outcome {
        crate::transfer::transfer(std::slice::from_ref(&src.to_path_buf()), &path_of(site, "/up"), false, &mut |_| crate::transfer::Choice::Stop)
    }

    #[test]
    fn a_failed_upload_keeps_a_copied_file_replaced_with_one_of_the_same_size_and_time() {
        // F-028: `a` is copied; another client then replaces it with different bytes of the same
        // size and time; then `b` fails. Size and time don't show whose file it is, so it stays.
        const SAME_SIZE: &[u8] = b"a different file, same size!";
        assert_eq!(SAME_SIZE.len(), MINE.len());
        let d0 = std::env::temp_dir().join(format!("dirmap-upown-samemeta-src-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d0);
        fs::create_dir_all(d0.join("tree/sub")).unwrap();
        fs::write(d0.join("tree/a"), MINE).unwrap();
        fs::write(d0.join("tree/sub/b"), MINE).unwrap();
        let t = mtime(&d0.join("tree/a"));
        let swap: Hook = Box::new(move |f| {
            f.insert("/up/tree/a".into(), Node::File(SAME_SIZE.to_vec(), t));
        });
        let (site, mem, d) = server("samemeta", Some(("/up/tree/sub/b", swap)), Some(("/up/tree/sub/b", io::ErrorKind::PermissionDenied)));
        let out = move_one(&site, &d0.join("tree"));
        assert!(!out.errors.is_empty(), "{out:?}");
        assert_eq!(at(&mem, "/up/tree/a"), Some(Node::File(SAME_SIZE.to_vec(), t)), "THE REPLACEMENT MUST SURVIVE");
        assert!(out.errors.iter().any(|e| e.contains("/up/tree/a")), "what was left is named: {out:?}");
        assert_eq!(fs::read(d0.join("tree/a")).unwrap(), MINE, "the source stays");
        let _ = fs::remove_dir_all(&d);
        let _ = fs::remove_dir_all(&d0);
    }

    /// A part another upload of `/up/f` left at the part name uploads used to share, marked with
    /// the source's time as a failed upload's was.
    const STALE: &[u8] = b"XXXXXXXXXX";

    fn stale_part(mem: &Mem, src: &Path) {
        mem.files.lock().unwrap().insert("/up/.f.dirmap-part".into(), Node::File(STALE.to_vec(), mtime(src)));
    }

    #[test]
    fn an_upload_never_continues_a_part_it_did_not_write() {
        // F-027: a Move used to continue the stale part, publish its bytes and remove the source.
        let (site, mem, d) = server("stale", None, None);
        let src = d.join("f");
        fs::write(&src, MINE).unwrap();
        stale_part(&mem, &src);
        let out = move_one(&site, &src);
        assert!(out.errors.is_empty(), "{out:?}");
        assert!(matches!(at(&mem, "/up/f"), Some(Node::File(b, _)) if b == MINE), "THE UPLOAD MUST HOLD THE SOURCE'S BYTES: {:?}", at(&mem, "/up/f"));
        assert!(matches!(at(&mem, "/up/.f.dirmap-part"), Some(Node::File(b, _)) if b == STALE), "a part it didn't write is left alone");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_retry_after_a_failure_before_writing_never_continues_a_stale_part() {
        // D-004: the first try times out before writing anything; the retry used to take the
        // stale part as its own.
        let (site, mem, d) = server("prewrite", None, Some(("/up/f", io::ErrorKind::TimedOut)));
        let _r = redial(&site, &mem);
        let src = d.join("f");
        fs::write(&src, MINE).unwrap();
        stale_part(&mem, &src);
        let out = move_one(&site, &src);
        assert!(out.errors.is_empty(), "{out:?}");
        assert!(matches!(at(&mem, "/up/f"), Some(Node::File(b, _)) if b == MINE), "THE UPLOAD MUST HOLD THE SOURCE'S BYTES: {:?}", at(&mem, "/up/f"));
        assert!(matches!(at(&mem, "/up/.f.dirmap-part"), Some(Node::File(b, _)) if b == STALE), "a part it didn't write is left alone");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_retry_continues_the_part_it_wrote() {
        // The connection drops after 10 bytes; the retry continues from there.
        let (site, mem, d) = server("ownretry", None, None);
        *mem.cut.lock().unwrap() = Some(("/up/f".into(), 10, io::ErrorKind::TimedOut));
        let _r = redial(&site, &mem);
        let src = d.join("f");
        fs::write(&src, MINE).unwrap();
        let out = move_one(&site, &src);
        assert!(out.errors.is_empty(), "{out:?}");
        assert!(matches!(at(&mem, "/up/f"), Some(Node::File(b, _)) if b == MINE), "{:?}", at(&mem, "/up/f"));
        assert_eq!(*mem.resumed.lock().unwrap(), vec![10], "continued from its own 10 bytes");
        assert!(parts(&mem).is_empty(), "{:?}", parts(&mem));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failed_upload_removes_its_own_part() {
        // Nothing continues a part from another upload now, so a failed one leaves nothing.
        let (site, mem, d) = server("ownpart", None, None);
        *mem.cut.lock().unwrap() = Some(("/up/f".into(), 10, io::ErrorKind::PermissionDenied));
        let src = d.join("f");
        fs::write(&src, MINE).unwrap();
        let out = move_one(&site, &src);
        assert!(!out.errors.is_empty(), "{out:?}");
        assert_eq!(at(&mem, "/up/f"), None);
        assert!(parts(&mem).is_empty(), "{:?}", parts(&mem));
        assert_eq!(fs::read(&src).unwrap(), MINE, "the source stays");
        let _ = fs::remove_dir_all(&d);
    }

    /// Q-012 (Rich, 3 Dec): a Move with a server at either end removes from its original only
    /// each item that is as it was before the copy and whose copy is there, of the same kind and
    /// size. Anything else stays, with the folders holding it, and the move says the copy was
    /// made but the original was kept. `change` runs between the copy and the removal.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_move_with_a_server_removes_from_its_original_only_what_was_copied_unchanged() {
        type Change = Box<dyn FnMut(&Mem, &Mem, &Path)>;
        const OTHER: &[u8] = b"THE ONLY COPY OF THESE BYTES"; // MINE's length, other bytes
        fn tree(mem: &Mem) {
            let mut f = mem.files.lock().unwrap();
            f.insert("/up/tree".into(), Node::Dir);
            f.insert("/up/tree/a".into(), Node::File(MINE.to_vec(), 100));
            f.insert("/up/tree/sub".into(), Node::Dir);
            f.insert("/up/tree/sub/b".into(), Node::File(MINE.to_vec(), 100));
        }
        fn local_tree(d: &Path) -> PathBuf {
            let t = d.join("tree");
            fs::create_dir_all(t.join("sub")).unwrap();
            fs::write(t.join("a"), MINE).unwrap();
            fs::write(t.join("sub/b"), MINE).unwrap();
            t
        }
        // Moves `src` into `dest`, with `change` made between the copy and the removal.
        fn run(src: &Path, dest: &Path, a: &Arc<Mem>, b: &Arc<Mem>, d: &Path, mut change: Change) -> crate::transfer::Outcome {
            let (a, b, d) = (a.clone(), b.clone(), d.to_path_buf());
            let _h = crate::transfer::after_copy::set(move |_, _| change(&a, &b, &d));
            crate::transfer::transfer(&[src.to_path_buf()], dest, false, &mut |_| crate::transfer::Choice::Stop)
        }
        let put = |m: &Mem, p: &str, n: Node| {
            m.files.lock().unwrap().insert(p.into(), n);
        };

        // Between two servers.
        let s2s: Vec<(&str, Change, &[&str], &[&str])> = vec![
            // (case, change, what must stay in the original, what must go)
            ("gone", Box::new(|_, b, _| drop(b.files.lock().unwrap().remove("/up/tree/a"))), &["/up/tree/a"], &["/up/tree/sub/b", "/up/tree/sub"]),
            ("cut", Box::new(|_, b, _| drop(b.files.lock().unwrap().insert("/up/tree/a".into(), Node::File(MINE[..5].to_vec(), 0)))), &["/up/tree/a"], &["/up/tree/sub/b"]),
            ("added", Box::new(|a, _, _| drop(a.files.lock().unwrap().insert("/up/tree/sub/new".into(), Node::File(THEIRS.to_vec(), 7)))), &["/up/tree/sub/new", "/up/tree/sub"], &["/up/tree/a", "/up/tree/sub/b"]),
            ("resized", Box::new(|a, _, _| drop(a.files.lock().unwrap().insert("/up/tree/a".into(), Node::File(THEIRS.to_vec(), 100)))), &["/up/tree/a"], &["/up/tree/sub/b"]),
            ("retimed", Box::new(|a, _, _| drop(a.files.lock().unwrap().insert("/up/tree/a".into(), Node::File(OTHER.to_vec(), 200)))), &["/up/tree/a"], &["/up/tree/sub/b"]),
            ("folder-swapped", Box::new(|a, _, _| {
                let mut f = a.files.lock().unwrap();
                f.remove("/up/tree/sub/b");
                f.insert("/up/tree/sub".into(), Node::File(THEIRS.to_vec(), 7));
            }), &["/up/tree/sub"], &["/up/tree/a"]),
        ];
        for (case, change, stay, go) in s2s {
            let (sa, a, d) = server(&format!("s2s-{case}-a"), None, None);
            let (sb, b, _) = server(&format!("s2s-{case}-b"), None, None);
            tree(&a);
            let before = a.files.lock().unwrap().clone();
            let out = run(&path_of(&sa, "/up/tree"), &path_of(&sb, "/up"), &a, &b, &d, change);
            for p in stay {
                assert!(at(&a, p).is_some(), "S2S {case}: {p} MUST STAY IN THE ORIGINAL; {out:?}");
                if let (Some(Node::File(was, _)), Some(Node::File(now, _))) = (before.get(*p), at(&a, p)) {
                    assert!(now == *was || case == "resized" || case == "retimed", "{case}: {p} kept as it was");
                }
            }
            for p in go {
                assert_eq!(at(&a, p), None, "s2s {case}: {p} was copied unchanged, so it goes");
            }
            assert!(out.errors.iter().any(|e| e.contains("left")), "s2s {case}: the move says the original was kept: {out:?}");
            let _ = fs::remove_dir_all(&d);
        }
        {
            // A single file whose copy is replaced by one of another size.
            let (sa, a, d) = server("s2s-file-a", None, None);
            let (sb, b, _) = server("s2s-file-b", None, None);
            put(&a, "/up/f", Node::File(MINE.to_vec(), 100));
            let out = run(&path_of(&sa, "/up/f"), &path_of(&sb, "/up"), &a, &b, &d, Box::new(|_, b, _| drop(b.files.lock().unwrap().insert("/up/f".into(), Node::File(THEIRS.to_vec(), 7)))));
            assert!(matches!(at(&a, "/up/f"), Some(Node::File(x, _)) if x == MINE), "S2S FILE: THE ORIGINAL MUST STAY; {out:?}");
            assert!(!out.errors.is_empty());
            let _ = fs::remove_dir_all(&d);
        }
        {
            // Control: undisturbed, the whole original goes and the copy holds it all.
            let (sa, a, d) = server("s2s-ok-a", None, None);
            let (sb, b, _) = server("s2s-ok-b", None, None);
            tree(&a);
            let out = run(&path_of(&sa, "/up/tree"), &path_of(&sb, "/up"), &a, &b, &d, Box::new(|_, _, _| {}));
            assert!(out.errors.is_empty(), "{out:?}");
            assert_eq!(at(&a, "/up/tree"), None, "the original goes");
            for p in ["/up/tree/a", "/up/tree/sub/b"] {
                assert!(matches!(at(&b, p), Some(Node::File(x, _)) if x == MINE), "{p}");
            }
            let _ = fs::remove_dir_all(&d);
        }

        // From here to a server: a child whose copy went, and one added, stay here.
        for case in ["up-gone", "up-added", "up-ok"] {
            let (sb, b, d) = server(case, None, None);
            let src = local_tree(&d);
            let out = run(&src, &path_of(&sb, "/up"), &b, &b, &d, match case {
                "up-gone" => Box::new(|_, b, _| drop(b.files.lock().unwrap().remove("/up/tree/a"))),
                "up-added" => Box::new(|_, _, d| fs::write(d.join("tree/sub/new"), THEIRS).unwrap()),
                _ => Box::new(|_, _, _| {}),
            });
            match case {
                "up-gone" => {
                    assert_eq!(fs::read(src.join("a")).unwrap(), MINE, "UPLOAD: A FILE WHOSE COPY WENT MUST STAY; {out:?}");
                    assert!(!src.join("sub").exists(), "what was copied unchanged goes");
                }
                "up-added" => {
                    assert_eq!(fs::read(src.join("sub/new")).unwrap(), THEIRS, "UPLOAD: A FILE ADDED AFTER THE COPY MUST STAY; {out:?}");
                    assert!(!src.join("a").exists() && !src.join("sub/b").exists());
                }
                _ => {
                    assert!(out.errors.is_empty(), "{out:?}");
                    assert!(!src.exists());
                }
            }
            let _ = fs::remove_dir_all(&d);
        }

        // From a server to here: a child whose copy went, and one added, stay on the server.
        for case in ["down-gone", "down-added", "down-ok"] {
            let (sa, a, d) = server(case, None, None);
            tree(&a);
            let dest = d.join("dest");
            fs::create_dir_all(&dest).unwrap();
            let out = run(&path_of(&sa, "/up/tree"), &dest, &a, &a, &d, match case {
                "down-gone" => Box::new(|_, _, d| fs::remove_file(d.join("dest/tree/a")).unwrap()),
                "down-added" => Box::new(|a, _, _| drop(a.files.lock().unwrap().insert("/up/tree/sub/new".into(), Node::File(THEIRS.to_vec(), 7)))),
                _ => Box::new(|_, _, _| {}),
            });
            match case {
                "down-gone" => {
                    assert!(matches!(at(&a, "/up/tree/a"), Some(Node::File(x, _)) if x == MINE), "DOWNLOAD: A FILE WHOSE COPY WENT MUST STAY; {out:?}");
                    assert_eq!(at(&a, "/up/tree/sub/b"), None);
                }
                "down-added" => {
                    assert!(at(&a, "/up/tree/sub/new").is_some(), "DOWNLOAD: A FILE ADDED AFTER THE COPY MUST STAY; {out:?}");
                    assert_eq!(at(&a, "/up/tree/a"), None);
                }
                _ => {
                    assert!(out.errors.is_empty(), "{out:?}");
                    assert_eq!(at(&a, "/up/tree"), None);
                    assert_eq!(fs::read(dest.join("tree/sub/b")).unwrap(), MINE);
                }
            }
            let _ = fs::remove_dir_all(&d);
        }
    }
}
