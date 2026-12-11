//! `set_default_terminal`: making Termy the terminal the system opens.
//!
//! - macOS: Launch Services' Shell role for Unix executables and shell scripts (what
//!   double-clicking a script opens) and the `termy` URL scheme, for the installed Termy.app
//!   (whose Info.plist declares them).
//! - Linux: Termy first in `xdg-terminals.list` (the xdg-terminal-exec spec, which GNOME,
//!   KDE and the default-terminal launchers read), its desktop entry installed for the user
//!   when no package installed one, and the `termy` URL scheme's handler (`xdg-mime`).
//!   Debian's `x-terminal-emulator` is a system alternative only root can change; the dialog
//!   gives the command.
//! - Windows: its default terminal setting lists only console hosts registered by an
//!   installer (`DelegationTerminal`), which Termy isn't; the dialog says so.

use rune::{MessageButton, MessageDialog};

/// Makes Termy the default terminal and says how it went in a native dialog.
pub fn set_with_dialog() {
    let (title, detail) = match set() {
        Ok(detail) => ("Termy is the default terminal", detail),
        Err(err) => ("Termy couldn't become the default terminal", err),
    };
    MessageDialog::info(title)
        .detail(detail)
        .button(MessageButton::default_action("OK"))
        .show();
}

#[cfg(target_os = "macos")]
fn set() -> Result<String, String> {
    mac::set()
}

#[cfg(target_os = "windows")]
fn set() -> Result<String, String> {
    Err(
        "Windows lets only terminals installed as console hosts be the default \
         (Settings > System > For developers > Terminal). Termy can't be one yet; open it \
         from the Start menu or pin it to the taskbar instead."
            .into(),
    )
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn set() -> Result<String, String> {
    linux::set()
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
mod linux {
    use std::path::{Path, PathBuf};

    /// Termy's desktop entry (shipped by the Linux packages).
    pub const DESKTOP_ENTRY: &str =
        include_str!("../../assets/linux/com.lassevestergaard.termy.desktop");

    /// `list` (an `xdg-terminals.list`) with `entry` first and nowhere else.
    pub fn prefer(list: &str, entry: &str) -> String {
        let mut out = format!("{entry}\n");
        for line in list.lines() {
            let id = line.trim().trim_start_matches(['+', '-']);
            if id != entry && !line.trim().is_empty() {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }

    /// The desktop entry with `Exec` lines running `exe`.
    pub fn entry_for(exe: &Path) -> String {
        let exe = exe.to_string_lossy();
        let quoted = if exe.contains([' ', '"', '\\']) {
            format!("\"{}\"", exe.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            exe.into_owned()
        };
        DESKTOP_ENTRY
            .lines()
            .map(|l| match l.strip_prefix("Exec=termy") {
                Some(rest) => format!("Exec={quoted}{rest}\n"),
                None => format!("{l}\n"),
            })
            .collect()
    }

    /// Where desktop entries live: the user's data folder first, then the system's.
    pub fn data_dirs(var: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
        let home = var("HOME").map(PathBuf::from);
        let mut dirs = vec![match var("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => home.unwrap_or_default().join(".local/share"),
        }];
        let system = var("XDG_DATA_DIRS").filter(|d| !d.is_empty());
        let system = system.as_deref().unwrap_or("/usr/local/share:/usr/share");
        dirs.extend(
            system
                .split(':')
                .filter(|d| !d.is_empty())
                .map(PathBuf::from),
        );
        dirs
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn set() -> Result<String, String> {
        use crate::platform::APP_ID;
        use std::process::Command;

        let var = |name: &str| std::env::var(name).ok();
        let file = format!("{APP_ID}.desktop");
        let dirs = data_dirs(var);
        let installed = dirs
            .iter()
            .any(|d| d.join("applications").join(&file).is_file());
        let mut notes = Vec::new();
        if !installed {
            let exe = std::env::current_exe().map_err(|e| format!("where is Termy? {e}"))?;
            let path = dirs[0].join("applications").join(&file);
            crate::platform::write_atomic(&path, &entry_for(&exe))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            notes.push(format!("Installed {} for you.", path.display()));
        }
        let config = match var("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => PathBuf::from(var("HOME").ok_or("HOME is not set")?).join(".config"),
        };
        let list = config.join("xdg-terminals.list");
        let old = std::fs::read_to_string(&list).unwrap_or_default();
        crate::platform::write_atomic(&list, &prefer(&old, &file))
            .map_err(|e| format!("{}: {e}", list.display()))?;
        notes.push(format!("Termy is first in {}.", list.display()));
        let mime = Command::new("xdg-mime")
            .args(["default", &file, "x-scheme-handler/termy"])
            .status();
        if mime.is_ok_and(|s| s.success()) {
            notes.push("termy:// links open in Termy.".into());
        }
        if std::path::Path::new("/etc/alternatives/x-terminal-emulator").exists()
            && let Ok(exe) = std::env::current_exe()
        {
            let exe = exe.display();
            notes.push(format!(
                "Programs that start x-terminal-emulator follow a system setting: sudo update-alternatives --install /usr/bin/x-terminal-emulator x-terminal-emulator {exe} 50 && sudo update-alternatives --set x-terminal-emulator {exe}"
            ));
        }
        Ok(notes.join("\n\n"))
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void};

    use crate::platform::APP_ID;

    type CFStringRef = *const c_void;
    const UTF8: u32 = 0x0800_0100;
    /// `kLSRolesShell`.
    const SHELL: u32 = 0x0000_0008;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            len: isize,
            encoding: u32,
            external: u8,
        ) -> CFStringRef;
        fn CFStringGetCString(s: CFStringRef, buf: *mut c_char, len: isize, encoding: u32) -> u8;
        fn CFRelease(cf: *const c_void);
        fn CFBundleGetMainBundle() -> *const c_void;
        fn CFBundleGetIdentifier(bundle: *const c_void) -> CFStringRef;
    }

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSSetDefaultRoleHandlerForContentType(
            kind: CFStringRef,
            role: u32,
            bundle: CFStringRef,
        ) -> i32;
        fn LSSetDefaultHandlerForURLScheme(scheme: CFStringRef, bundle: CFStringRef) -> i32;
    }

    /// An owned CFString.
    struct CfString(CFStringRef);

    impl CfString {
        fn new(s: &str) -> CfString {
            // SAFETY: the bytes are valid UTF-8 for the call; the result is owned (Create rule).
            CfString(unsafe {
                CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0)
            })
        }
    }

    impl Drop for CfString {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: owned since creation.
                unsafe { CFRelease(self.0) }
            }
        }
    }

    fn bundle_id() -> Option<String> {
        // SAFETY: Get-rule references owned by the bundle; the buffer is large enough.
        unsafe {
            let bundle = CFBundleGetMainBundle();
            if bundle.is_null() {
                return None;
            }
            let id = CFBundleGetIdentifier(bundle);
            if id.is_null() {
                return None;
            }
            let mut buf = [0 as c_char; 256];
            if CFStringGetCString(id, buf.as_mut_ptr(), buf.len() as isize, UTF8) == 0 {
                return None;
            }
            Some(
                std::ffi::CStr::from_ptr(buf.as_ptr())
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    pub fn set() -> Result<String, String> {
        if bundle_id().as_deref() != Some(APP_ID) {
            return Err("Open the installed Termy.app to make it the default terminal.".into());
        }
        let id = CfString::new(APP_ID);
        for kind in ["public.unix-executable", "com.apple.terminal.shell-script"] {
            let kind = CfString::new(kind);
            // SAFETY: both strings live through the call.
            let status = unsafe { LSSetDefaultRoleHandlerForContentType(kind.0, SHELL, id.0) };
            if status != 0 {
                return Err(format!("macOS refused the change (error {status})."));
            }
        }
        let scheme = CfString::new("termy");
        // SAFETY: both strings live through the call.
        let status = unsafe { LSSetDefaultHandlerForURLScheme(scheme.0, id.0) };
        if status != 0 {
            return Err(format!(
                "macOS refused the termy:// link handler (error {status})."
            ));
        }
        Ok("Scripts you open and termy:// links now open in Termy.".into())
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::linux::{data_dirs, entry_for, prefer};

    #[test]
    fn termy_goes_first_in_the_terminal_list_once() {
        let id = "com.lassevestergaard.termy.desktop";
        assert_eq!(prefer("", id), format!("{id}\n"));
        assert_eq!(
            prefer(
                &format!("# mine\nkitty.desktop\n\n+{id}\nfoot.desktop\n"),
                id
            ),
            format!("{id}\n# mine\nkitty.desktop\nfoot.desktop\n")
        );
    }

    #[test]
    fn the_desktop_entry_runs_this_binary() {
        let entry = entry_for(Path::new("/opt/termy/bin/termy"));
        assert!(
            entry.contains("\nExec=/opt/termy/bin/termy %F\n"),
            "{entry}"
        );
        assert!(
            entry.contains(
                "[Desktop Action new-window]\nName=New window\nExec=/opt/termy/bin/termy\n"
            )
        );
        assert!(entry.contains("x-scheme-handler/termy"));
        assert!(entry.contains("X-TerminalArgExec=-e"));
        let spaced = entry_for(Path::new("/home/a/my apps/termy"));
        assert!(
            spaced.contains("Exec=\"/home/a/my apps/termy\" %F"),
            "{spaced}"
        );
    }

    #[test]
    fn entries_are_looked_for_in_the_user_then_system_folders() {
        let env = |name: &str| match name {
            "HOME" => Some("/home/a".to_owned()),
            "XDG_DATA_DIRS" => Some("/usr/share:/var/lib/flatpak/exports/share".to_owned()),
            _ => None,
        };
        assert_eq!(
            data_dirs(env),
            [
                PathBuf::from("/home/a/.local/share"),
                PathBuf::from("/usr/share"),
                PathBuf::from("/var/lib/flatpak/exports/share")
            ]
        );
    }
}
