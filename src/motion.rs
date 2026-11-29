//! Whether the system asks for less motion (macOS: Reduce motion; Windows: Show animations in
//! Windows off; GNOME: Reduced animation / animations off). Filescape's own animations, like the
//! drag card's lift and settle, are skipped then. Found out on a background thread at start and
//! again every minute, so it never holds up drawing; until it's known, motion is on.
//! `FILESCAPE_REDUCE_MOTION=1` (or `0`) overrides it.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

/// 0: motion is fine, 1: reduce it, 2: not asked yet, 3: being found out.
static STATE: AtomicU8 = AtomicU8::new(2);

/// Whether to leave out animations.
pub fn reduced() -> bool {
    match STATE.load(Ordering::Relaxed) {
        1 => true,
        2 => {
            if STATE.compare_exchange(2, 3, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                let _ = std::thread::Builder::new().name("reduce-motion".into()).spawn(|| loop {
                    STATE.store(ask() as u8, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_secs(60));
                });
            }
            false
        }
        _ => false,
    }
}

fn ask() -> bool {
    if let Ok(v) = std::env::var("FILESCAPE_REDUCE_MOTION") {
        return v.trim() == "1";
    }
    system()
}

#[cfg(target_os = "macos")]
fn system() -> bool {
    std::process::Command::new("defaults")
        .args(["read", "com.apple.universalaccess", "reduceMotion"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
}

#[cfg(windows)]
fn system() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut on: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the pointer given.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut on as *mut i32).cast(), 0) };
    ok != 0 && on == 0
}

#[cfg(not(any(target_os = "macos", windows)))]
fn system() -> bool {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "false")
}
