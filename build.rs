//! Gives the .exe its name and the icon of the File Explorer of the PC it is built on.
//! The icon belongs to Microsoft, so it is not part of this repository, and automatic
//! builds on GitHub leave it out. A failure here only means that the .exe has no icon.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CI");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        let mut res = winresource::WindowsResource::new();
        res.set("ProductName", "Explorust").set("FileDescription", "Explorust");
        if std::env::var_os("CI").is_none() {
            let ico = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("explorer.ico");
            match explorer::icon().map(|bytes| std::fs::write(&ico, bytes)) {
                Some(Ok(())) => {
                    res.set_icon(&ico.to_string_lossy());
                }
                _ => println!("cargo:warning=The icon of the File Explorer was not found."),
            }
        }
        if let Err(e) = res.compile() {
            println!("cargo:warning=No icon and version information: {e}");
        }
    }
}

#[cfg(windows)]
mod explorer {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    type Ptr = *mut c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: Ptr, flags: u32) -> Ptr;
        fn EnumResourceNamesW(module: Ptr, kind: usize, found: extern "system" fn(Ptr, usize, usize, Ptr) -> i32, arg: Ptr) -> i32;
        fn FindResourceW(module: Ptr, name: usize, kind: usize) -> Ptr;
        fn LoadResource(module: Ptr, info: Ptr) -> Ptr;
        fn LockResource(data: Ptr) -> *const u8;
        fn SizeofResource(module: Ptr, info: Ptr) -> u32;
    }
    const RT_ICON: usize = 3;
    const RT_GROUP_ICON: usize = 14;
    /// as data file and image resource: nothing in it is executed
    const AS_DATA: u32 = 0x2 | 0x20;

    unsafe fn resource(module: Ptr, name: usize, kind: usize) -> Option<Vec<u8>> {
        let info = FindResourceW(module, name, kind);
        if info.is_null() {
            return None;
        }
        let data = LockResource(LoadResource(module, info));
        (!data.is_null()).then(|| std::slice::from_raw_parts(data, SizeofResource(module, info) as usize).to_vec())
    }

    /// The first icon group is the one that Windows shows for the program.
    extern "system" fn first(module: Ptr, kind: usize, name: usize, out: Ptr) -> i32 {
        unsafe { *(out as *mut Vec<u8>) = resource(module, name, kind).unwrap_or_default() };
        0
    }

    /// The icon in all its sizes, as the content of an .ico file
    pub fn icon() -> Option<Vec<u8>> {
        let path = std::path::Path::new(&std::env::var_os("SystemRoot")?).join("explorer.exe");
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let module = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), AS_DATA);
            if module.is_null() {
                return None;
            }
            let mut group: Vec<u8> = Vec::new();
            EnumResourceNamesW(module, RT_GROUP_ICON, first, &mut group as *mut Vec<u8> as Ptr);
            // the list in the program names a resource where the file has a position
            let count = u16::from_le_bytes([*group.get(4)?, *group.get(5)?]) as usize;
            let mut head = group[..6].to_vec();
            let mut images = Vec::new();
            for entry in group[6..].chunks_exact(14).take(count) {
                let image = resource(module, u16::from_le_bytes([entry[12], entry[13]]) as usize, RT_ICON)?;
                head.extend_from_slice(&entry[..8]);
                head.extend_from_slice(&(image.len() as u32).to_le_bytes());
                head.extend_from_slice(&((6 + 16 * count + images.len()) as u32).to_le_bytes());
                images.extend(image);
            }
            (count > 0).then(|| [head, images].concat())
        }
    }
}
