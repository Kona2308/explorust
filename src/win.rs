//! Everything that talks to the Windows shell: real icons, thumbnails, type names,
//! Quick access, property sheets and the title bar colour.

use eframe::egui::{self, ColorImage, TextureHandle};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

pub const SHELL_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
pub const SHELL_QUICK: &str = "shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}";
pub const SHELL_NETWORK: &str = "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";

/// Marks a request whose result becomes the window icon.
const WINDOW_ICON: u64 = u64::MAX;
const MAX_CACHED: usize = 3000;

#[derive(Clone, PartialEq, Eq, Hash)]
struct IconKey {
    id: String,
    px: u32,
    thumb: bool,
    stamp: u64,
}

struct Request {
    key: IconKey,
    source: String,
}

enum Slot {
    Pending,
    Missing,
    Ready(TextureHandle),
}

/// Icon cache. Icons are loaded on a worker thread so slow drives never block the UI.
pub struct Icons {
    tx: Sender<Request>,
    rx: Receiver<(IconKey, Option<ColorImage>)>,
    map: HashMap<IconKey, Slot>,
}

impl Icons {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, req_rx) = mpsc::channel::<Request>();
        let (res_tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            imp::com_init();
            let mut stack: Vec<Request> = Vec::new();
            loop {
                if stack.is_empty() {
                    match req_rx.recv() {
                        Ok(r) => stack.push(r),
                        Err(_) => return,
                    }
                }
                stack.extend(req_rx.try_iter());
                // newest first: what is on screen now wins over what was scrolled past
                let Some(r) = stack.pop() else { continue };
                let img = imp::load_image(&r.source, r.key.px, r.key.thumb);
                if res_tx.send((r.key, img)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Icons { tx, rx, map: HashMap::new() }
    }

    /// Takes over finished icons; call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((key, img)) = self.rx.try_recv() {
            if key.stamp == WINDOW_ICON {
                if let Some(img) = img {
                    let icon = egui::IconData {
                        width: img.size[0] as u32,
                        height: img.size[1] as u32,
                        rgba: img.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect(),
                    };
                    ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(icon))));
                }
                continue;
            }
            let slot = match img {
                Some(img) => Slot::Ready(ctx.load_texture("shell-icon", img, egui::TextureOptions::LINEAR)),
                None => Slot::Missing,
            };
            self.map.insert(key, slot);
        }
        if self.map.len() > MAX_CACHED {
            self.map.retain(|_, s| matches!(s, Slot::Pending));
        }
    }

    /// Forget failed and per-file icons (used by "Refresh").
    pub fn refresh(&mut self) {
        self.map.retain(|k, s| !matches!(s, Slot::Missing) && !k.thumb);
    }

    pub fn request_window_icon(&self, source: &str) {
        let key = IconKey { id: source.to_string(), px: 32, thumb: false, stamp: WINDOW_ICON };
        let _ = self.tx.send(Request { key, source: source.to_string() });
    }

    fn get(&mut self, key: IconKey, source: &str) -> Option<&TextureHandle> {
        if !self.map.contains_key(&key) {
            let _ = self.tx.send(Request { key: key.clone(), source: source.to_string() });
            self.map.insert(key, Slot::Pending);
            return None;
        }
        match self.map.get(&key) {
            Some(Slot::Ready(t)) => Some(t),
            _ => None,
        }
    }

    /// Icon of a folder, drive or shell location.
    pub fn place(&mut self, source: &str, px: u32) -> Option<&TextureHandle> {
        let key = IconKey { id: source.to_string(), px, thumb: false, stamp: 0 };
        self.get(key, source)
    }

    /// Icon of a file. Files with the same extension share one icon, except for types
    /// that carry their own. `thumb` asks for a picture of the content instead.
    pub fn file(&mut self, path: &Path, px: u32, thumb: bool, stamp: u64) -> Option<&TextureHandle> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let own = thumb
            || ["exe", "lnk", "ico", "url", "scr", "cur", "ani", "msc", "appref-ms"].contains(&ext.as_str());
        let source = path.to_string_lossy();
        let key = if own {
            IconKey { id: source.to_string(), px, thumb, stamp }
        } else {
            IconKey { id: format!("*.{ext}"), px, thumb: false, stamp: 0 }
        };
        self.get(key, &source)
    }
}

pub fn ui_is_german() -> bool {
    imp::ui_is_german()
}

/// Localised type name as the shell shows it ("Textdokument", "PNG-Datei").
pub fn type_name(name: &str, is_dir: bool) -> Option<String> {
    imp::type_name(name, is_dir)
}

/// Frequent folders and recent files, in the order Windows keeps them.
pub fn quick_access() -> Vec<PathBuf> {
    imp::com_init();
    imp::enumerate(SHELL_QUICK)
}

pub fn show_properties(path: &Path) -> bool {
    imp::show_properties(path)
}

/// Also returns the window handle (0 when there is none).
pub fn style_title_bar(cc: &eframe::CreationContext<'_>) -> isize {
    imp::style_title_bar(cc)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{HWND, SIZE};
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    };
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
        DIB_RGB_COLORS, HBITMAP,
    };
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
    use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, ExtractIconExW, IEnumShellItems, IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName,
        SHGetFileInfoW, SHObjectProperties, SHFILEINFOW, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES,
        SHOP_FILEPATH, SIGDN_FILESYSPATH, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
    };

    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, HICON, ICON_BIG, WM_SETICON};

    /// Taskbar and Alt+Tab show the icon of the File Explorer; the title bar shows the folder.
    unsafe fn explorer_icon(hwnd: HWND) {
        let Some(dir) = std::env::var_os("SystemRoot") else { return };
        let exe = Path::new(&dir).join("explorer.exe");
        let mut icon = HICON::default();
        ExtractIconExW(&HSTRING::from(exe.as_os_str()), 0, Some(&mut icon), None, 1);
        if !icon.is_invalid() {
            // stays in use as long as the window exists
            SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon.0 as isize)));
        }
    }

    pub fn com_init() {
        // Harmless when COM is already running on this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    }

    pub fn ui_is_german() -> bool {
        const LANG_GERMAN: u16 = 0x07;
        unsafe { GetUserDefaultUILanguage() & 0x3ff == LANG_GERMAN }
    }

    pub fn load_image(source: &str, px: u32, thumb: bool) -> Option<ColorImage> {
        let flags = if thumb { SIIGBF_RESIZETOFIT } else { SIIGBF_ICONONLY };
        unsafe {
            let item: IShellItemImageFactory =
                SHCreateItemFromParsingName(&HSTRING::from(source), None).ok()?;
            let bmp = item.GetImage(SIZE { cx: px as i32, cy: px as i32 }, flags).ok()?;
            let img = bitmap_to_image(bmp);
            let _ = DeleteObject(bmp.into());
            img
        }
    }

    unsafe fn bitmap_to_image(bmp: HBITMAP) -> Option<ColorImage> {
        let mut info = BITMAP::default();
        let size = std::mem::size_of::<BITMAP>() as i32;
        if GetObjectW(bmp.into(), size, Some(&mut info as *mut _ as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines == 0 {
            return None;
        }
        let opaque = buf.chunks_exact(4).all(|p| p[3] == 0);
        for p in buf.chunks_exact_mut(4) {
            p.swap(0, 2); // BGRA -> RGBA
            if opaque {
                p[3] = 255;
            }
        }
        Some(ColorImage::from_rgba_premultiplied([w as usize, h as usize], &buf))
    }

    pub fn type_name(name: &str, is_dir: bool) -> Option<String> {
        let attr = if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
        let mut info = SHFILEINFOW::default();
        let ok = unsafe {
            SHGetFileInfoW(
                &HSTRING::from(name),
                attr,
                Some(&mut info),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
            )
        };
        let raw = info.szTypeName;
        let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
        (ok != 0 && len > 0).then(|| String::from_utf16_lossy(&raw[..len]))
    }

    pub fn enumerate(source: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        unsafe {
            let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(source), None) else {
                return out;
            };
            let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
                return out;
            };
            loop {
                let mut one: [Option<IShellItem>; 1] = [None];
                if items.Next(&mut one, None).is_err() {
                    break;
                }
                let Some(item) = one[0].take() else { break };
                if let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    if let Ok(s) = p.to_string() {
                        out.push(PathBuf::from(s));
                    }
                    CoTaskMemFree(Some(p.0 as *const _));
                }
            }
        }
        out
    }

    pub fn show_properties(path: &Path) -> bool {
        unsafe { SHObjectProperties(None, SHOP_FILEPATH, &HSTRING::from(path.as_os_str()), PCWSTR::null()).as_bool() }
    }

    pub fn style_title_bar(cc: &eframe::CreationContext<'_>) -> isize {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = cc.window_handle() else { return 0 };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return 0 };
        let hwnd = HWND(h.hwnd.get() as *mut _);
        let dark: i32 = 1;
        let caption: u32 = 0x0020_2020; // same colour as the command bar
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as *const _, 4);
            explorer_icon(hwnd);
        }
        h.hwnd.get()
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn com_init() {}
    pub fn ui_is_german() -> bool {
        std::env::var("LANG").is_ok_and(|l| l.starts_with("de"))
    }
    pub fn load_image(_source: &str, _px: u32, _thumb: bool) -> Option<ColorImage> {
        None
    }
    pub fn type_name(_name: &str, _is_dir: bool) -> Option<String> {
        None
    }
    pub fn enumerate(_source: &str) -> Vec<PathBuf> {
        Vec::new()
    }
    pub fn show_properties(_path: &Path) -> bool {
        false
    }
    pub fn style_title_bar(_cc: &eframe::CreationContext<'_>) -> isize {
        0
    }
}
