//! The crash log: a panic writes a report (message, place, backtrace, versions) to the log
//! folder before the process aborts, and the next launch offers to open it in a native dialog.

use std::backtrace::Backtrace;
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};

use rune::{MessageButton, MessageDialog, MessageKind};

use super::{Dirs, VERSION, unix_now};

/// The report's name, then its marker: the report the last launch's dialog already offered.
const REPORT: &str = "crash.log";
const SEEN: &str = "crash.seen";
/// A report past this size starts over, so a crash loop can't fill the disk.
const MAX: u64 = 1 << 20;

/// Writes a report for every panic before the default hook runs (and the release build
/// aborts).
pub fn install() {
    let Some(dirs) = Dirs::get() else {
        return;
    };
    let path = dirs.logs.join(REPORT);
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let report = report(info, &Backtrace::force_capture().to_string());
        if let Err(err) = append(&path, &report) {
            eprintln!("termy: could not write {}: {err}", path.display());
        }
        default(info);
    }));
}

/// What a panic leaves in the log: when, the versions, the thread, the message and its place,
/// and the backtrace.
pub fn report(info: &PanicHookInfo<'_>, backtrace: &str) -> String {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into());
    let place = info.location().map_or_else(String::new, |l| {
        format!(" at {}:{}:{}", l.file(), l.line(), l.column())
    });
    let thread = std::thread::current();
    format!(
        "--- termy {VERSION} crashed (unix time {})\n\
         os: {} {}\n\
         thread: {}\n\
         panic: {message}{place}\n\
         backtrace:\n{backtrace}\n",
        unix_now(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        thread.name().unwrap_or("unnamed"),
    )
}

fn append(path: &Path, report: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let fresh = std::fs::metadata(path).is_ok_and(|m| m.len() > MAX);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(!fresh)
        .write(true)
        .truncate(fresh)
        .open(path)?;
    file.write_all(report.as_bytes())
}

/// The report the last launches left that no dialog offered yet: written after the marker.
pub fn unseen(logs: &Path) -> Option<PathBuf> {
    let report = logs.join(REPORT);
    let written = std::fs::metadata(&report).and_then(|m| m.modified()).ok()?;
    let seen = std::fs::metadata(logs.join(SEEN)).and_then(|m| m.modified());
    match seen {
        Ok(seen) if seen >= written => None,
        _ => Some(report),
    }
}

/// Marks every report so far as offered.
pub fn mark_seen(logs: &Path) {
    let _ = super::write_atomic(&logs.join(SEEN), &unix_now().to_string());
}

/// At launch, when the last run crashed: a native dialog saying so, with a button that opens
/// the report.
pub fn offer_report() {
    let Some(logs) = Dirs::get().map(|d| d.logs) else {
        return;
    };
    let Some(report) = unseen(&logs) else {
        return;
    };
    mark_seen(&logs);
    let dialog = MessageDialog::new("Termy quit unexpectedly")
        .kind(MessageKind::Warning)
        .detail(format!(
            "A crash report was saved to {}. Including it in a bug report helps fix the problem.",
            report.display()
        ))
        .button(MessageButton::default_action("Open report"))
        .button(MessageButton::cancel("Close"));
    let answer = crate::dialog::show(&dialog, None);
    if answer == Some(0)
        && let Err(err) = rune::open_path(&report)
    {
        eprintln!("termy: could not open {}: {err}", report.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_offered_once() {
        let dir = std::env::temp_dir().join(format!("termy-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(unseen(&dir), None, "no report yet");
        append(&dir.join(REPORT), "--- termy crashed\n").unwrap();
        assert_eq!(unseen(&dir), Some(dir.join(REPORT)));
        mark_seen(&dir);
        assert_eq!(unseen(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_panic_reports_its_message_place_versions_and_backtrace() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let out = seen.clone();
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            *out.lock().unwrap() = report(info, "0: main");
        }));
        let _ = std::panic::catch_unwind(|| panic!("the grid is gone"));
        std::panic::set_hook(default);
        let report = seen.lock().unwrap().clone();
        assert!(
            report.starts_with(&format!("--- termy {VERSION} crashed")),
            "{report}"
        );
        assert!(
            report.contains("panic: the grid is gone at crates/app/src/platform/crash.rs:"),
            "{report}"
        );
        assert!(report.contains(std::env::consts::OS), "{report}");
        assert!(report.ends_with("backtrace:\n0: main\n"), "{report}");
    }
}
