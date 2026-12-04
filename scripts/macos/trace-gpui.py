import json
from pathlib import Path
import shutil
import sys


TRACE = r'''
macro_rules! startup_trace {
    ($($arg:tt)*) => {{
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| {
            use std::io::Write;
            if let Some(path) = std::env::var_os("TERMY_STARTUP_TRACE_FILE")
                && let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path)
            {
                let _ = file.write_all(format!("gpui {}\n", format_args!($($arg)*)).as_bytes());
            }
        });
    }};
}

'''


def overlay(name, path, markers):
    (source,) = Path(sys.argv[1]).glob(f"*/{name}-0.3.7")
    dest = Path(sys.argv[2]).resolve() / source.name
    shutil.copytree(source, dest)
    code = (dest / path).read_text()
    for before, after in markers:
        if code.count(before) != 1:
            raise SystemExit(f"{source.name}/{path}: expected one match for {before!r}")
        code = code.replace(before, after, 1)
    (dest / path).write_text(TRACE + code)
    print(f"Prepared {dest.name}/{path} ({len(markers)} trace points)", flush=True)
    return str(dest)


macos = overlay("gpui-pre-macos", "src/window.rs", [
    (
        "            let native_window = native_window.initWithContentRect",
        '            startup_trace!("appkit_init_begin rect={:?}", trace_rect(window_rect));\n'
        "            let native_window = native_window.initWithContentRect",
    ),
    (
        "            assert!(!native_window.is_null());",
        '            assert!(!native_window.is_null());\n'
        '            startup_trace!("appkit_init_done frame={:?}", trace_rect(NSWindow::frame(native_window)));',
    ),
    (
        "            let state = Arc::new(Mutex::new(MacWindowState {",
        '            startup_trace!("renderer_init_begin");\n'
        "            let state = Arc::new(Mutex::new(MacWindowState {",
    ),
    (
        "            native_view.setWantsLayer(YES);",
        '            startup_trace!("renderer_init_done wants_layer_begin");\n'
        "            native_view.setWantsLayer(YES);\n"
        '            startup_trace!("wants_layer_done");',
    ),
    (
        "            if focus && show {\n",
        '            startup_trace!("appkit_order_begin focus={focus} show={show}");\n'
        "            if focus && show {\n",
    ),
    (
        "            NSWindow::setFrameTopLeftPoint_(native_window, window_rect.origin);",
        '            startup_trace!("appkit_order_done frame={:?}", trace_rect(NSWindow::frame(native_window)));\n'
        "            NSWindow::setFrameTopLeftPoint_(native_window, window_rect.origin);\n"
        '            startup_trace!("appkit_position_done frame={:?}", trace_rect(NSWindow::frame(native_window)));',
    ),
    (
        "                .contains(NSWindowOcclusionState::NSWindowOcclusionStateVisible)\n"
        "            {\n                return;\n            }\n        }\n        let Some(display_id)",
        "                .contains(NSWindowOcclusionState::NSWindowOcclusionStateVisible)\n"
        '            {\n                startup_trace!("display_link_skipped_occluded");\n'
        "                return;\n            }\n        }\n        let Some(display_id)",
    ),
    (
        "            // AppKit can temporarily report no screen while displays are being reconfigured.",
        '            startup_trace!("display_link_skipped_no_screen");\n'
        "            // AppKit can temporarily report no screen while displays are being reconfigured.",
    ),
    (
        "        let data = self.native_view.as_ptr() as *mut c_void;\n"
        "        self.frame_source",
        '        startup_trace!("display_link_start display={display_id}");\n'
        "        let data = self.native_view.as_ptr() as *mut c_void;\n"
        "        self.frame_source",
    ),
    (
        'extern "C" fn display_layer(this: &Object, _: Sel, _: id) {',
        'extern "C" fn display_layer(this: &Object, _: Sel, _: id) {\n'
        '    startup_trace!("appkit_display_layer");',
    ),
    (
        'extern "C" fn step(view: *mut c_void) {',
        'fn trace_rect(rect: NSRect) -> (f64, f64, f64, f64) {\n'
        '    (rect.origin.x, rect.origin.y, rect.size.width, rect.size.height)\n}\n\n'
        'extern "C" fn step(view: *mut c_void) {\n    startup_trace!("display_link_tick");',
    ),
])

apple = overlay("gpui-pre-apple", "src/metal_renderer.rs", [
    (
        "        let drawable = if let Some(drawable) = layer.next_drawable() {",
        '        startup_trace!("metal_next_drawable_begin size={viewport_size:?}");\n'
        "        let drawable = if let Some(drawable) = layer.next_drawable() {\n"
        '            startup_trace!("metal_next_drawable_acquired");',
    ),
    (
        '            log::error!(\n                "failed to retrieve next drawable, drawable size: {:?}",',
        '            startup_trace!("metal_next_drawable_unavailable");\n'
        '            log::error!(\n                "failed to retrieve next drawable, drawable size: {:?}",',
    ),
    (
        "        if self.presents_with_transaction {",
        '        startup_trace!("metal_render_encoded transaction={}", self.presents_with_transaction);\n'
        "        if self.presents_with_transaction {",
    ),
    (
        "            command_buffer.commit();\n        }\n    }\n\n    fn render_frame(",
        "            command_buffer.commit();\n        }\n"
        '        startup_trace!("metal_present_submitted");\n    }\n\n    fn render_frame(',
    ),
])

config = Path(".cargo/config.toml")
config.write_text(f"paths = {json.dumps([macos, apple])}\n" + config.read_text())
