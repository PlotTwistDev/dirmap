# macOS permissions

macOS asks you before an app can do certain things, and keeps the answers under **System Settings
> Privacy & Security**. Filescape works without any of them, but some jobs need one turned on. This
page says what each one is for and how to turn it on.

| Permission | What it lets Filescape do | Needed for |
|---|---|---|
| **Files & Folders** | Read your Desktop, Documents, Downloads, iCloud Drive, external and network drives | Scanning and browsing those folders. macOS asks the first time. |
| **Full Disk Access** | Read other apps' data and the protected parts of `~/Library` | A complete scan, with nothing counted as unreadable |
| **App Management** | Change, move or delete other apps (`.app` bundles) | Deleting, moving or renaming apps, and cleaning up inside them |
| **Automation (Finder)** | Ask Finder to move items to the Trash | **Move to Trash**, so Finder's **Put Back** works |

When an operation fails because one of these is off, the status bar shows the error with a button
such as **Allow App Management…** that opens the right page of System Settings. Press **F1** over
the button to come back to this page.

## Files & Folders

The first time Filescape opens your Desktop, Documents or Downloads folder, iCloud Drive, a
removable drive or a network volume, macOS asks, for example **"Filescape" would like to access
files in your Documents folder**. Click **Allow**. If you clicked **Don't Allow**, that folder
counts as unreadable; turn it back on under **System Settings > Privacy & Security > Files &
Folders > Filescape**. Giving Filescape **Full Disk Access** covers all of these, so macOS stops
asking.

## Full Disk Access

Even with every folder allowed, macOS keeps other apps' data (Mail, Messages, Safari, Time Machine
settings and parts of `~/Library`) closed unless an app has Full Disk Access. Without it those
folders are counted as unreadable and their space isn't in the totals.

1. Open **System Settings > Privacy & Security > Full Disk Access**.
2. If Filescape is in the list, turn it on. If it isn't, click **+**, choose **Filescape** in your
   Applications folder and click **Open**, then make sure it's turned on.
3. Enter your password or use Touch ID if asked.
4. Quit Filescape and open it again (macOS may offer **Quit & Reopen**), then scan again.

After a scan with unreadable items, the status bar shows **Allow Full Disk Access…**, which opens
this page of System Settings. It's also under **⚙ Settings > Advanced > Permissions**. See
[Folder access on macOS](../disk-usage/hidden-and-unreadable.md#folder-access-on-macos).

## App Management

Since macOS 13 Ventura, an app can't change or delete another app unless you've given it **App
Management**. Without it, deleting, moving or renaming an app such as `Zoom.app`, or deleting
files inside one (for example with **Delete Permanently** on a folder that holds apps), fails
with **Operation not permitted**, and macOS may show a notice that **"Filescape" was prevented
from modifying apps on your Mac**. Nothing is changed when this happens.

To allow it:

1. Open **System Settings > Privacy & Security > App Management**.
2. If Filescape is in the list, turn it on. If it isn't, click **+**, choose **Filescape** in your
   Applications folder and click **Open**, then make sure it's turned on.
3. Enter your password or use Touch ID if asked.
4. Try the operation again. If it still fails, quit Filescape and open it again first.

When an operation on an app fails this way, the status bar shows **Allow App Management…**, which
opens this page of System Settings.

Good to know:

- **Move to Trash** goes through Finder, which may ask for your password itself instead. Apps
  installed for all users, or by an installer, can need an administrator either way.
- Apps that come with macOS (in `/System/Applications`, such as Safari and Mail) can't be deleted
  by any app, with or without this permission.
- Filescape doesn't need App Management to show, open or measure apps, or to look inside them with
  **Show Package Contents**. Turn it on only if you want to remove or reorganise apps with
  Filescape.

## Automation (Finder)

Filescape moves items to the Trash by asking Finder to do it, so **Put Back** works as it does in
Finder. The first time, macOS asks **"Filescape" wants access to control "Finder"**. Click
**Allow**. If you clicked **Don't Allow**, moving to the Trash fails with **Not authorized to send
Apple events to Finder**, and the status bar shows **Allow Finder control…**. To turn it back on:

1. Open **System Settings > Privacy & Security > Automation**.
2. Find **Filescape** and turn on **Finder** under it.
3. Try again.

**Delete Permanently** doesn't use Finder, so it works without this.

## Related topics

- [Installation and first launch](installation.md)
- [Hidden, system and unreadable files](../disk-usage/hidden-and-unreadable.md)
- [Right-click menus and file operations](../analysis/file-operations.md)
- [Troubleshooting](../troubleshooting/index.md)
