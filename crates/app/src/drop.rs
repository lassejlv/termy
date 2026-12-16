//! Files and folders dropped on the window: their paths typed into the pane under the drop,
//! quoted for the shell and separated by spaces, as a paste (bracketed when the application
//! asked for it), so dropping a file after `cd ` or `vim ` completes the command.

use std::path::PathBuf;

use rune::{El, Tx, el};
use termy_engine::encode_paste;

use crate::app::Term;

/// `path` as one shell word. POSIX shells: as written when it holds only characters no shell
/// treats specially, else in single quotes (a quote inside as `'\\''`). Windows (cmd and
/// PowerShell): in double quotes when it holds a space or a character either would read.
pub fn quote(path: &str, windows: bool) -> String {
    if windows {
        let special = |c: char| c.is_whitespace() || "&()[]{}^=;!'+,`~%$#@|<>".contains(c);
        return if path.is_empty() || path.contains(special) {
            format!("\"{path}\"")
        } else {
            path.to_owned()
        };
    }
    let plain = |(i, b): (usize, u8)| {
        b >= 0x80
            || b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'_' | b'-' | b'.' | b'/' | b',' | b':' | b'@' | b'%' | b'+'
            )
            || (b == b'=' && i > 0)
    };
    if !path.is_empty() && path.bytes().enumerate().all(plain) {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// What a drop of `paths` types: each quoted, a space after each.
pub fn typed(paths: &[PathBuf], windows: bool) -> String {
    let mut text = String::new();
    for path in paths {
        text.push_str(&quote(&path.to_string_lossy(), windows));
        text.push(' ');
    }
    text
}

impl Term {
    /// Types `paths` into the pane at `(x, y)` in the window, which takes the keyboard.
    pub fn dropped(&mut self, paths: &[PathBuf], (x, y): (f32, f32), tx: &mut Tx) {
        tx.instant();
        if self.remote.is_some() {
            return;
        }
        let y = y - self.area_top;
        let tab = self.tab();
        let pane = tab
            .visible()
            .find(|p| {
                let [px, py, w, h] = p.rect;
                (px..px + w).contains(&x) && (py..py + h).contains(&y)
            })
            .map_or(tab.focus, |p| p.id);
        self.set_focus(pane);
        let text = typed(paths, cfg!(windows));
        self.on_pane(pane, |s| {
            s.touch(tx);
            s.type_with(|modes, out| encode_paste(&text, modes, out));
        });
    }
}

/// A drop target over the whole window; it takes no pointer events.
pub fn target() -> El {
    el().key("drop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_drop_files(|s: &mut Term, paths: &[PathBuf], tx: &mut Tx| {
            let at = tx.drop_point().map_or((0.0, 0.0), |p| (p.x, p.y));
            s.dropped(paths, at, tx);
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_paths_are_quoted_only_when_needed() {
        assert_eq!(quote("/usr/local/bin", false), "/usr/local/bin");
        assert_eq!(quote("/tmp/a b", false), "'/tmp/a b'");
        assert_eq!(quote("/tmp/it's", false), "'/tmp/it'\\''s'");
        assert_eq!(quote("/tmp/$HOME;rm", false), "'/tmp/$HOME;rm'");
        assert_eq!(quote("/tmp/*.rs", false), "'/tmp/*.rs'");
        assert_eq!(quote("~/x", false), "'~/x'", "no tilde expansion");
        assert_eq!(quote("=ls", false), "'=ls'", "no zsh = expansion");
        assert_eq!(quote("/a=b", false), "/a=b");
        assert_eq!(quote("/home/søren/æble", false), "/home/søren/æble");
        assert_eq!(quote("/tmp/new\nline", false), "'/tmp/new\nline'");
        assert_eq!(quote("", false), "''");
    }

    #[test]
    fn windows_paths_are_double_quoted_when_needed() {
        assert_eq!(quote(r"C:\Users\a\file.txt", true), r"C:\Users\a\file.txt");
        assert_eq!(
            quote(r"C:\Program Files\x", true),
            r#""C:\Program Files\x""#
        );
        assert_eq!(quote(r"C:\a&b", true), r#""C:\a&b""#);
    }

    #[test]
    fn several_paths_are_typed_with_spaces() {
        let paths = [PathBuf::from("/a b"), PathBuf::from("/c")];
        assert_eq!(typed(&paths, false), "'/a b' /c ");
    }
}
