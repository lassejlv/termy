#[cfg(target_os = "macos")]
fn main() {
    use gpui_kit::{Bounds, WindowBounds, point, px, size};
    use objc2::MainThreadOnly as _;
    use objc2_app_kit::{NSApplication, NSBackingStoreType, NSWindow, NSWindowStyleMask as Style};
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
    use termy::native_sdk::macos_open_bounds;

    let mtm = MainThreadMarker::new().unwrap();
    let _app = NSApplication::sharedApplication(mtm);
    let frame = Bounds::new(point(px(80.), px(50.)), size(px(960.), px(640.)));
    std::thread::spawn(move || {
        let headless = WindowBounds::Windowed(frame);
        assert_eq!(macos_open_bounds(headless, false), headless);
    })
    .join()
    .unwrap();
    for full_size_content in [false, true] {
        let mut style = Style::Titled | Style::Closable | Style::Miniaturizable | Style::Resizable;
        if full_size_content {
            style |= Style::FullSizeContentView;
        }
        for mode in [
            WindowBounds::Windowed,
            WindowBounds::Maximized,
            WindowBounds::Fullscreen,
        ] {
            let mut saved = mode(frame);
            for _ in 0..3 {
                let open = macos_open_bounds(saved, full_size_content);
                let content = open.get_bounds();
                assert_eq!(open, mode(content));
                let rect = NSRect::new(
                    NSPoint::default(),
                    NSSize::new(content.size.width.to_f64(), content.size.height.to_f64()),
                );
                let window = unsafe {
                    NSWindow::initWithContentRect_styleMask_backing_defer(
                        NSWindow::alloc(mtm),
                        rect,
                        style,
                        NSBackingStoreType::Buffered,
                        false,
                    )
                };
                let restored = window.frame().size;
                saved = mode(Bounds::new(
                    content.origin,
                    size(px(restored.width as f32), px(restored.height as f32)),
                ));
                assert_eq!(saved, mode(frame));
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
