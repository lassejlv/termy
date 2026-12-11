//! GTK 3's message dialog, loaded at run time (`libgtk-3.so.0`, no link-time dependency) and
//! run on one thread of its own (`termy-gtk`), which GTK requires of every call. None when GTK
//! isn't there or can't reach a display, for the next way to ask.

use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};

use rune::{MessageButtonRole, MessageDialog, MessageKind};

const RTLD_NOW: c_int = 2;
/// `GTK_DIALOG_MODAL`.
const MODAL: c_int = 1;
/// `GTK_BUTTONS_NONE`.
const NO_BUTTONS: c_int = 0;

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

type Widget = *mut c_void;

/// The GTK calls a message dialog needs.
struct Gtk {
    init_check: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int,
    message_dialog_new:
        unsafe extern "C" fn(Widget, c_int, c_int, c_int, *const c_char, ...) -> Widget,
    format_secondary_text: unsafe extern "C" fn(Widget, *const c_char, ...),
    add_button: unsafe extern "C" fn(Widget, *const c_char, c_int) -> Widget,
    set_default_response: unsafe extern "C" fn(Widget, c_int),
    set_title: unsafe extern "C" fn(Widget, *const c_char),
    set_keep_above: unsafe extern "C" fn(Widget, c_int),
    run: unsafe extern "C" fn(Widget) -> c_int,
    destroy: unsafe extern "C" fn(Widget),
    style_context: unsafe extern "C" fn(Widget) -> *mut c_void,
    add_class: unsafe extern "C" fn(*mut c_void, *const c_char),
    events_pending: unsafe extern "C" fn() -> c_int,
    main_iteration: unsafe extern "C" fn() -> c_int,
}

/// The function `name` in `lib`, as `F` (a function pointer type of its signature).
///
/// # Safety
/// `F` must be a function pointer type matching the symbol's C signature.
unsafe fn sym<F: Copy>(lib: *mut c_void, name: &std::ffi::CStr) -> Option<F> {
    // SAFETY: a NUL-terminated name; the caller vouches for `F`.
    unsafe {
        let f = dlsym(lib, name.as_ptr());
        (!f.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, F>(&f))
    }
}

impl Gtk {
    fn load() -> Option<Gtk> {
        // SAFETY: dlopen and dlsym with NUL-terminated names; each symbol is cast to the
        // signature GTK 3 declares for it.
        unsafe {
            let lib = dlopen(c"libgtk-3.so.0".as_ptr(), RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            Some(Gtk {
                init_check: sym(lib, c"gtk_init_check")?,
                message_dialog_new: sym(lib, c"gtk_message_dialog_new")?,
                format_secondary_text: sym(lib, c"gtk_message_dialog_format_secondary_text")?,
                add_button: sym(lib, c"gtk_dialog_add_button")?,
                set_default_response: sym(lib, c"gtk_dialog_set_default_response")?,
                set_title: sym(lib, c"gtk_window_set_title")?,
                set_keep_above: sym(lib, c"gtk_window_set_keep_above")?,
                run: sym(lib, c"gtk_dialog_run")?,
                destroy: sym(lib, c"gtk_widget_destroy")?,
                style_context: sym(lib, c"gtk_widget_get_style_context")?,
                add_class: sym(lib, c"gtk_style_context_add_class")?,
                events_pending: sym(lib, c"gtk_events_pending")?,
                main_iteration: sym(lib, c"gtk_main_iteration")?,
            })
        }
    }
}

/// A dialog for the GTK thread, and where its answer goes.
type Job = (MessageDialog, Sender<Option<Option<usize>>>);

/// The GTK thread's queue, started with the first dialog.
static QUEUE: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();

fn text(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// Shows `dialog` on the GTK thread and waits for its answer (the clicked button, `None` when
/// closed); None when GTK can't show it.
pub fn show(dialog: &MessageDialog) -> Option<Option<usize>> {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return None;
    }
    let queue = QUEUE.get_or_init(|| {
        let (jobs, inbox) = channel::<Job>();
        let started = std::thread::Builder::new()
            .name("termy-gtk".into())
            .spawn(move || {
                let gtk = Gtk::load().filter(|gtk| {
                    // SAFETY: GTK's own init, on the only thread that calls GTK.
                    unsafe { (gtk.init_check)(std::ptr::null_mut(), std::ptr::null_mut()) != 0 }
                });
                for (dialog, reply) in inbox {
                    let _ = reply.send(gtk.as_ref().and_then(|gtk| run(gtk, &dialog)));
                }
            });
        if let Err(err) = started {
            eprintln!("termy: no GTK thread: {err}");
        }
        Mutex::new(jobs)
    });
    let (reply, answer) = channel();
    let sent = queue
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .send((dialog.clone(), reply));
    sent.ok()?;
    answer.recv().ok().flatten()
}

/// Runs `dialog` with GTK, on the GTK thread.
fn run(gtk: &Gtk, dialog: &MessageDialog) -> Option<Option<usize>> {
    let kind = match dialog.message_kind() {
        MessageKind::Info => 0,
        MessageKind::Warning => 1,
        MessageKind::Error => 3,
    };
    let message = text(dialog.message_text());
    let detail = text(dialog.detail_text().unwrap_or_default());
    let title = text(if dialog.title_text().is_empty() {
        "Termy"
    } else {
        dialog.title_text()
    });
    let buttons = dialog.effective_buttons();
    let percent_s = c"%s";
    // SAFETY: GTK calls on the GTK thread with live, NUL-terminated strings; the formats are
    // `%s` with one string each, so no text is read as a format.
    unsafe {
        let d = (gtk.message_dialog_new)(
            std::ptr::null_mut(),
            MODAL,
            kind,
            NO_BUTTONS,
            percent_s.as_ptr(),
            message.as_ptr(),
        );
        if d.is_null() {
            return None;
        }
        if !detail.as_bytes().is_empty() {
            (gtk.format_secondary_text)(d, percent_s.as_ptr(), detail.as_ptr());
        }
        (gtk.set_title)(d, title.as_ptr());
        (gtk.set_keep_above)(d, 1);
        for (i, button) in buttons.iter().enumerate() {
            let label = text(button.label());
            let widget = (gtk.add_button)(d, label.as_ptr(), i as c_int);
            if button.role() == MessageButtonRole::Destructive && !widget.is_null() {
                (gtk.add_class)((gtk.style_context)(widget), c"destructive-action".as_ptr());
            }
        }
        if let Some(default) = dialog.default_button_index() {
            (gtk.set_default_response)(d, default as c_int);
        }
        let response = (gtk.run)(d);
        (gtk.destroy)(d);
        while (gtk.events_pending)() != 0 {
            (gtk.main_iteration)();
        }
        Some(
            usize::try_from(response)
                .ok()
                .filter(|&i| i < buttons.len()),
        )
    }
}
