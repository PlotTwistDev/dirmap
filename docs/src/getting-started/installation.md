# Installation and first launch

Nothing of Filescape's runs in the background. On Windows you can install it or run it from a
folder; on Linux you can also install it as a package, so it shows up in your application menu.

## Windows

1. Download `Filescape-windows-setup.exe` and open it. It installs Filescape just for you, so it
   doesn't ask for an administrator password, and adds it to the Start menu.
2. If Windows SmartScreen warns about an unrecognised app, choose **More info**, then **Run anyway**.
3. Leave **Launch Filescape** ticked on the last page, or start it from the Start menu later.

It goes in `%LOCALAPPDATA%\Programs\Filescape`. To remove it, open **Settings > Apps > Installed
apps**, find Filescape and choose **Uninstall**. Your settings and licence are kept, in case you
install it again. To install a newer version, run its setup: it replaces the old one in place.

**Portable copy.** If you'd rather not install anything, download `Filescape-windows.zip` instead
and extract the `Filescape` folder in it anywhere, for example to a USB drive or `C:\Tools`, then
double-click `Filescape.exe` in it. Keep the files in the folder together: the `.dll` files beside
`Filescape.exe` are the AI engine for Ask AI and the Lab.

**For administrators.** `Filescape-windows-setup.exe /ALLUSERS` installs it for everyone on the
computer, in Program Files. Add `/VERYSILENT` to install without any windows.

The first time it starts without administrator rights, Filescape asks whether to restart as
administrator:

![The administrator question](../images/admin-prompt.png)

| Choice | What happens |
|---|---|
| **🛡 Yes, always** | Restarts as administrator now, and every time from now on. Windows shows its usual permission prompt. |
| **Just this once** | Restarts as administrator now and asks again next time. |
| **No, don't ask again** | Carries on without administrator rights and never asks again. |

You can change this later under **⚙ Settings > Advanced**. See
[Running as administrator](../settings/administrator.md) for what difference it makes.

## Linux

Pick whichever suits your system. All of them need a 64-bit x86 system with glibc 2.35 or later
(Ubuntu 22.04, Debian 12, Fedora 36 or newer), running X11 or Wayland.

| Download | For | How |
|---|---|---|
| `Filescape-linux.AppImage` | Any distribution | Make it executable (`chmod +x Filescape-linux.AppImage`, or tick **Allow executing file as program** in its properties) and double-click it. |
| `Filescape-linux.deb` | Ubuntu, Debian, Linux Mint, Pop!_OS | Double-click it, or run `sudo apt install ./Filescape-linux.deb`. |
| `Filescape-linux.rpm` | Fedora, RHEL, openSUSE | Double-click it, or run `sudo dnf install ./Filescape-linux.rpm` (`sudo zypper install` on openSUSE). |
| `Filescape-linux.tar.gz` | Any distribution | Extract it (`tar xzf Filescape-linux.tar.gz`) and run `./filescape/filescape`. Keep the `.so` files beside it: they are the AI engine. |

The `.deb` and `.rpm` add Filescape to your application menu and put `filescape` on your path, so
you can also start it from a terminal with a folder to scan: `filescape ~/Videos`. To remove it,
use `sudo apt remove filescape` or `sudo dnf remove filescape`.

With the `.tar.gz`, you can copy `filescape.desktop` to `~/.local/share/applications/` (edit its
`Exec=` line to point at the program) and `filescape.png` to `~/.local/share/icons/` so Filescape
appears in your application menu with its icon.

## macOS

Filescape isn't notarised by Apple yet, so macOS blocks it the first time you open it. You only
need to allow it once.

1. Download `Filescape-macos.dmg`, open it and drag `Filescape.app` onto **Applications**.
2. Open Filescape from your Applications folder. macOS says **"Filescape" Not Opened**. Click
   **Done**, not **Move to Trash**.
3. Open **System Settings > Privacy & Security** and scroll down to **Security**, where it says
   **"Filescape" was blocked to protect your Mac**. Click **Open Anyway**.
4. Enter your password or use Touch ID, then click **Open Anyway** once more. From now on
   Filescape opens normally.

The **Open Anyway** button only shows for about an hour after the blocked attempt; if it's gone,
open Filescape again and repeat step 3. On **macOS 14 Sonoma and earlier** there's a shortcut
instead: Control-click (or right-click) Filescape in Applications, choose **Open**, then **Open**
again.

**Advanced:** if you're comfortable with Terminal, this removes the download flag macOS puts on
the app, so it opens straight away:

```sh
xattr -dr com.apple.quarantine /Applications/Filescape.app
```

### Folder access

When Filescape first scans your Desktop, Documents, Downloads or an external drive, macOS asks
whether it may read that folder. Click **Allow**. Other apps' data stays closed even then, so for a
complete scan (and no more of these questions), give Filescape **Full Disk Access**:

1. Open **System Settings > Privacy & Security > Full Disk Access**.
2. If Filescape is in the list, turn it on. If it isn't, click **+**, choose **Filescape** in your
   Applications folder and click **Open**, then make sure it's turned on.
3. Enter your password or use Touch ID if asked.
4. Quit Filescape and open it again (macOS may offer **Quit & Reopen**), then scan again.

Without it, protected folders are counted as unreadable. See
[Folder access on macOS](../disk-usage/hidden-and-unreadable.md#folder-access-on-macos).

Deleting or moving other apps with Filescape needs one more permission, **App Management**. See
[macOS permissions](macos-permissions.md) for it and the others macOS may ask about.

The same steps are at <https://filescape.app/mac>.

## Building from source

With Rust 1.95 or newer installed from <https://rustup.rs>:

```sh
git clone https://github.com/PlotTwistDev/dirmap
cd Filescape
cargo run --release -- /path/to/scan
```

## The first launch

Filescape opens on the drive list. Pick a drive, or type a folder and press **Enter**. Everything
you change in **⚙ Settings** is remembered for next time. See [Quick Start](quick-start.md).

## Related topics

- [System requirements](system-requirements.md)
- [Running as administrator](../settings/administrator.md)
- [Command line](../reference/command-line.md)
