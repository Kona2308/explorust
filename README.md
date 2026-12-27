# Explorust

A fast dark-mode file manager for Windows, written in Rust (egui). It looks like the
Windows 11 File Explorer (21H2): same layout, colours and fonts, with the real shell icons,
thumbnails and type names. The interface is German on a German Windows, otherwise English.

The program icon is taken from the File Explorer of your own Windows, when building and when starting.
It belongs to Microsoft and is not part of this repository. Explorust is not a Microsoft product.

`explorust.exe <folder>` opens that folder directly.

Source: `main.rs` (state, commands, keys), `view.rs` (window layout), `theme.rs` (colours, fonts,
widgets), `win.rs` (Windows shell), `fsops.rs` (files), `lang.rs` (language),
`standard.rs` (opening folders and Win+E with Explorust),
`exchange.rs` (clipboard, drag & drop with other programs), `dnd.rs` (dragging inside the window),
`search.rs` (search), `lan.rs` (encrypted transfer between PCs), `lan_ui.rs` (its window).

## Build the .exe

1. Install Rust: https://rustup.rs  (choose the default options; on Windows it also asks for the
   "Visual Studio C++ Build Tools" - install them when prompted). Then close all terminal windows
   so the new PATH is picked up.
2. Double-click `build.bat` (or run `cargo build --release` in this folder)
3. Your program is `target\release\explorust.exe` - copy it anywhere, no installer needed.

No Rust on your PC? Download `explorust.exe` from the
[releases](https://github.com/Kona2308/explorust/releases).

To publish a new version, change `version` in `Cargo.toml` and `RELEASE_NOTES.md`, then push a tag
such as `v1.1.0`: GitHub builds the .exe and creates the release.

## Use it instead of the File Explorer

Click `...` in the toolbar and turn on "Use as default file explorer". Folders and drives that
you open on the desktop or in other programs, and Win+E, then start Explorust. The same entry turns it
off again. It only changes settings of your own user account and needs no administrator rights.

Windows remembers where `explorust.exe` is: put it in its final place first. If you move it, turn the
entry on again there; before deleting it, turn the entry off. The taskbar, the desktop, special places such as
the Recycle Bin, and programs that start `explorer.exe` themselves ("Show in folder") still use the File Explorer.

## Keys

Alt+Left/Right back/forward, Alt+Up or Backspace up, Ctrl+L or Alt+D edit path, F5 refresh,
F2 rename, Delete (to Recycle Bin), Ctrl+C / Ctrl+X / Ctrl+V, Ctrl+A, Ctrl+Shift+N new folder,
Enter open, arrows / Home / End move, Shift extends, Ctrl+click multi-select, right-click menus.

## Search

The search field looks in the open folder and everything below it, on "This PC" on all drives.
`*` and `?` are wildcards (`*.pdf`). Right-click a result to open its folder.

## Exchanging files

Cut, copy and paste use the Windows clipboard, so they work together with the File Explorer.
Files can be dragged between folders, onto the navigation pane and the address bar, and to and
from other programs: same drive moves, another drive copies, Ctrl copies, Shift moves, Esc cancels.
Existing files are never overwritten. Dragging from an empty spot draws a selection rectangle.

## Sending files to another PC

Both PCs run Explorust in the same network (Wi-Fi or cable). Click the share button in the toolbar
on both. On the receiving PC turn on receiving; it shows a six-digit code. On the sending PC select
files or folders, choose the PC, type the code and send. If the PC is not listed, enter its IP address.

Receiving is off until you turn it on and uses port 47821 (TCP and UDP); the firewall has to allow
it for private networks. The transfer is encrypted, the code changes after every wrong attempt, and
receiving turns itself off after ten. Files appear only when everything has arrived, and existing
files are never replaced. Links are left out.

## Speed notes

- Folder listing uses the metadata Windows already returns during the directory scan (no extra call per file).
- Only the rows on screen are laid out and drawn (details and tiles view), so huge folders scroll smoothly.
- Type / date / size texts are created lazily and cached; status bar, search results and breadcrumbs
  are recomputed only when something changes, not every frame.
- Drive information is loaded on a background thread, so start-up and "This PC" never block.
- The app idles at 0% CPU (repaints only on input), no animations, static C runtime, fat LTO.
