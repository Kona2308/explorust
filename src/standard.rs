//! Makes Explorust the program that opens folders, drives and Win+E, and undoes it again.
//! Only the settings of the current user are changed; those of Windows itself stay as they are.

use std::path::{Path, PathBuf};

/// The folder in the command line. Windows passes a drive as `"C:\"`, which arrives as `C:"`.
pub fn folder_arg(arg: PathBuf) -> Option<PathBuf> {
    let text = arg.to_string_lossy();
    let path = match text.strip_suffix('"') {
        Some(cut) => PathBuf::from(format!("{cut}\\")),
        None => arg,
    };
    path.is_dir().then(|| std::path::absolute(&path).unwrap_or(path))
}

/// Does this .exe open the folders at the moment?
pub fn active() -> bool {
    std::env::current_exe().is_ok_and(|exe| imp::active(imp::CLASSES, &exe))
}

pub fn set(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    imp::set(imp::CLASSES, &exe, on)?;
    imp::tell_windows();
    Ok(())
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::lang::tr;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

    pub const CLASSES: &str = "Software\\Classes";
    /// Folders and drives; special places such as the Recycle Bin stay with the File Explorer.
    const KINDS: [&str; 2] = ["Directory\\shell", "Drive\\shell"];
    /// Win+E
    const WIN_E: &str = "CLSID\\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\\shell\\opennewwindow";
    /// marks the entries that are ours
    const MARK: PCWSTR = w!("Explorust");
    const DEFAULT: PCWSTR = PCWSTR::null();

    fn read(key: &str, name: PCWSTR) -> Option<String> {
        let key = HSTRING::from(key);
        let mut size = 0u32;
        unsafe {
            let ask = |data, size: &mut u32| RegGetValueW(HKEY_CURRENT_USER, &key, name, RRF_RT_REG_SZ, None, data, Some(size));
            if ask(None, &mut size) != ERROR_SUCCESS {
                return None;
            }
            let mut text = vec![0u16; size as usize / 2 + 1];
            size = text.len() as u32 * 2;
            if ask(Some(text.as_mut_ptr() as *mut _), &mut size) != ERROR_SUCCESS {
                return None;
            }
            let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
            Some(String::from_utf16_lossy(&text[..len]))
        }
    }

    fn check(result: WIN32_ERROR) -> Result<(), String> {
        if result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        Err(windows::core::Error::from(result.to_hresult()).message())
    }

    fn write(key: &str, name: PCWSTR, text: &str) -> Result<(), String> {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let size = wide.len() as u32 * 2;
        let data = Some(wide.as_ptr() as *const _);
        check(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), name, REG_SZ.0, data, size) })
    }

    /// The keys with the program to start, and what is started
    fn commands(root: &str, exe: &Path) -> [(String, String); 3] {
        let exe = exe.display();
        let [folder, drive] = KINDS.map(|k| (format!("{root}\\{k}\\open"), format!("\"{exe}\" \"%1\"")));
        [folder, drive, (format!("{root}\\{WIN_E}"), format!("\"{exe}\""))]
    }

    pub fn active(root: &str, exe: &Path) -> bool {
        commands(root, exe).iter().all(|(key, cmd)| {
            read(&format!("{key}\\command"), DEFAULT).is_some_and(|c| c.eq_ignore_ascii_case(cmd))
        })
    }

    pub fn set(root: &str, exe: &Path, on: bool) -> Result<(), String> {
        if !on {
            return remove(root);
        }
        // never overwrite what another file manager has set up
        let foreign = commands(root, exe).iter().any(|(key, _)| {
            let key = format!("{key}\\command");
            read(&key, MARK).is_none() && (read(&key, DEFAULT).is_some() || read(&key, w!("DelegateExecute")).is_some())
        }) || KINDS.iter().any(|k| {
            read(&format!("{root}\\{k}"), DEFAULT).is_some_and(|verb| !verb.is_empty() && verb != "open")
        });
        if foreign {
            return Err(tr(
                "Another program already opens your folders. Turn that off there first.",
                "Ein anderes Programm öffnet bereits deine Ordner. Schalte das zuerst dort aus.",
            )
            .to_string());
        }
        let result = add(root, exe);
        if result.is_err() {
            let _ = remove(root);
        }
        result
    }

    fn add(root: &str, exe: &Path) -> Result<(), String> {
        for (key, cmd) in commands(root, exe) {
            let key = format!("{key}\\command");
            write(&key, MARK, "1")?;
            // empty: hides the entry of Windows, which would win otherwise
            write(&key, w!("DelegateExecute"), "")?;
            write(&key, DEFAULT, &cmd)?;
        }
        KINDS.iter().try_for_each(|k| write(&format!("{root}\\{k}"), DEFAULT, "open"))
    }

    fn remove(root: &str) -> Result<(), String> {
        let mut result = Ok(());
        for (i, (key, _)) in commands(root, Path::new("")).iter().enumerate() {
            if read(&format!("{key}\\command"), MARK).is_none() {
                continue;
            }
            // first the default action, so that it never points to nothing
            if let Some(kind) = KINDS.get(i) {
                let shell = HSTRING::from(format!("{root}\\{kind}"));
                result = result.and(check(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &shell, DEFAULT) }));
            }
            result = result.and(check(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key.as_str())) }));
        }
        result
    }

    pub fn tell_windows() {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn on_and_off_leaves_nothing_behind() {
            let base = format!("Software\\ExplorustTest-{}", std::process::id());
            let root = format!("{base}\\Classes");
            let (one, two) = (Path::new("C:\\My Apps\\explorust.exe"), Path::new("D:\\explorust.exe"));
            let win_e = format!("{root}\\{WIN_E}\\command");
            assert!(!active(&root, one));
            set(&root, one, true).unwrap();
            assert!(active(&root, one) && !active(&root, two));
            assert_eq!(read(&format!("{root}\\Drive\\shell"), DEFAULT).as_deref(), Some("open"));
            assert_eq!(
                read(&format!("{root}\\Directory\\shell\\open\\command"), DEFAULT).as_deref(),
                Some("\"C:\\My Apps\\explorust.exe\" \"%1\"")
            );
            assert_eq!(read(&win_e, w!("DelegateExecute")).as_deref(), Some(""));
            // a copy in another place takes over, and may turn it off
            set(&root, two, true).unwrap();
            assert!(active(&root, two));
            set(&root, one, false).unwrap();
            assert!(!active(&root, two));
            assert_eq!(read(&format!("{root}\\Directory\\shell"), DEFAULT), None);
            assert_eq!(read(&win_e, DEFAULT), None);
            // entries of other programs stay
            write(&win_e, DEFAULT, "other.exe").unwrap();
            assert!(set(&root, one, true).is_err());
            set(&root, one, false).unwrap();
            assert_eq!(read(&win_e, DEFAULT).as_deref(), Some("other.exe"));
            check(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(base.as_str())) }).unwrap();
        }

        #[test]
        fn drive_from_the_command_line() {
            assert_eq!(folder_arg("C:\"".into()), Some("C:\\".into()));
            assert_eq!(folder_arg("C:\\Windows".into()), Some("C:\\Windows".into()));
            assert_eq!(folder_arg("C:\\no such folder".into()), None);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub const CLASSES: &str = "";
    pub fn active(_root: &str, _exe: &Path) -> bool {
        false
    }
    pub fn set(_root: &str, _exe: &Path, _on: bool) -> Result<(), String> {
        Err("Windows only".into())
    }
    pub fn tell_windows() {}
}
