use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use rune::{App, MenuItem, MessageButton, MessageDialog, Tx};

use crate::app::Term;

const PATH_COMMAND: &str = r#"export PATH="$HOME/.local/bin:$PATH""#;

pub(crate) fn menu(app: App<Term>) -> App<Term> {
    if cfg!(target_os = "macos") || (rune::is_headless() && crate::chrome::mac()) {
        items()
            .into_iter()
            .fold(app.standard_menus(), App::menu_item)
    } else {
        app
    }
}

/// Termy's own items in the macOS menu bar.
pub(crate) fn items() -> Vec<MenuItem<Term>> {
    vec![
        MenuItem::new("New Window", Term::new_window_from_menu)
            .menu("Shell")
            .key_equivalent("cmd+n".parse().expect("a valid shortcut"))
            .keys_first(),
        MenuItem::separator().menu("Window").after("performClose:"),
        MenuItem::new("Install Termy CLI…", install)
            .menu("Window")
            .after("performClose:"),
    ]
}

fn install(term: &mut Term, _: &mut Tx) {
    let dialog = match install_current() {
        Ok(status) => {
            let title = match status {
                Install::Created => "Termy CLI installed",
                Install::AlreadyInstalled => "Termy CLI already installed",
            };
            MessageDialog::info(title)
                .detail(format!(
                    "Try ~/.local/bin/termy ctl ls.\n\n\
                     If your shell can’t find termy or finds a different executable, run this \
                     and add it to your shell profile (~/.zshrc for zsh):\n\n{PATH_COMMAND}"
                ))
                .button(MessageButton::default_action("Done"))
                .button(MessageButton::new("Copy PATH Command"))
        }
        Err(reason) => MessageDialog::error("Couldn’t install the Termy CLI").detail(reason),
    };
    term.ask(dialog, None, |_, choice, tx| {
        if choice == Some(1) {
            tx.copy(PATH_COMMAND);
        }
    });
}

#[derive(Debug, PartialEq)]
enum Install {
    Created,
    AlreadyInstalled,
}

fn install_current() -> Result<Install, String> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute() && home.is_dir())
        .ok_or("Set HOME to your home folder, then reopen Termy and try again.")?;
    let exe =
        env::current_exe().map_err(|err| format!("Couldn’t locate the running app: {err}"))?;
    link(&exe, &home)
}

fn link(exe: &Path, home: &Path) -> Result<Install, String> {
    let exe = exe
        .canonicalize()
        .map_err(|err| format!("Couldn’t find Termy: {err}. Reopen the app and try again."))?;
    let disk_image = exe.ancestors().any(|dir| {
        dir.parent() == Some(Path::new("/Volumes")) && dir.join("Applications").is_symlink()
    });
    if disk_image || exe.iter().any(|part| part == "AppTranslocation") {
        return Err(
            "Move Termy to Applications, then open it there and try again. \
             A link to this temporary copy won’t last."
                .into(),
        );
    }
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).map_err(|err| {
        format!(
            "Couldn’t create ~/.local/bin: {err}. \
             Check that ~/.local and ~/.local/bin are writable folders."
        )
    })?;
    let cli = bin.join("termy");
    match symlink(&exe, &cli) {
        Ok(()) => Ok(Install::Created),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            if cli.canonicalize().is_ok_and(|target| target == exe) {
                Ok(Install::AlreadyInstalled)
            } else {
                Err(
                    "~/.local/bin/termy already exists. Nothing was replaced. Check it with \
                     ls -l ~/.local/bin/termy and move it aside before trying again."
                        .into(),
                )
            }
        }
        Err(err) => Err(format!(
            "Couldn’t create ~/.local/bin/termy: {err}. \
             Check that you can write to ~/.local/bin and try again."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let home = env::temp_dir().join(format!("termy cli {name}-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        home
    }

    #[test]
    fn links_the_running_copy_once_even_with_spaces_in_both_paths() {
        let home = home("installed");
        let exe = home.join("Test Apps/Termy.app/Contents/MacOS/termy");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::copy("/bin/sh", &exe).unwrap();
        let cli = home.join(".local/bin/termy");

        assert_eq!(link(&exe, &home), Ok(Install::Created));
        assert_eq!(fs::read_link(&cli).unwrap(), exe.canonicalize().unwrap());
        assert_eq!(link(&cli, &home), Ok(Install::AlreadyInstalled));
        assert_eq!(fs::read_link(&cli).unwrap(), exe.canonicalize().unwrap());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn preserves_other_commands_and_broken_links() {
        let home = home("conflict");
        let cli = home.join(".local/bin/termy");
        fs::create_dir_all(cli.parent().unwrap()).unwrap();
        let exe = Path::new("/bin/sh");
        fs::write(&cli, "another program").unwrap();
        assert!(link(exe, &home).is_err());
        assert_eq!(fs::read_to_string(&cli).unwrap(), "another program");
        fs::remove_file(&cli).unwrap();
        symlink("other", &cli).unwrap();
        assert!(link(exe, &home).is_err());
        assert_eq!(fs::read_link(&cli).unwrap(), Path::new("other"));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_translocated_app_does_not_leave_a_temporary_link() {
        let home = home("move");
        let exe = home.join("AppTranslocation/id/d/Termy.app/Contents/MacOS/termy");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::copy("/bin/sh", &exe).unwrap();
        assert!(link(&exe, &home).unwrap_err().contains("Applications"));
        assert!(!home.join(".local").exists());
        fs::remove_dir_all(home).unwrap();
    }
}
