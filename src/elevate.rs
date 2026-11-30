//! Running with administrator rights, so folders Windows hides from ordinary programs
//! (other users' profiles, System Volume Information, ...) can be read.
//!
//! The choice is kept in its own small file rather than with the other settings, because it has
//! to be read before the window exists and written before a restart.

use std::path::PathBuf;

/// What to do at start when dirmap isn't running as administrator.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum AdminMode {
    /// Ask once (the first-run prompt).
    #[default]
    Ask,
    /// Restart as administrator straight away.
    Always,
    /// Stay as we are and don't ask.
    Never,
}

/// Command-line marker on the restarted copy, so a declined or failed elevation can't loop.
pub const ELEVATED_FLAG: &str = "--elevated";

/// Whether this platform has a "restart as administrator" we can trigger (Windows' UAC prompt).
pub fn can_elevate() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
pub fn is_elevated() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

#[cfg(unix)]
pub fn is_elevated() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[cfg(not(any(windows, unix)))]
pub fn is_elevated() -> bool {
    false
}

/// macOS only: true when Filescape clearly lacks Full Disk Access. macOS hides other apps' data
/// (Mail, Safari, Messages, Time Machine settings…) from apps without it, so those folders are
/// counted as unreadable. Probes folders that only Full Disk Access opens; any that open means it
/// has access, and if none exist we can't tell, so say nothing. Always false elsewhere.
#[cfg(target_os = "macos")]
pub fn missing_full_disk_access() -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let probes = [
        PathBuf::from("/Library/Application Support/com.apple.TCC"),
        home.join("Library/Safari"),
        home.join("Library/Mail"),
        home.join("Library/Messages"),
    ];
    let mut denied = false;
    for p in &probes {
        match std::fs::read_dir(p) {
            Ok(_) => return false,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => denied = true,
            Err(_) => {}
        }
    }
    denied
}

#[cfg(not(target_os = "macos"))]
pub fn missing_full_disk_access() -> bool {
    false
}

/// macOS: open System Settings at Privacy & Security > Full Disk Access.
pub fn open_full_disk_access_settings() {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
            .spawn();
    }
}

/// A macOS privacy setting that a failed file operation may need turned on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MacPermission {
    /// Privacy & Security > App Management: changing or deleting other apps' bundles (.app).
    AppManagement,
    /// Privacy & Security > Automation: asking Finder to move things to the Trash.
    Automation,
    /// Privacy & Security > Full Disk Access: other apps' data and protected folders.
    FullDiskAccess,
}

impl MacPermission {
    /// The status-bar button that opens the setting.
    pub fn button(self) -> &'static str {
        match self {
            Self::AppManagement => "Allow App Management…",
            Self::Automation => "Allow Finder control…",
            Self::FullDiskAccess => "Allow Full Disk Access…",
        }
    }

    pub fn hover(self) -> &'static str {
        match self {
            Self::AppManagement => {
                "macOS stops apps changing or deleting other apps unless they have App Management. Opens System Settings: \
                 turn on Filescape (or add it with +), then try again. Press F1 for more."
            }
            Self::Automation => {
                "Filescape moves things to the Trash through Finder, so Put Back works, and macOS needs your OK for that. \
                 Opens System Settings: under Filescape, turn on Finder, then try again."
            }
            Self::FullDiskAccess => {
                "macOS may be keeping this item closed to Filescape. Opens System Settings: turn on Filescape (or add it with +), \
                 then quit and reopen Filescape and try again. Locked files and the system's own folders stay protected either way."
            }
        }
    }

    /// The Help Centre section that explains it.
    pub fn help(self) -> &'static str {
        match self {
            Self::AppManagement => crate::help::topics::MAC_APP_MANAGEMENT,
            Self::Automation => crate::help::topics::MAC_AUTOMATION,
            Self::FullDiskAccess => crate::help::topics::MAC_FULL_DISK_ACCESS,
        }
    }

    /// Open System Settings at this page of Privacy & Security.
    pub fn open(self) {
        match self {
            Self::FullDiskAccess => open_full_disk_access_settings(),
            Self::AppManagement => open_privacy_pane("Privacy_AppBundles"),
            Self::Automation => open_privacy_pane("Privacy_Automation"),
        }
    }
}

#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn open_privacy_pane(anchor: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(format!("x-apple.systempreferences:com.apple.preference.security?{anchor}")).spawn();
    }
}

/// macOS: the privacy setting a failed operation's message points to, if any. Always `None`
/// elsewhere. macOS refuses with "Operation not permitted" (not "Permission denied") when its
/// privacy protection is in the way; inside or on an app bundle that's App Management.
pub fn permission_for_error(text: &str) -> Option<MacPermission> {
    if cfg!(target_os = "macos") { classify_error(text) } else { None }
}

pub(crate) fn classify_error(text: &str) -> Option<MacPermission> {
    // -1743: "Not authorized to send Apple events to Finder."
    if text.contains("(-1743)") || text.contains("Not authorized to send Apple events") {
        return Some(MacPermission::Automation);
    }
    if !text.contains("Operation not permitted") {
        return None;
    }
    if names_app_bundle(text) { Some(MacPermission::AppManagement) } else { Some(MacPermission::FullDiskAccess) }
}

/// Whether the text names something ending in `.app` (an item or a folder on a path).
fn names_app_bundle(text: &str) -> bool {
    text.match_indices(".app").any(|(i, _)| {
        let after = text[i + 4..].chars().next();
        i > 0 && !after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
    })
}

#[cfg(test)]
mod permission_tests {
    use super::*;

    #[test]
    fn errors_point_to_the_right_setting() {
        let c = classify_error;
        assert_eq!(c("~/Applications/Zoom.app/Contents/Info.plist: Operation not permitted"), Some(MacPermission::AppManagement));
        assert_eq!(c("Couldn't rename Zoom.app: Operation not permitted (os error 1)"), Some(MacPermission::AppManagement));
        assert_eq!(c("Couldn't move Zoom.app: Operation not permitted (os error 1)"), Some(MacPermission::AppManagement));
        assert_eq!(c("~/Library/Mail/V10: Operation not permitted"), Some(MacPermission::FullDiskAccess));
        assert_eq!(c("~/notes.applescript: Operation not permitted"), Some(MacPermission::FullDiskAccess));
        assert_eq!(c("Finder couldn't move it to the Trash: execution error: Not authorized to send Apple events to Finder. (-1743)"), Some(MacPermission::Automation));
        assert_eq!(c("Zoom.app: Permission denied"), None);
        assert_eq!(c("There's already something called Zoom.app here."), None);
    }
}

fn pref_file() -> Option<PathBuf> {
    eframe::storage_dir(crate::APP_ID).map(|d| d.join("admin-mode"))
}

pub fn load_mode() -> AdminMode {
    match pref_file().and_then(|f| std::fs::read_to_string(f).ok()).as_deref().map(str::trim) {
        Some("always") => AdminMode::Always,
        Some("never") => AdminMode::Never,
        _ => AdminMode::Ask,
    }
}

pub fn save_mode(mode: AdminMode) {
    let Some(f) = pref_file() else { return };
    if let Some(dir) = f.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = match mode {
        AdminMode::Ask => "ask",
        AdminMode::Always => "always",
        AdminMode::Never => "never",
    };
    let _ = std::fs::write(f, text);
}

/// Start a second copy of dirmap as administrator (Windows shows its UAC prompt), with the same
/// command line. Returns true if it started, in which case this copy should close; false if the
/// user said no or it isn't possible here.
#[cfg(windows)]
pub fn relaunch_elevated() -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let Ok(exe) = std::env::current_exe() else { return false };
    let mut params: Vec<String> = std::env::args().skip(1).filter(|a| a != ELEVATED_FLAG).map(|a| quote_arg(&a)).collect();
    params.push(ELEVATED_FLAG.to_string());
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file, params) = (wide("runas".as_ref()), wide(exe.as_os_str()), wide(params.join(" ").as_ref()));
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ptr(), std::ptr::null(), SW_SHOWNORMAL) };
    // ShellExecute reports success as a value above 32.
    r as isize > 32
}

#[cfg(not(windows))]
pub fn relaunch_elevated() -> bool {
    false
}

/// Quote one argument the way Windows programs parse their command line: wrap in quotes, and
/// double any backslashes that come right before a quote (so `C:\` doesn't swallow the closing one).
#[cfg_attr(not(windows), allow(dead_code))]
fn quote_arg(a: &str) -> String {
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in a.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::quote_arg;

    #[test]
    fn quoting() {
        assert_eq!(quote_arg(r"C:\"), r#""C:\\""#);
        assert_eq!(quote_arg(r"D:\My Files"), r#""D:\My Files""#);
        assert_eq!(quote_arg(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_arg(r#"a\"b"#), r#""a\\\"b""#);
    }
}
