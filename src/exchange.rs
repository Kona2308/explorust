//! Exchanging files with other programs: Windows clipboard and OLE drag & drop.

use eframe::egui::{self, pos2, Pos2, Rect};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Files dragged over the window by any program, as the drop target sees them.
#[derive(Clone)]
pub struct Hover {
    pub pos: Pos2,
    pub count: usize,
    pub target: Option<PathBuf>,
    pub moves: bool,
}

pub struct Dropped {
    pub paths: Vec<PathBuf>,
    pub target: PathBuf,
    pub moves: bool,
}

/// Shared between the UI and the drop target that Windows calls.
#[derive(Default)]
pub struct DropState {
    /// Folders on screen, in points; later entries lie on top.
    pub zones: Vec<(Rect, PathBuf)>,
    pub scale: f32,
    pub hover: Option<Hover>,
    pub dropped: Vec<Dropped>,
}

pub type Shared = Arc<Mutex<DropState>>;

pub fn zone_at(zones: &[(Rect, PathBuf)], pos: Pos2) -> Option<&PathBuf> {
    zones.iter().rev().find(|(r, _)| r.contains(pos)).map(|(_, p)| p)
}

/// Ctrl+V. egui only reports it when the clipboard holds text, so it is caught earlier.
static PASTE_KEY: AtomicBool = AtomicBool::new(false);

pub fn take_paste_key() -> bool {
    PASTE_KEY.swap(false, Ordering::Relaxed)
}

pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::fsops;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::core::{implement, w, Ref, HSTRING};
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, POINT, POINTL, WPARAM};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::{
        IDropSource, IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium, CF_HDROP,
        DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
    };
    use windows::Win32::System::SystemServices::{MK_CONTROL, MK_SHIFT, MODIFIERKEYS_FLAGS};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_CONTROL, VK_LBUTTON, VK_MENU};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        BHID_DataObject, DragQueryFileW, ILFree, SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
        SHParseDisplayName, DROPFILES, HDROP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetCursorPos, PostMessageW, WindowFromPoint, GA_ROOT, MSG, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };

    fn hwnd(w: isize) -> HWND {
        HWND(w as *mut _)
    }

    fn absolute(p: &Path) -> PathBuf {
        std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
    }

    // -------------------------------------------------------------- clipboard

    /// Closes the clipboard again on every way out.
    struct Clipboard;

    impl Clipboard {
        fn open(window: isize) -> Option<Clipboard> {
            // another program may hold it for a moment
            for _ in 0..10 {
                if unsafe { OpenClipboard(Some(hwnd(window))) }.is_ok() {
                    return Some(Clipboard);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            None
        }
    }

    impl Drop for Clipboard {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }

    fn drop_effect_format() -> u32 {
        unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
    }

    fn put(format: u32, bytes: &[u8]) -> bool {
        unsafe {
            let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { return false };
            let ptr = GlobalLock(mem) as *mut u8;
            if ptr.is_null() {
                let _ = GlobalFree(Some(mem));
                return false;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            let _ = GlobalUnlock(mem);
            // on success the memory belongs to Windows
            let ok = SetClipboardData(format, Some(HANDLE(mem.0))).is_ok();
            if !ok {
                let _ = GlobalFree(Some(mem));
            }
            ok
        }
    }

    /// Changes whenever any program writes to the clipboard.
    pub fn clipboard_version() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    pub fn set_clipboard_files(window: isize, paths: &[PathBuf], cut: bool) -> bool {
        if window == 0 {
            return true;
        }
        let header = std::mem::size_of::<DROPFILES>();
        let mut data = vec![0u8; header];
        data[0..4].copy_from_slice(&(header as u32).to_le_bytes()); // offset of the list
        data[header - 4..].copy_from_slice(&1u32.to_le_bytes()); // UTF-16
        for p in paths {
            for unit in absolute(p).as_os_str().encode_wide().chain([0]) {
                data.extend_from_slice(&unit.to_le_bytes());
            }
        }
        data.extend_from_slice(&[0, 0]);
        let effect = if cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0 };
        let Some(_open) = Clipboard::open(window) else { return false };
        unsafe { EmptyClipboard() }.is_ok()
            && put(CF_HDROP.0 as u32, &data)
            && put(drop_effect_format(), &effect.to_le_bytes())
    }

    pub fn clear_clipboard(window: isize) {
        if window == 0 {
            return;
        }
        if let Some(_open) = Clipboard::open(window) {
            let _ = unsafe { EmptyClipboard() };
        }
    }

    /// Files on the clipboard, and whether they were cut.
    pub fn clipboard_files(window: isize) -> Option<(Vec<PathBuf>, bool)> {
        if window == 0 {
            return None;
        }
        unsafe {
            IsClipboardFormatAvailable(CF_HDROP.0 as u32).ok()?;
            let _open = Clipboard::open(window)?;
            let files = drop_files(HDROP(GetClipboardData(CF_HDROP.0 as u32).ok()?.0));
            let mut effect = 0u32;
            if let Ok(h) = GetClipboardData(drop_effect_format()) {
                let mem = HGLOBAL(h.0);
                let ptr = GlobalLock(mem) as *const u32;
                if !ptr.is_null() {
                    if GlobalSize(mem) >= 4 {
                        effect = ptr.read_unaligned();
                    }
                    let _ = GlobalUnlock(mem);
                }
            }
            let cut = effect & DROPEFFECT_MOVE.0 != 0 && effect & DROPEFFECT_COPY.0 == 0;
            (!files.is_empty()).then_some((files, cut))
        }
    }

    unsafe fn drop_files(h: HDROP) -> Vec<PathBuf> {
        let count = DragQueryFileW(h, u32::MAX, None);
        (0..count)
            .map(|i| {
                let len = DragQueryFileW(h, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(h, i, Some(&mut buf)) as usize;
                PathBuf::from(std::ffi::OsString::from_wide(&buf[..got]))
            })
            .collect()
    }

    /// Looks at every window message before winit does.
    pub fn watch_paste_key(msg: *const std::ffi::c_void) {
        unsafe {
            let msg = &*(msg as *const MSG);
            if msg.message == WM_KEYDOWN
                && msg.wParam.0 == b'V' as usize
                && GetKeyState(VK_CONTROL.0 as i32) < 0
                && GetKeyState(VK_MENU.0 as i32) >= 0
            {
                PASTE_KEY.store(true, Ordering::Relaxed);
            }
        }
    }

    // -------------------------------------------------------------- dragging out

    fn data_object(paths: &[PathBuf]) -> windows::core::Result<IDataObject> {
        unsafe {
            let mut ids: Vec<*const ITEMIDLIST> = Vec::new();
            for p in paths {
                let mut id = std::ptr::null_mut();
                if SHParseDisplayName(&HSTRING::from(absolute(p).as_os_str()), None, &mut id, 0, None).is_ok() {
                    ids.push(id);
                }
            }
            let data = SHCreateShellItemArrayFromIDLists(&ids).and_then(|a| a.BindToHandler(None, &BHID_DataObject));
            for id in ids {
                ILFree(Some(id));
            }
            data
        }
    }

    /// True while the button is really held and the pointer is over another window.
    pub fn dragging_outside(window: isize) -> bool {
        unsafe {
            let mut p = POINT::default();
            window != 0
                && GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0
                && GetCursorPos(&mut p).is_ok()
                && GetAncestor(WindowFromPoint(p), GA_ROOT) != hwnd(window)
        }
    }

    /// Hands the drag over to Windows; returns when the user lets go.
    pub fn drag_out(window: isize, paths: &[PathBuf]) {
        let Ok(data) = data_object(paths) else { return };
        unsafe {
            let effects = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
            let _ = SHDoDragDrop(Some(hwnd(window)), &data, None::<&IDropSource>, effects);
            // Windows swallowed the button release; without it the window would think it is still held
            let _ = PostMessageW(Some(hwnd(window)), WM_MOUSEMOVE, WPARAM(0), LPARAM(0));
            let _ = PostMessageW(Some(hwnd(window)), WM_LBUTTONUP, WPARAM(0), LPARAM(0));
        }
    }

    // -------------------------------------------------------------- drop target

    #[implement(IDropTarget)]
    struct Target {
        window: isize,
        ctx: egui::Context,
        state: Shared,
        files: Mutex<Vec<PathBuf>>,
    }

    fn files_of(data: Option<&IDataObject>) -> Vec<PathBuf> {
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        unsafe {
            let Some(mut medium) = data.and_then(|d| d.GetData(&format).ok()) else { return Vec::new() };
            let files = drop_files(HDROP(medium.u.hGlobal.0));
            ReleaseStgMedium(&mut medium);
            files
        }
    }

    impl Target {
        /// Finds the folder under the pointer and tells the source what would happen there.
        fn update(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Option<Dropped> {
            let mut p = POINT { x: pt.x, y: pt.y };
            let _ = unsafe { ScreenToClient(hwnd(self.window), &mut p) };
            let files = self.files.lock().unwrap();
            let mut state = self.state.lock().unwrap();
            let scale = state.scale.max(0.1);
            let pos = pos2(p.x as f32 / scale, p.y as f32 / scale);
            let (ctrl, shift) = (keys.contains(MK_CONTROL), keys.contains(MK_SHIFT));
            let allowed = unsafe { *effect };
            let found = zone_at(&state.zones, pos).cloned().and_then(|target| {
                let mut moves = fsops::drop_moves(&files, &target, ctrl, shift)?;
                if moves && !allowed.contains(DROPEFFECT_MOVE) {
                    moves = false;
                }
                (moves || allowed.contains(DROPEFFECT_COPY)).then_some((target, moves))
            });
            let result = match &found {
                Some((_, true)) => DROPEFFECT_MOVE,
                Some((_, false)) => DROPEFFECT_COPY,
                None => DROPEFFECT_NONE,
            };
            unsafe { *effect = result };
            state.hover = (!files.is_empty()).then(|| Hover {
                pos,
                count: files.len(),
                target: found.as_ref().map(|f| f.0.clone()),
                moves: found.as_ref().is_some_and(|f| f.1),
            });
            drop(state);
            self.ctx.request_repaint();
            found.map(|(target, moves)| Dropped { paths: files.clone(), target, moves })
        }
    }

    impl IDropTarget_Impl for Target_Impl {
        fn DragEnter(
            &self,
            data: Ref<IDataObject>,
            keys: MODIFIERKEYS_FLAGS,
            pt: &POINTL,
            effect: *mut DROPEFFECT,
        ) -> windows::core::Result<()> {
            *self.files.lock().unwrap() = files_of(data.as_ref());
            self.update(keys, pt, effect);
            Ok(())
        }

        fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
            self.update(keys, pt, effect);
            Ok(())
        }

        fn DragLeave(&self) -> windows::core::Result<()> {
            self.files.lock().unwrap().clear();
            self.state.lock().unwrap().hover = None;
            self.ctx.request_repaint();
            Ok(())
        }

        fn Drop(
            &self,
            data: Ref<IDataObject>,
            keys: MODIFIERKEYS_FLAGS,
            pt: &POINTL,
            effect: *mut DROPEFFECT,
        ) -> windows::core::Result<()> {
            *self.files.lock().unwrap() = files_of(data.as_ref());
            let dropped = self.update(keys, pt, effect);
            if dropped.as_ref().is_some_and(|d| d.moves) {
                // The files are moved here. Reporting "move" would ask the source to delete them as well.
                unsafe { *effect = DROPEFFECT_NONE };
            }
            self.files.lock().unwrap().clear();
            let mut state = self.state.lock().unwrap();
            state.hover = None;
            state.dropped.extend(dropped);
            Ok(())
        }
    }

    pub fn accept_drops(window: isize, ctx: &egui::Context, state: &Shared) {
        if window == 0 {
            return;
        }
        let target: IDropTarget =
            Target { window, ctx: ctx.clone(), state: state.clone(), files: Mutex::default() }.into();
        unsafe {
            let _ = OleInitialize(None);
            let _ = RegisterDragDrop(hwnd(window), &target);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::System::SystemServices::MK_LBUTTON;

        /// Runs a complete drop with a real shell data object, without touching the mouse.
        #[test]
        fn drop_from_shell() {
            let dir = std::env::temp_dir().join(format!("explorust-drop-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("ziel")).unwrap();
            let files = vec![dir.join("ä b.txt"), dir.join("c.txt")];
            for f in &files {
                std::fs::write(f, "x").unwrap();
            }
            unsafe { OleInitialize(None).unwrap() };
            let data = data_object(&files).unwrap();
            assert_eq!(files_of(Some(&data)), files);

            let state = Shared::default();
            {
                let mut s = state.lock().unwrap();
                s.scale = 2.0;
                s.zones = vec![
                    (Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0)), dir.clone()),
                    (Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 20.0)), dir.join("ziel")),
                ];
            }
            let target: IDropTarget = Target {
                window: 0,
                ctx: egui::Context::default(),
                state: state.clone(),
                files: Mutex::default(),
            }
            .into();
            let all = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            let (on_folder, on_background) = (POINTL { x: 20, y: 20 }, POINTL { x: 20, y: 120 });
            unsafe {
                let mut effect = all;
                target.DragEnter(&data, MK_LBUTTON, on_folder, &mut effect).unwrap();
                assert_eq!(effect, DROPEFFECT_MOVE);
                assert_eq!(state.lock().unwrap().hover.as_ref().unwrap().count, 2);
                // the folder the files are already in
                effect = all;
                target.DragOver(MK_LBUTTON, on_background, &mut effect).unwrap();
                assert_eq!(effect, DROPEFFECT_NONE);
                effect = all;
                target.DragOver(MK_LBUTTON | MK_CONTROL, on_folder, &mut effect).unwrap();
                assert_eq!(effect, DROPEFFECT_COPY);
                effect = DROPEFFECT_COPY; // the source forbids moving
                target.DragOver(MK_LBUTTON, on_folder, &mut effect).unwrap();
                assert_eq!(effect, DROPEFFECT_COPY);
                effect = all;
                target.Drop(&data, MODIFIERKEYS_FLAGS(0), on_folder, &mut effect).unwrap();
                assert_eq!(effect, DROPEFFECT_NONE); // the source must not delete anything
            }
            let s = state.lock().unwrap();
            assert!(s.hover.is_none());
            assert_eq!(s.dropped.len(), 1);
            assert!(s.dropped[0].moves);
            assert_eq!(s.dropped[0].paths, files);
            assert_eq!(s.dropped[0].target, dir.join("ziel"));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn clipboard_version() -> u32 {
        0
    }
    pub fn set_clipboard_files(_window: isize, _paths: &[PathBuf], _cut: bool) -> bool {
        true
    }
    pub fn clear_clipboard(_window: isize) {}
    pub fn clipboard_files(_window: isize) -> Option<(Vec<PathBuf>, bool)> {
        None
    }
    pub fn dragging_outside(_window: isize) -> bool {
        false
    }
    pub fn drag_out(_window: isize, _paths: &[PathBuf]) {}
    pub fn accept_drops(_window: isize, _ctx: &egui::Context, _state: &Shared) {}
}
