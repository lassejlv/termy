# Porting the app from Rune to Blood's ui

What `crates/app` uses of Rune and what takes its place in `blood/app`, for Linux and macOS. General rules for Blood are in [PORTING.md](../PORTING.md). Working code for almost everything marked `ok` below is in [proto](proto), [app.blood](app.blood) and [tests/mod_tests.blood](tests/mod_tests.blood).

```sh
blood/app/setup.sh                       # once per Linux machine
export PATH="$HOME/.blood/bin:$PATH" BLOOD_CC=clang-19
blood/app/display.sh blood/app           # build and open the window on a virtual display
cd blood && blood test app               # headless, no display or GPU
```

Contents: [what holds](#what-holds) · [frame time](#frame-time) · [how app code is shaped](#how-app-code-is-shaped) · [missing, by area](#missing-by-area) · [traps](#traps) · [by source file](#by-source-file) · [the split](#the-split)

## What holds

`ui.app` opens a real window and carries the terminal. Seen on Linux x86-64 with Mesa's software Vulkan:

| | X11 (Xvfb, openbox) | Wayland (headless Sway) |
|---|---|---|
| 200x50 grid, colors, bold, italic, wide text, box drawing, emoji | seen | seen |
| keys, modifiers, releases, dead keys | seen | keys, Ctrl and releases seen |
| input method (fcitx5, Pinyin): composition and commit | seen, with the candidate window at the caret | seen; candidate window not seen |
| mouse press, drag, wheel, right and middle button | seen | not tried: the session had no pointer |
| back and forward buttons | not tried | not tried |
| clipboard with another program, both ways | seen | not tried |
| resize, redraw from another thread | seen | seen |

macOS: the Blood code lowers for `macos-arm64` from here. The Objective-C is upstream's plus two changes of ours, and none of it has been compiled or run by us.

`ui` lives in [vendor](vendor) as Termy's own copy, as `lassejlv/rune` is for the Rust app: the released package does not build on Linux as a dependency, and its Linux host lacked what a terminal needs. Changes are marked `Termy:`. Done so far:

- **Text.** `PaintText.cell_w` pins character *i* to cell *i* with no shaping, kerning or ligatures; it replaces Rune's grid element. `PaintText.stretch_x` is Rune's `scale_xy(stretch_x, 1.0)` for text, within 3 of 255 of it on Linux; the Metal half matches Linux's on a CPU and has not run on a Mac. Fallback faces per stretch of text in Rune's order, color glyphs. 40,960 fills and 65,536 glyphs a frame instead of 4,096 and 32,768.
- **Input.** `InputEvent.code`, `base`, `caps_lock`, `num_lock`; all five mouse buttons, both wheel axes, modifiers on pointer events, key releases; Compose and dead keys; input methods over XIM and text-input-v3. Ctrl+Q and F11 reach the app.
- **Colors.** Translucent colors, soft edges, borders, shadows and lines blend in encoded sRGB by Rune's formulas and come out within 1 of 255 of its bytes, text within 4, so keep the Rust alphas. Linux is measured against Rune's window; the Metal shaders only against its formulas on a CPU, never on a Mac. `ui.Color` stays linear.
- **Drawing (Linux).** The GPU draws every frame through Vulkan, from the first one; there is no other renderer, and on X11 the window is shown once its GPU is there. A machine without a GPU needs a software Vulkan driver (`mesa-vulkan-drivers`), which takes the same path. With no driver at all `ui_gpu_create` answers NULL, and `app/no_gpu.blood` says what to install, in a dialog too when Termy was not started from a terminal, before the app exits with status 2. A frame draws only what changed: see [frame time](#frame-time).
- **Measuring.** `UI_FRAME_TRACE=1` prints each frame's shaping and driver time, app CPU time and how many rectangles it redrew.

## Frame time

`termy_damage.c` cuts the window into tiles of 64x16 pixels and keeps a hash of what is painted on each, in order. A frame draws the tiles whose hash changed, and sends nothing when none did. The GPU draws them into a kept copy of the last frame, which the swapchain gets a copy of; a frame that changes most of the window goes straight into the swapchain. So nothing above the renderer has to say what changed.

`termy_bounds.c` says which pixels an instance can touch. It follows the vertex shaders in `shaders.wgsl.inc`: **a change to how far one reaches belongs in both**, or its edge is not redrawn. `app/tests/render/run.sh` draws random frames in part and whole on the GPU, a software one too, and compares them to the byte.

The app with a 184x44 screen of coloured words, 1390x880 pixels, 4-core cloud machine, Xvfb, no GPU. CPU time of all the window's threads for each update, 50 a second. Without a GPU Rust's window is drawn by Rune's CPU renderer, which Blood's has no counterpart of; the last two columns are both apps through Mesa's software Vulkan (lavapipe):

| | Rust, CPU renderer | Rust, lavapipe | Blood, lavapipe |
|---|---|---|---|
| one row | 5.3 ms | 6.8 ms | 8.4 ms |
| whole screen | 16 ms | 38 ms | 54 ms |
| 10 s of blinking cursor | 22 ms | 60 ms | 48 ms |

No real GPU was measured. Of a one-row frame the main thread's share is 2.0 ms, 0.3 of it to find what changed: `ui` still encodes the whole window each frame (a kept row saves its block and its layout, but its fills and runs are copied, placed in draw order and shaped again), and the hash reads all of it.

## How app code is shaped

- **Handlers are messages.** Rune keeps closures on elements; Blood cannot store one. `on_press(move |s, tx| s.close_tab(i, tx))` becomes `v.on_click(Msg.CloseTab { id })` and an arm in `on`. The handler itself keeps its Rust name and arguments, `mut tx: app.tx.Tx` included.
- **`Tx` records, the loop acts.** A handler sets `tx.copied`, `tx.title`, `tx.wake`; `app.app.run` carries it out, tests read it. Add a field there for each `Tx` method you port.
- **One row for the system.** Every `Term` method that reaches it says `needs { app.tx.Sys }`; tests and threads `provide { app.tx.Sys }`. View code needs nothing.
- **A window is a `Term`**, as in Rust, and `app.app.App` holds them all. A handler gets the `Term` its message came from, so no message names a window. `impl Term` in any file is `pub fn Term.x(mut s: Term, ..)` under `namespace app.app`.
- **`Msg` has one arm per file that takes clicks**, `File { press: app.file.Press }`, handled by that file's own `on`. Add the arm in the push that adds the handler.
- **Rust's statics** that the whole process shares (the update's phase, the open windows, placements, waiting notifications) are fields of `app.platform.State`, reached with `s.system.with { mut st => .. }`. `System {}` in a test is none at all.
- **Keep linear values out of `Term`.** A `Shared`, `Mutex` or `Channel` in a field makes `Term` and every test that builds one linear. Box it and hold the `u64`, as `app.handle.Handle` does.
- **Function pointers can be stored** in a field (`Then` in `dialog/mod`, `Scene` in `scenes`) when the function needs no service. They cannot sit in a `const` table: write a `match` on the name.
- **`draw` may run several times a frame** and for input probes: it must not change anything. It cannot reach the host either; do that between turns with `r.with_window(id) { mut sh => .. }`.
- **`v.on_input` belongs to the node closed just before it**, so put it after the block. The node gets keys only once it has the focus: `cmds.focus(id)` at the start.
- **What floats over the panes sets `overlay: true, blocks_input: false`** (`app.view.at` does). The panes are overlays: without `overlay` it draws on top while clicks go to the terminal under it. With `blocks_input` left on, the toolkit keeps the keys from the root and no key works while it is up. To take clicks beside it, put a node over the whole layer first (`menus/fallback`). `Runtime.press` calls the key handler directly and shows neither: test with `rt.event(ui.engine.EV_KEY, ..)`.
- **Space, Enter, Tab and Backspace are `Key`, never `Text`.** `Text` is a typed character or what an input method committed.
- **Other threads** call `app.handle.Handle.send(msg)`, which is `handle.update(|s, tx| ..)`: the closure's body goes in the arm that handles `msg`. `wake()` asks for a poll alone. A handle belongs to one thread: `share()` one for each.
- **To see a scene**, build `app.tooling.main` (its own package, `blood/app/tooling`) and run it with `--snap out.png --scene NAME`; `--list-scenes` names them. Tests do not notice a view that draws nothing.
- **A spacer draws nothing**, `spacer_styled` with a `bg` included. A line, thumb or dot is `v.rect(key, ui.Box { .. })`.
- **Do not wrap rows in `v.scope`**: memos inside a scope never hold.
- **Rows** are `v.row_rev(key, rev, ..)`: the block runs only when `rev` changes. Use the row fingerprint `screen/mod` already keeps.

## Missing, by area

**Tabs and titlebar.** The tab row is ordinary view code. On X11 the window manager draws the frame, as in the Rust app. Where a Wayland compositor draws none (GNOME, Weston), `sh.state().frame` says so and `app/caption.blood` draws Rune's: caption buttons in the band and strips that resize the window (`RUNE_LINUX_FRAME=1` forces it on Wayland, `0` prevents it; Rune honours `1` on X11 too, which the port does not). macOS native tabs: `sh.join_tabs`, `select_tab`, `move_tab` and `tabs_in_titlebar`; the + button is `Note.NewTab`. `tabbed: true` gives a window the chrome of `hooks`: a clear titlebar, the traffic lights in the band, and `sh.start_drag` to move it.

**Menus.** Context menus: `menus/fallback` is already the Linux path and ports as view code; on macOS `sh.popup_menu(items, x, y)` opens a native one with its top left at that point, `Note.PopupMenu { picked }` says what was picked (`None` when dismissed), and the window draws nothing new while it is open, where Rune's does; `ui.kit.menu_with` exists if wanted. The macOS menu bar is `ui.set_menu(items)`, by Rune's rules, and a pick is `Note.Menu`. Every chord of a `keys_first` item and of a standard Edit or Window item reaches the app as a key and nowhere else, so the app itself minimizes on Cmd+M and closes on Cmd+W when no binding takes them. Picks and Dock clicks also come while no window is open: `take_note` with host 0 has those.

**Dialogs.** `MessageDialog` becomes plain data. Linux: `dialog/gtk` opens GTK 3 with `dlopen`; keep that as a C file of the app package behind one function. macOS: `ui.alert` (modal) and `sh.alert_sheet`, answered by `Note.Alert`.

**System notifications.** macOS: `ui.desktop.notify`, with `actions` and `sound`; a click is `Note.NotificationClick` with the action's id. Linux: `platform/notify` over the small D-Bus client in `platform/dbus`, tested against dunst. Both sides are behind `app.platform.notify.post`.

**Dock and taskbar progress.** macOS: `sh.set_taskbar`, the bar and the summed badge on the Dock icon. Linux: the LauncherEntry signal, on the same D-Bus client. The Rust app has no tray icon.

**Appearance.** `ui.system_dark()` is the system's light or dark setting, and `Note.Appearance` tells of a change. `sh.set_transparent` lets the desktop through. `sh.set_backdrop(.Blur)` puts Rune's Popover material behind the whole window on macOS, unless the person asks for less transparency (`ui.reduced_transparency()`), and asks the compositor for a blur on Wayland.

**Pixels.** Boxes, clips and borders are drawn on whole device pixels, as Rune's: a size of 2.5 points is 2 or 3 pixels wide at scale 1, and a border never under one pixel. Give Rune's sizes and leave the rounding to the renderer.

**Mouse pointer.** `ui.Style { cursor: .Some(ui.PointerCursor.ResizeEW) }` on a node, as Rune's `.cursor(..)`: the topmost node under the pointer decides, or the nearest container around it that names one, and the window shows the arrow where nothing does. A held press keeps the shape of what it went down on.

**SVG icons.** Done: `app.icons`. `Icons.sync` renders each icon between turns with Blood's `svg` package and uploads it; `app.icons.view(mut v, icons, .X, 12.0, alpha)` draws it. `svg` (with `color` and `xml`, all from Blood's own repository, pinned in `package.lock`) is the app's one dependency beside `ui`, in place of Rune's `svg` feature: strokes on a canvas darken where they cross at the chrome's half-clear ink. A new icon goes into `blood/tools/embed.py` and `USED`. `system_symbol` is macOS only.

**Fonts.** `r.font(slot, spec, weight)` takes Rune's CSS family list as it is: `"JetBrains Mono", ui-monospace, "Symbols Nerd Font Mono"`. The first family there is becomes the face and the others draw the characters it lacks, before Fontconfig or CoreText is asked. On Linux the search goes on as Rune's does: Inter, DejaVu Sans, the Noto symbol and math fonts, then Fontconfig's font for the script; emoji (also ✅, joined ones and flags) come from the color font first. `weight` is 0 to 3, plus `ui.FONT_ITALIC`. A PostScript name or a path works too. Slots 16 and up are ours: one per family list, weight and slant. `app.fonts.register()` puts the bundled symbol font in every window; call it before the first one opens. `sh.text_ink(text, size, slot, line_h)` is `rune::text::ink(..).bounds`. Hinting, baseline and pen positions follow Rune on Linux.

**Pointer.** Both hosts draw all the shapes of `ui.PointerCursor`. Dropped files come as `Note.Drop`. The primary selection is `sh.primary_read` and `sh.primary_write`; macOS has none.

**Scale.** X11 is always 1.0; read `Xft.dpi`. Wayland uses the output's whole-number scale.

**Accessibility.** The view names its elements with `v.access(key, name)` (`vendor/ui/access.blood`), with the Rust app's element keys and labels, and nothing the Rust app leaves unnamed gets a name here. `v.access_text` gives a text with a caret (the grid, the fields), `v.access_button` a button made with `on_input`. All of it does nothing until the host's `blood_ui_a11y_wanted` says somebody reads. On Linux `vendor/ui/linux/a11y_linux.c` serves the tree over AT-SPI2 on a thread of its own, with AccessKit's rules (`a11y_tree.c`, `a11y_serve.c`); the thread sleeps until the desktop turns accessibility on. A reader's press or edit comes back as a click, or as `Note.Access` to `Term.field_access`. On macOS `vendor/ui/mac/a11y_mac.m` keeps the elements, and `termy_a11y_text.inc` answers for the text of the grid and the fields as accesskit_macos does; the tree starts when an assistive client first asks a window for its elements and ends 30 s after the last question, unless VoiceOver or Switch Control is on.

**Headless tests.** `app.tests.Runtime` drives the real view and handlers with host events, and needs no display. `rt.scene.slab.shown.presented` has every node's rectangle, `rt.scene.a11y` the accessibility tree. `termy --headless-render out.png --frames 16` replaces `--snap` and needs the Vulkan driver; `--scene`, `--tree` and `--script` are ours to add.

**Packaging.** The binary links `libwgpu_native.so` and the X11, Wayland, font and imdkit libraries directly, where the Rust one opens them with `dlopen` and links only libc. The packages must carry `libwgpu_native.so` and depend on the rest, or the host must learn `dlopen`.

## Traps

- `Runner` keeps at most 16 windows, and an image is one of 256 a window.
- `DEFAULT_IDLE_WAIT_MS` is a minute. On Linux the app sets `u64.MAX`, for which the host sleeps until something happens: what is due needs a deadline (`Tx.wake_after`), what another thread did a wake.
- `Shell.fd` polls every 4 ms on Linux: the host has no `watch_fd`. Nothing uses it; wake from the thread that reads.
- A run too wide for its rectangle gets an ellipsis, unless it has `cell_w`.
- A run or a fill outside its row is still drawn; clip with `Style.clip_children`.
- `Cmds.after` cannot be cancelled, so `Tx.wake_after` does not use it: a window has one timer (`Shell.at`), and the soonest wake asked for wins.
- A field default cannot be a tuple: name a `const`.
- `app.keys.KeyEvent` is Rune's `KeyEvent` with what `Tx` knew of the key (`input.physical`, `input.base`, `repeat`). Take that in `on_key` functions, not `ui.InputEvent`.

## By source file

`ok`: there, use it. `own`: written in the app. `host`: a change in `vendor/ui`. `sys`: our own FFI, process or D-Bus. Layout builders (`gap`, `px`, `w_full`, `grow`, `min_w` and the like) are `ui.Box` and `ui.Insets` fields and are not repeated.

### `actions.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `request_paste` | ok | `Tx.request_paste`, answered by `Msg.Paste` |
| `copy` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `scale` | ok | `Tx.scale`; X11 always reports 1.0: host |
| `offer_primary_selection` | host | `sh.primary_read`, `sh.primary_write`; macOS has none |

### `app.rs`

| Rune | | Blood |
|---|---|---|
| `App`, `AppHandle`, `AppSpec`, `handle` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `CloseResponse`, `on_close_request` | ok | `sh.on_close(msg)` keeps the window open until the state decides |
| `Ime` | ok | `InputKind.Composing` and `Text`; `sh.set_ime_cursor(ImeCursor.at(rect, ..))` after a turn |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `Waker` | ok | `app.handle.Handle` |
| `WindowHandle` | ok | `r.with_window(id) { mut sh => .. }` between turns |
| `set_title` | ok | `Tx.set_title` |
| `on_key_capture`, `on_focus`, `on_ime`, `on_key_up_capture`, `modifier_keys` | ok | the root's `v.on_input`; it needs `cmds.focus` once at the start |
| `on_ready` | ok | the first turn where `r.is_open(id)` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `clock` | ok | `Tx.clock` |
| `copy` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `focused` | ok | keep the focused field in the state; `cmds.focus(id)` moves the keyboard |
| `scale` | ok | `Tx.scale`; X11 always reports 1.0: host |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `Live` | own | the offset in the state and a redraw; `v.live_box` when that shows |
| `is_headless` | own | a field of the state, set by `--headless-render` and the tests |
| `live_only`, `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `on_popup_menu` | own | not needed: the menu is ours |
| `Chrome`, `MacWindowOptions`, `Titlebar`, `macos_window` | host | macOS `Toolbar.Unified`; the traffic lights' place and size are not reported. Linux: the window manager's frame, and none on Wayland compositors without xdg-decoration |
| `displays` | host | `sh.window_display()` is the window's display, `ui.displays()` all of them |
| `color_scheme` | host | the theme of a window is `sh.set_theme` (macOS; Linux ignores it); the system's light or dark is `ui.system_dark()`, and `Note.Appearance` when it changes |
| `window_backdrop` | host | `sh.set_transparent`, `sh.set_backdrop`, `ui.reduced_transparency()` |
| `tabbing_identifier`, `on_new_tab` | host | `WindowKind.Standard { tabbed: true }` groups windows into macOS tabs; choosing, moving and the + button need `NSWindowTabGroup` calls |
| `flash` | host | `sh.request_attention(on)` |
| `transparent` | host | `sh.set_transparent(on)`; on X11 a window can only when it opened that way (`ui.next_window`), as in winit |

### `app_actions.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `toggle_full_screen` | ok | `cmds.fullscreen()` |
| `clock` | ok | `Tx.clock` |
| `quit` | ok | `Tx.quit_app` |
| `AboutPanel`, `credits`, `version` | own | our own dialog; macOS `orderFrontStandardAboutPanelWithOptions:` in the host |
| `minimize` | host | `sh.minimize()` |
| `MessageButton`, `MessageDialog`, `button`, `detail`, `show` | sys | plain data in Blood; shown by GTK 3 on Linux (`dialog/gtk.c`, else zenity or kdialog) and `NSAlert` on macOS. `ui.kit` dialogs are the fallback |
| `open_url` | sys | macOS `ui.desktop.open_url`/`reveal_file`; Linux `xdg-open` with `std.sys.Process` |
| `relaunch` | sys | start the new process, then `Tx.quit_app` |

### `backdrop.rs`

| Rune | | Blood |
|---|---|---|
| `Cx` | own | what the view needs is in the state |
| `is_headless` | own | a field of the state, set by `--headless-render` and the tests |
| `ColorScheme`, `set_color_scheme` | host | the theme of a window is `sh.set_theme` (macOS; Linux ignores it); the system's light or dark is `ui.system_dark()`, and `Note.Appearance` when it changes |
| `WindowBackdrop`, `system_reduced_transparency`, `set_window_backdrop`, `window_backdrop` | host | `sh.set_transparent`, `sh.set_backdrop`, `ui.reduced_transparency()` |
| `set_transparent` | host | `sh.set_transparent(on)`; on X11 a window can only when it opened that way (`ui.next_window`), as in winit |

### `boxdraw.rs`

| Rune | | Blood |
|---|---|---|
| `Color` | ok | `ui.Color` (linear); `Color.srgb(r, g, b, a)` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `fill` | ok | `Style.bg` |
| `Shape`, `Op`, `rounded_rect`, `rect`, `stroke` | own | own `Shape { ops: Vec<Op> }`; rects and rounded rects go to `paint_rect`, strokes and polygons to `v.canvas` (`ctx.line`, `quad_bezier`, `tri_solid`) |

### `clipboard.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `read_clipboard` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `read_primary_selection` | host | `sh.primary_read`, `sh.primary_write`; macOS has none |

### `colors.rs`

| Rune | | Blood |
|---|---|---|
| `Color` | ok | `ui.Color` (linear); `Color.srgb(r, g, b, a)` |
| `srgb_decode` | ok | `ui.Color.srgb` decodes |

### `debug.rs`

| Rune | | Blood |
|---|---|---|
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `TextStyle` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `col`, `row`, `spacer` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `text` | ok | `v.text_box(key, s, w, h, style)`; too long ends in an ellipsis by itself |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `Color::BLACK` | ok | `ui.Color.srgb(0, 0, 0, 1.0)` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `child` | ok | nesting in the block |
| `color` | ok | `Style.color`, `Style.font` |
| `fill` | ok | `Style.bg` |
| `key` | ok | the node's key argument |
| `label` | ok | `v.describe(flags, value)` |
| `FrameEncoded`, `FrameOutcome` | own | time around `r.next`; the host's part with `UI_FRAME_TRACE=1` |

### `drop.rs`

| Rune | | Blood |
|---|---|---|
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `el` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `key` | ok | the node's key argument |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `on_drop_files`, `drop_point` | host | no host takes drops: XDND, `wl_data_device`, `NSDraggingDestination` |

### `editor.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `clock` | ok | `Tx.clock` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |

### `events.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `resize_window_instant` | ok | `sh.set_logical_size(w, h)` |
| `copy` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `scale` | ok | `Tx.scale`; X11 always reports 1.0: host |
| `displays`, `Display` | host | `sh.window_display()` is the window's display, `ui.displays()` all of them |
| `set_represented_file` | host | macOS title icon: `representedURL`; nothing on Linux, as in Rune |
| `flash` | host | `sh.request_attention(on)` |

### `extras.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `window_key` | ok | the `WinId` |
| `animated` | ok | `Style.transition` or `Style.animate` |

### `images.rs`

| Rune | | Blood |
|---|---|---|
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `Pixels`, `PixelsWrap`, `pixels_wrap`, `rgba` | ok | `sh.upload_image` / `replace_image` / `release_image`, `v.image_styled`; the visible part by clipping a larger image (256 images a window) |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `el` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `key` | ok | the node's key argument |
| `size` | ok | `Box.align`/`justify`, `Style.pad` in a `v.stack` for a position, `Sizing` |

### `keys.rs`

| Rune | | Blood |
|---|---|---|
| `Key`, `KeyEvent` | ok | `InputKind.Key`/`KeyUp`/`Text`, `ui.KeyIn`; Insert and F13-F24 arrive as `Char` at AppKit's private codes |
| `KeyPlatform`, `PhysicalKeyCode`, `key_platform`, `physical_key` | ok | `InputEvent.code` (added): xkb keycode or macOS key code; `std.os.target()` |
| `Modifier`, `Mods` | ok | `ui.Mods`: on Linux `cmd` is Ctrl and `ctrl` is Super; a lone modifier is `InputKind.Mods` with its key in `code` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `request_paste` | ok | `Tx.request_paste`, answered by `Msg.Paste` |
| `key_repeat` | ok | `InputKind.Key { repeat }`; `Text` has none |
| `key_modifier_state` | ok | `InputEvent.caps_lock`, `num_lock` (added); Linux only |
| `key_base` | ok | `InputEvent.base` (added); 0 on macOS until its host packs it |
| `copy` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `focused` | ok | keep the focused field in the state; `cmds.focus(id)` moves the keyboard |
| `key` | ok | the node's key argument |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |

### `links.rs`

| Rune | | Blood |
|---|---|---|
| `Mods`, `Modifier` | ok | `ui.Mods`: on Linux `cmd` is Ctrl and `ctrl` is Super; a lone modifier is `InputKind.Mods` with its key in `code` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `open_url` | sys | macOS `ui.desktop.open_url`/`reveal_file`; Linux `xdg-open` with `std.sys.Process` |

### `main.rs`

| Rune | | Blood |
|---|---|---|
| `handle` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `extra_args` | own | `std.os.args()` |
| `is_headless` | own | a field of the state, set by `--headless-render` and the tests |
| `prewarm_gpu` | own | drop it: the device opens with the window |
| `single_instance`, `Tx::relaunch` | ok | `app.platform.instance`: the same socket, lock and messages as Rune, watched by a thread; a later launch arrives as `Msg.Launched`. Not its D-Bus service (`org.freedesktop.Application`) |
| `set_app_id` | host | WM_CLASS is the executable's name (`termy`) and the Wayland app_id is the title in lower case; needs a setting |
| `display` | host | `sh.window_display()` is the window's display, `ui.displays()` all of them |
| `url_schemes` | sys | Linux: the desktop entry starts `termy URL`, which the single instance forwards. macOS: `application:openURLs:` in the host |
| `rune_notify::register`, `rune_notify::Identity::new` | sys | macOS `ui.desktop.notify` with `actions` and `sound`; the click is `Note.NotificationClick`, and `poll_notification_click` has one that launched the app; Linux `org.freedesktop.Notifications` over D-Bus, ours |

### `metrics.rs`

| Rune | | Blood |
|---|---|---|
| `Family`, `TextStyle` | ok | `ui.Font`: a face slot per family list, weight and slant, registered with `r.font(slot, list, weight)` |
| `text::advance` | ok | `sh.measure_text` and `v.measure_text` |
| `text::ink` | ok | `sh.text_ink(text, size, slot, line_h)`, the bounds in points |

### `mouse.rs`

| Rune | | Blood |
|---|---|---|
| `Drag`, `Phase`, `press_mods`, `cancelled` | ok | `v.on_input`: a `Down` answered `.Send` captures the pointer until `Up` or `Cancel`; `InputEvent.mods` |
| `Mods`, `mods` | ok | `ui.Mods`: on Linux `cmd` is Ctrl and `ctrl` is Super; a lone modifier is `InputKind.Mods` with its key in `code` |
| `PointerButton` | ok | `InputKind.Down { button, clicks }`, all five buttons; a Control click is a right click on macOS |
| `PointerEvent` | ok | `InputKind.Move`, `x` and `y` local to the node |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `WheelEvent` | ok | `InputKind.Wheel { dx, dy, precise }` |
| `copy` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `live_only`, `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `drag_repeat_after` | own | `tx.wake_after` and the last drag point |
| `read_primary_selection`, `offer_primary_selection` | host | `sh.primary_read`, `sh.primary_write`; macOS has none |
| `open_url` | sys | macOS `ui.desktop.open_url`/`reveal_file`; Linux `xdg-open` with `std.sys.Process` |
| `button` | sys | plain data in Blood; shown by GTK 3 on Linux (`dialog/gtk.c`, else zenity or kdialog) and `NSAlert` on macOS. `ui.kit` dialogs are the fallback |

### `native_tabs.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `WindowHandle` | ok | `r.with_window(id) { mut sh => .. }` between turns |
| `window_key` | ok | the `WinId` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `quitting` | own | a flag in the state |
| `toggle_tab_bar`, `select_tab`, `tabs_in_titlebar`, `select_previous_tab`, `select_next_tab`, `select_tab_at`, `move_tab` | host | `WindowKind.Standard { tabbed: true }` groups windows into macOS tabs; choosing, moving and the + button need `NSWindowTabGroup` calls |
| `focus_window` | host | `sh.raise()` |

### `notify.rs`

| Rune | | Blood |
|---|---|---|
| `flash` | host | `sh.request_attention(on)` |

### `overlay.rs`

| Rune | | Blood |
|---|---|---|
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `TextStyle` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `col`, `el`, `row`, `spacer` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `text` | ok | `v.text_box(key, s, w, h, style)`; too long ends in an ellipsis by itself |
| `Color::BLACK` | ok | `ui.Color.srgb(0, 0, 0, 1.0)` |
| `text::advance` | ok | `sh.measure_text` and `v.measure_text` |
| `max_lines` | ok | a box of that many line heights wraps and cuts |
| `hover_fill` | ok | `Style.hover_bg` |
| `on_press` | ok | `v.on_click(msg)` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `center`, `size` | ok | `Box.align`/`justify`, `Style.pad` in a `v.stack` for a position, `Sizing` |
| `child` | ok | nesting in the block |
| `color` | ok | `Style.color`, `Style.font` |
| `fill` | ok | `Style.bg` |
| `key` | ok | the node's key argument |
| `label` | ok | `v.describe(flags, value)` |
| `Icon`, `icon` | own | `svg.render(doc, px, px)` once per icon, size and ink, then `sh.upload_image` and `v.image` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `SystemMaterial` | host | with `system_material` |
| `system_material` | host | macOS: `Style.vibrancy` over an `NSVisualEffectView` the host has; Popover material needs a parameter |
| `open_url` | sys | macOS `ui.desktop.open_url`/`reveal_file`; Linux `xdg-open` with `std.sys.Process` |

### `reload.rs`

| Rune | | Blood |
|---|---|---|
| `AppHandle` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `clock` | ok | `Tx.clock` |
| `scale` | ok | `Tx.scale`; X11 always reports 1.0: host |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `color_scheme`, `set_color_scheme` | host | the theme of a window is `sh.set_theme` (macOS; Linux ignores it); the system's light or dark is `ui.system_dark()`, and `Note.Appearance` when it changes |

### `rename.rs`

| Rune | | Blood |
|---|---|---|
| `Color` | ok | `ui.Color` (linear); `Color.srgb(r, g, b, a)` |
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `Key`, `KeyEvent` | ok | `InputKind.Key`/`KeyUp`/`Text`, `ui.KeyIn`; Insert and F13-F24 arrive as `Char` at AppKit's private codes |
| `TextEdit`, `text_input`, `single_line`, `on_edit_opt`, `caret` | ok | `ui.TextField` with `v.text_field` and `v.key(.Enter, ..)` |
| `TextStyle` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `on_focus_lost` | ok | `InputKind.Blur`, or the field losing `cmds.focus` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `key` | ok | the node's key argument |

### `scenes.rs`

| Rune | | Blood |
|---|---|---|
| `select_tab` | host | `WindowKind.Standard { tabbed: true }` groups windows into macOS tabs; choosing, moving and the + button need `NSWindowTabGroup` calls |

### `scrollbar.rs`

| Rune | | Blood |
|---|---|---|
| `Drag`, `Phase`, `on_drag` | ok | `v.on_input`: a `Down` answered `.Send` captures the pointer until `Up` or `Cancel`; `InputEvent.mods` |
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `Transition` | ok | `Style.transition` or `Style.animate` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `el` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `on_hover_change` | ok | `InputKind.Move` and `.Leave`, or `v.is_hovered(id)` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `child` | ok | nesting in the block |
| `fill` | ok | `Style.bg` |
| `key` | ok | the node's key argument |
| `size` | ok | `Box.align`/`justify`, `Style.pad` in a `v.stack` for a position, `Sizing` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `Cursor`, `cursor` | host | `sh.set_cursor(PointerCursor)`: 27 shapes and hidden, with Rune's NSCursor choices on macOS |

### `search.rs`

| Rune | | Blood |
|---|---|---|
| `Key`, `KeyEvent` | ok | `InputKind.Key`/`KeyUp`/`Text`, `ui.KeyIn`; Insert and F13-F24 arrive as `Char` at AppKit's private codes |
| `TextEdit` | ok | `ui.TextField` with `v.text_field` and `v.key(.Enter, ..)` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |

### `searchbar.rs`

| Rune | | Blood |
|---|---|---|
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `TextStyle` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `el`, `row`, `spacer` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `text` | ok | `v.text_box(key, s, w, h, style)`; too long ends in an ellipsis by itself |
| `text_input`, `single_line`, `on_edit_opt`, `on_submit`, `caret`, `placeholder` | ok | `ui.TextField` with `v.text_field` and `v.key(.Enter, ..)` |
| `Color::BLACK` | ok | `ui.Color.srgb(0, 0, 0, 1.0)` |
| `Color` | ok | `ui.Color` (linear); `Color.srgb(r, g, b, a)` |
| `hover_fill` | ok | `Style.hover_bg` |
| `on_press` | ok | `v.on_click(msg)` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `center`, `size` | ok | `Box.align`/`justify`, `Style.pad` in a `v.stack` for a position, `Sizing` |
| `child` | ok | nesting in the block |
| `color` | ok | `Style.color`, `Style.font` |
| `fill` | ok | `Style.bg` |
| `key` | ok | the node's key argument |
| `Icon`, `icon` | own | `svg.render(doc, px, px)` once per icon, size and ink, then `sh.upload_image` and `v.image` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `SystemMaterial` | host | with `system_material` |
| `system_material` | host | macOS: `Style.vibrancy` over an `NSVisualEffectView` the host has; Popover material needs a parameter |

### `server.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `Waker` | ok | `app.handle.Handle` |
| `close_window` | ok | leave the window out of the next `shell` pass |
| `clock` | ok | `Tx.clock` |
| `color_scheme`, `set_color_scheme` | host | the theme of a window is `sh.set_theme` (macOS; Linux ignores it); the system's light or dark is `ui.system_dark()`, and `Note.Appearance` when it changes |

### `status.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `flash` | host | `sh.request_attention(on)` |
| `Taskbar`, `TaskbarProgress`, `set_taskbar`, `progress` | sys | `sh.set_taskbar`: a bar and a badge on the Dock icon, the LauncherEntry signal on Linux |
| `badge` | sys | with `set_taskbar` |

### `tab_input.rs`

| Rune | | Blood |
|---|---|---|
| `Key`, `KeyEvent` | ok | `InputKind.Key`/`KeyUp`/`Text`, `ui.KeyIn`; Insert and F13-F24 arrive as `Char` at AppKit's private codes |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `clock` | ok | `Tx.clock` |
| `key` | ok | the node's key argument |

### `tabbar.rs`

| Rune | | Blood |
|---|---|---|
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `TextStyle` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `col`, `el`, `row` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `text` | ok | `v.text_box(key, s, w, h, style)`; too long ends in an ellipsis by itself |
| `Drag`, `on_drag` | ok | `v.on_input`: a `Down` answered `.Send` captures the pointer until `Up` or `Cancel`; `InputEvent.mods` |
| `on_hover_change` | ok | `InputKind.Move` and `.Leave`, or `v.is_hovered(id)` |
| `on_press` | ok | `v.on_click(msg)` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `center`, `size` | ok | `Box.align`/`justify`, `Style.pad` in a `v.stack` for a position, `Sizing` |
| `child` | ok | nesting in the block |
| `color` | ok | `Style.color`, `Style.font` |
| `fill` | ok | `Style.bg` |
| `focused` | ok | keep the focused field in the state; `cmds.focus(id)` moves the keyboard |
| `key` | ok | the node's key argument |
| `Icon`, `icon` | own | `svg.render(doc, px, px)` once per icon, size and ink, then `sh.upload_image` and `v.image` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `window_drag` | host | `sh.start_drag()` in the press |

### `tabs.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `TextEdit` | ok | `ui.TextField` with `v.text_field` and `v.key(.Enter, ..)` |
| `Drag`, `Phase::Down`, `Phase::Move`, `Phase::Up`, `cancelled` | ok | `v.on_input`: a `Down` answered `.Send` captures the pointer until `Up` or `Cancel`; `InputEvent.mods` |
| `close_window` | ok | leave the window out of the next `shell` pass |
| `focused` | ok | keep the focused field in the state; `cmds.focus(id)` moves the keyboard |
| `live_only`, `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |

### `themes.rs`

| Rune | | Blood |
|---|---|---|
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `Key`, `KeyEvent` | ok | `InputKind.Key`/`KeyUp`/`Text`, `ui.KeyIn`; Insert and F13-F24 arrive as `Char` at AppKit's private codes |
| `TextStyle` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `col`, `el`, `row`, `spacer` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `text` | ok | `v.text_box(key, s, w, h, style)`; too long ends in an ellipsis by itself |
| `Color::BLACK` | ok | `ui.Color.srgb(0, 0, 0, 1.0)` |
| `clip_rounded` | ok | `Style { clip_children, radius }` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `center`, `size` | ok | `Box.align`/`justify`, `Style.pad` in a `v.stack` for a position, `Sizing` |
| `child` | ok | nesting in the block |
| `color` | ok | `Style.color`, `Style.font` |
| `fill` | ok | `Style.bg` |
| `key` | ok | the node's key argument |
| `label`, `selected` | ok | `v.describe(flags, value)` |
| `Icon`, `icon` | own | `svg.render(doc, px, px)` once per icon, size and ink, then `sh.upload_image` and `v.image` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |

### `trace.rs`

| Rune | | Blood |
|---|---|---|
| `App` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `on_frame_drawn`, `drawn` | own | time around `r.next`; the host's part with `UI_FRAME_TRACE=1` |

### `view.rs`

| Rune | | Blood |
|---|---|---|
| `Drag`, `Phase`, `on_drag` | ok | `v.on_input`: a `Down` answered `.Send` captures the pointer until `Up` or `Cancel`; `InputEvent.mods` |
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `ImePurpose`, `ime_cursor`, `ime_purpose` | ok | `InputKind.Composing` and `Text`; `sh.set_ime_cursor(ImeCursor.at(rect, ..))` after a turn |
| `PointerButton`, `pointer_buttons`, `on_secondary_press` | ok | `InputKind.Down { button, clicks }`, all five buttons; a Control click is a right click on macOS |
| `TextStyle` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `col`, `el`, `row`, `spacer` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `text` | ok | `v.text_box(key, s, w, h, style)`; too long ends in an ellipsis by itself |
| `Color::BLACK` | ok | `ui.Color.srgb(0, 0, 0, 1.0)` |
| `on_pointer_move_local` | ok | `InputKind.Move`, `x` and `y` local to the node |
| `on_wheel` | ok | `InputKind.Wheel { dx, dy, precise }` |
| `clip_rounded` | ok | `Style { clip_children, radius }` |
| `on_paste` | ok | `Tx.request_paste`, answered by `Msg.Paste` |
| `on_hover_change` | ok | `InputKind.Move` and `.Leave`, or `v.is_hovered(id)` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `child`, `children` | ok | nesting in the block |
| `color` | ok | `Style.color`, `Style.font` |
| `fill` | ok | `Style.bg` |
| `focused` | ok | keep the focused field in the state; `cmds.focus(id)` moves the keyboard |
| `key` | ok | the node's key argument |
| `label` | ok | `v.describe(flags, value)` |
| `origin`, `size` | ok | `Box.align`/`justify`, `Style.pad` in a `v.stack` for a position, `Sizing` |
| `Cx` | own | what the view needs is in the state |
| `Span`, `rich` | own | one `v.paint_text` per span |
| `grid`, `GridRow`, `grid_caret` | own | a `v.row_rev` per row with `paint_rect` and `paint_text { cell_w }`, as `proto/draw.blood` |
| `on_layout_tx` | own | the panes' area is the window less the band: compute it in `Msg.Window` |
| `on_mount` | own | compare with the last value in `poll` |
| `scale_xy` | own | double rows draw at `2 * cell_w` and twice the font size with `PaintText.shift_y` |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `underline` | own | `paint_rect` under the text |
| `Cursor`, `cursor` | host | `sh.set_cursor(PointerCursor)`: 27 shapes and hidden, with Rune's NSCursor choices on macOS |
| `OptionAsAlt`, `ime_option_as_alt_mode` | host | macOS always composes with Option: the host needs the mode, and the side |
| `SystemMaterial` | host | with `system_material` |
| `chrome_insets`, `titlebar_inset` | host | macOS `Toolbar.Unified`; the traffic lights' place and size are not reported. Linux: the window manager's frame, and none on Wayland compositors without xdg-decoration |
| `is_full_screen` | host | not reported on either host |
| `system_dark` | host | the theme of a window is `sh.set_theme` (macOS; Linux ignores it); the system's light or dark is `ui.system_dark()`, and `Note.Appearance` when it changes |
| `system_material` | host | macOS: `Style.vibrancy` over an `NSVisualEffectView` the host has; Popover material needs a parameter |

### `dialog/gtk.rs`

| Rune | | Blood |
|---|---|---|
| `MessageButtonRole`, `MessageDialog`, `MessageKind`, `message_text`, `title_text`, `message_kind`, `effective_buttons`, `detail_text`, `default_button_index`, `role` | sys | plain data in Blood; shown by GTK 3 on Linux (`dialog/gtk.c`, else zenity or kdialog) and `NSAlert` on macOS. `ui.kit` dialogs are the fallback |

### `dialog/mod.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `is_headless` | own | a field of the state, set by `--headless-render` and the tests |
| `MessageButton`, `MessageDialog`, `MessageKind`, `MessageResult::Clicked`, `MessageResult::Dismissed`, `MessageResult::Unsupported`, `message_text`, `show_sheet`, `effective_buttons`, `detail_text`, `try_show`, `button`, `detail`, `kind` | sys | plain data in Blood; shown by GTK 3 on Linux (`dialog/gtk.c`, else zenity or kdialog) and `NSAlert` on macOS. `ui.kit` dialogs are the fallback |

### `menus/bar.rs`

| Rune | | Blood |
|---|---|---|
| `App`, `AppHandle` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `is_headless` | own | a field of the state, set by `--headless-render` and the tests |
| `key_equivalent` | own | own `Shortcut` value and its text |
| `enabled` | own | keep the menu in the state and draw `menus/fallback`; on macOS `sh.popup_menu(items, x, y)`, answered by `Note.PopupMenu` |
| `MenuItem`, `set_menu`, `keys_first`, `standard_menus`, `after`, `menu`, `replaces` | host | the macOS menu bar is fixed in `shell_mac.m`; it needs items from the app and a command event. No menu bar on Linux |

### `menus/context.rs`

| Rune | | Blood |
|---|---|---|
| `PointerPress`, `point` | ok | `InputKind.Down { button, clicks }`, all five buttons; a Control click is a right click on macOS |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `copy` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `PopupItem`, `PopupMenu`, `PopupEntry`, `is_enabled`, `popup_menu`, `enabled`, `entries`, `item` | own | keep the menu in the state and draw `menus/fallback`; on macOS `sh.popup_menu(items, x, y)`, answered by `Note.PopupMenu` |
| `key_equivalent`, `key_equivalent_shortcut` | own | own `Shortcut` value and its text |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |

### `menus/fallback.rs`

| Rune | | Blood |
|---|---|---|
| `Color` | ok | `ui.Color` (linear); `Color.srgb(r, g, b, a)` |
| `El` | ok | nothing: the view draws into `ui.View`, there is no element value |
| `Key`, `KeyEvent` | ok | `InputKind.Key`/`KeyUp`/`Text`, `ui.KeyIn`; Insert and F13-F24 arrive as `Char` at AppKit's private codes |
| `TextStyle` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `el`, `row`, `spacer`, `col` | ok | `v.stack`/`v.col`/`v.row`/`v.spacer` with `ui.Box` |
| `text` | ok | `v.text_box(key, s, w, h, style)`; too long ends in an ellipsis by itself |
| `text::advance` | ok | `sh.measure_text` and `v.measure_text` |
| `hover_fill` | ok | `Style.hover_bg` |
| `on_secondary_press`, `point` | ok | `InputKind.Down { button, clicks }`, all five buttons; a Control click is a right click on macOS |
| `on_press` | ok | `v.on_click(msg)` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `child` | ok | nesting in the block |
| `color` | ok | `Style.color`, `Style.font` |
| `fill` | ok | `Style.bg` |
| `key` | ok | the node's key argument |
| `label` | ok | `v.describe(flags, value)` |
| `size` | ok | `Box.align`/`justify`, `Style.pad` in a `v.stack` for a position, `Sizing` |
| `PopupEntry`, `PopupItem`, `is_open`, `is_enabled`, `entries` | own | keep the menu in the state and draw `menus/fallback`; on macOS `sh.popup_menu(items, x, y)`, answered by `Note.PopupMenu` |
| `PopupMenuRequest`, `resolve_popup_menu` | own | not needed: the menu is ours, the pick is a message |
| `menu_keycaps`, `key_equivalent_shortcut` | own | own `Shortcut` value and its text |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `menu` | host | the macOS menu bar is fixed in `shell_mac.m`; it needs items from the app and a command event. No menu bar on Linux |
| `title` | sys | macOS `ui.desktop.notify` with `actions` and `sound`; the click is `Note.NotificationClick`, and `poll_notification_click` has one that launched the app; Linux `org.freedesktop.Notifications` over D-Bus, ours |

### `menus/mod.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `Shortcut` | own | own `Shortcut` value and its text |

### `platform/cli.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `copy` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `MessageButton`, `MessageDialog`, `button`, `detail`, `kind` | sys | plain data in Blood; shown by GTK 3 on Linux (`dialog/gtk.c`, else zenity or kdialog) and `NSAlert` on macOS. `ui.kit` dialogs are the fallback |

### `platform/crash.rs`

| Rune | | Blood |
|---|---|---|
| `MessageButton`, `MessageDialog`, `MessageKind`, `button`, `detail`, `kind` | sys | plain data in Blood; shown by GTK 3 on Linux (`dialog/gtk.c`, else zenity or kdialog) and `NSAlert` on macOS. `ui.kit` dialogs are the fallback |
| `open_path` | sys | macOS `ui.desktop.open_url`/`reveal_file`; Linux `xdg-open` with `std.sys.Process` |

### `platform/default_terminal.rs`

| Rune | | Blood |
|---|---|---|
| `MessageButton`, `MessageDialog`, `button`, `detail`, `show` | sys | plain data in Blood; shown by GTK 3 on Linux (`dialog/gtk.c`, else zenity or kdialog) and `NSAlert` on macOS. `ui.kit` dialogs are the fallback |

### `platform/launch.rs`

| Rune | | Blood |
|---|---|---|
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `WindowHandle` | ok | `r.with_window(id) { mut sh => .. }` between turns |
| `WindowSpec`, `open_window` | ok | another `sh.window_with(id, ..)` in the `shell` pass, a `WinId` per window; at most 16 windows |
| `AppHandle`, `App`, `handle` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `on_quit` | ok | `sh.on_quit(msg)` |
| `keep_running` | ok | `r.set_quit_policy(.Explicit)` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `window_key` | ok | the `WinId` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `LaunchArgs`, `single_instance`, `on_open_args` | ok | `app.platform.instance` and `Msg.Launched` |
| `on_close` | own | what the last window does on exit, after the loop in `app.app.run` |
| `on_frame_encoded` | own | time around `r.next`; the host's part with `UI_FRAME_TRACE=1` |
| `window_placement`, `on_placement` | host | `sh.placement()` to read and `ui.next_window` to open there; on Linux X11 only, as Wayland forbids it |
| `focus_window` | host | `sh.raise()` |
| `set_menu` | host | the macOS menu bar is fixed in `shell_mac.m`; it needs items from the app and a command event. No menu bar on Linux |
| `open_inactive` | host | `WindowKind.Standard` has no such flag |
| `on_reopen` | host | macOS: the host posts `EV_REOPEN`; `ui.app` drops it |
| `on_created`, `add_tabbed_window` | host | `WindowKind.Standard { tabbed: true }` groups windows into macOS tabs; choosing, moving and the + button need `NSWindowTabGroup` calls |
| `MessageButton`, `MessageDialog`, `MessageKind`, `button`, `detail`, `kind` | sys | plain data in Blood; shown by GTK 3 on Linux (`dialog/gtk.c`, else zenity or kdialog) and `NSAlert` on macOS. `ui.kit` dialogs are the fallback |
| `on_open_url`, `on_open_files`, `open_files` | sys | Linux: the desktop entry starts `termy URL`, which the single instance forwards. macOS: `application:openURLs:` in the host |

### `platform/placement.rs`

| Rune | | Blood |
|---|---|---|
| `Display`, `displays` | host | `sh.window_display()` is the window's display, `ui.displays()` all of them |
| `WindowPlacement`, `placement` | host | `sh.placement()` to read and `ui.next_window` to open there; on Linux X11 only, as Wayland forbids it |

### `platform/system_notify.rs`

| Rune | | Blood |
|---|---|---|
| `AppHandle` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `is_headless` | own | a field of the state, set by `--headless-render` and the tests |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `focus_window` | host | `sh.raise()` |
| `Click`, `Notification`, `rune_notify::on_click`, `rune_notify::post`, `action`, `body`, `info`, `sound`, `title` | sys | macOS `ui.desktop.notify` with `actions` and `sound`; the click is `Note.NotificationClick`, and `poll_notification_click` has one that launched the app; Linux `org.freedesktop.Notifications` over D-Bus, ours |

### `screen/mod.rs`

| Rune | | Blood |
|---|---|---|
| `key` | ok | the node's key argument |
| `GridRow`, `grid` | own | a `v.row_rev` per row with `paint_rect` and `paint_text { cell_w }`, as `proto/draw.blood` |
| `text::font_epoch` | own | a counter raised when `sh.font` is called |

### `screen/row.rs`

| Rune | | Blood |
|---|---|---|
| `Color` | ok | `ui.Color` (linear); `Color.srgb(r, g, b, a)` |
| `TextStyle`, `italic`, `weight`, `wraps` | ok | `ui.Font`: a face slot per family, weight and slant, registered with `r.font(slot, list, weight)` |
| `text::advance` | ok | `sh.measure_text` and `v.measure_text` |
| `alpha` | ok | `ui.Color { a, ..c }` |
| `color` | ok | `Style.color`, `Style.font` |
| `fill` | ok | `Style.bg` |
| `Shape`, `rect`, `shape`, `stroke` | own | own `Shape { ops: Vec<Op> }`; rects and rounded rects go to `paint_rect`, strokes and polygons to `v.canvas` (`ctx.line`, `quad_bezier`, `tri_solid`) |
| `GridRow` | own | a `v.row_rev` per row with `paint_rect` and `paint_text { cell_w }`, as `proto/draw.blood` |
| `Span` | own | one `v.paint_text` per span |
| `underline` | own | `paint_rect` under the text |
| `text::ink` | ok | `sh.text_ink(text, size, slot, line_h)`, the bounds in points |

### `updates/mod.rs`

| Rune | | Blood |
|---|---|---|
| `AppHandle` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `Tx` | ok | `app.tx.Tx`, carried out by `app.app.run` |
| `wake_after` | ok | `Tx.wake_after`, on a timer of the window |
| `clock` | ok | `Tx.clock` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `is_headless` | own | a field of the state, set by `--headless-render` and the tests |
| `instant` | own | drop it: nothing animates unless a style says so, and unchanged rows do not rebuild |
| `rune_notify::Notification::new`, `rune_notify::post`, `Click`, `action`, `body`, `info` | sys | macOS `ui.desktop.notify` with `actions` and `sound`; the click is `Note.NotificationClick`, and `poll_notification_click` has one that launched the app; Linux `org.freedesktop.Notifications` over D-Bus, ours |
| `open_url` | sys | macOS `ui.desktop.open_url`/`reveal_file`; Linux `xdg-open` with `std.sys.Process` |

### `updates/restart.rs`

| Rune | | Blood |
|---|---|---|
| `quit` | ok | `Tx.quit_app` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |

### `tests/bidi.rs`

| Rune | | Blood |
|---|---|---|
| `frame` | ok | `app.tests.Runtime` |

### `tests/clipboard.rs`

| Rune | | Blood |
|---|---|---|
| `MemoryClipboard`, `clipboard::memory`, `use_clipboard` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `copy` | ok | `Tx.copy_text`; `sh.clipboard_read()` answers at once |
| `frame` | ok | `app.tests.Runtime` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |

### `tests/extras.rs`

| Rune | | Blood |
|---|---|---|
| `Shell`, `frame` | ok | `app.tests.Runtime` |
| `take_url_requests`, `take_shell_request` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `click` | ok | `Runtime.event` with the host event (`EV_FOCUS`, `EV_COMMIT`, `EV_RESIZE`, ..) |
| `clock` | ok | `Tx.clock` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |

### `tests/host_tabs.rs`

| Rune | | Blood |
|---|---|---|
| `clipboard::memory`, `take_shell_request`, `use_clipboard` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `frame` | ok | `app.tests.Runtime` |
| `paste` | ok | `Tx.request_paste`, answered by `Msg.Paste` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |

### `tests/input.rs`

| Rune | | Blood |
|---|---|---|
| `PhysicalKeyCode`, `KeyPlatform` | ok | `InputEvent.code` (added): xkb keycode or macOS key code; `std.os.target()` |
| `clipboard::memory`, `use_clipboard` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `PointerButton::Middle` | ok | `InputKind.Down { button, clicks }`, all five buttons; a Control click is a right click on macOS |
| `window_focus`, `ime` | ok | `Runtime.event` with the host event (`EV_FOCUS`, `EV_COMMIT`, `EV_RESIZE`, ..) |
| `frame` | ok | `app.tests.Runtime` |
| `key` | ok | `Runtime.event(EV_KEY, ..)` |
| `mods` | ok | `ui.Mods`: on Linux `cmd` is Ctrl and `ctrl` is Super; a lone modifier is `InputKind.Mods` with its key in `code` |
| `paste` | ok | `Tx.request_paste`, answered by `Msg.Paste` |

### `tests/links.rs`

| Rune | | Blood |
|---|---|---|
| `take_url_requests` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `headless_runtime`, `frame` | ok | `app.tests.Runtime` |

### `tests/live.rs`

| Rune | | Blood |
|---|---|---|
| `set_viewport`, `window_focus` | ok | `Runtime.event` with the host event (`EV_FOCUS`, `EV_COMMIT`, `EV_RESIZE`, ..) |
| `frame` | ok | `app.tests.Runtime` |
| `scale` | ok | `Tx.scale`; X11 always reports 1.0: host |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `Display` | host | `sh.window_display()` is the window's display, `ui.displays()` all of them |
| `cursor` | host | `sh.set_cursor(PointerCursor)`: 27 shapes and hidden, with Rune's NSCursor choices on macOS |

### `tests/menus.rs`

| Rune | | Blood |
|---|---|---|
| `clipboard::memory`, `use_clipboard`, `resolve_popup` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `frame` | ok | `app.tests.Runtime` |
| `PopupEntry`, `popup_menu`, `entries` | own | keep the menu in the state and draw `menus/fallback`; on macOS `sh.popup_menu(items, x, y)`, answered by `Note.PopupMenu` |
| `popup_menu_supported` | ok | what `sh.popup_menu` answers: false on Linux, where the menu is ours |

### `tests/mod.rs`

| Rune | | Blood |
|---|---|---|
| `App` | ok | `ui.app.Runner` in `app.app.run`; state is one value, handlers are functions |
| `Env`, `Runtime`, `Shell`, `headless_runtime`, `frame`, `init` | ok | `app.tests.Runtime` |
| `Ime` | ok | `InputKind.Composing` and `Text`; `sh.set_ime_cursor(ImeCursor.at(rect, ..))` after a turn |
| `Key`, `KeyEvent` | ok | `InputKind.Key`/`KeyUp`/`Text`, `ui.KeyIn`; Insert and F13-F24 arrive as `Char` at AppKit's private codes |
| `Modifier`, `Mods` | ok | `ui.Mods`: on Linux `cmd` is Ctrl and `ctrl` is Super; a lone modifier is `InputKind.Mods` with its key in `code` |
| `PhysicalInput`, `set_viewport` | ok | `Runtime.event` with the host event (`EV_FOCUS`, `EV_COMMIT`, `EV_RESIZE`, ..) |
| `WheelEvent` | ok | `InputKind.Wheel { dx, dy, precise }` |
| `take_shell_request` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `accessibility_json` | ok | `scene.a11y` (`ui.engine.Access`) |
| `key` | ok | `Runtime.event(EV_KEY, ..)` |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |

### `tests/mouse.rs`

| Rune | | Blood |
|---|---|---|
| `clipboard::memory`, `use_clipboard` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `frame` | ok | `app.tests.Runtime` |
| `mods` | ok | `ui.Mods`: on Linux `cmd` is Ctrl and `ctrl` is Super; a lone modifier is `InputKind.Mods` with its key in `code` |

### `tests/search.rs`

| Rune | | Blood |
|---|---|---|
| `clipboard::memory`, `use_clipboard`, `shortcut` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `frame` | ok | `app.tests.Runtime` |
| `paste` | ok | `Tx.request_paste`, answered by `Msg.Paste` |

### `tests/selection.rs`

| Rune | | Blood |
|---|---|---|
| `clipboard::memory`, `take_url_requests`, `use_clipboard` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `frame` | ok | `app.tests.Runtime` |

### `tests/status.rs`

| Rune | | Blood |
|---|---|---|
| `frame` | ok | `app.tests.Runtime` |

### `tests/tabs.rs`

| Rune | | Blood |
|---|---|---|
| `set_full_screen` | ok | `Runtime.event` with the host event (`EV_FOCUS`, `EV_COMMIT`, `EV_RESIZE`, ..) |
| `take_shell_request`, `shortcut` | ok | read `Tx` and the state: `tx.copied`, `tx.title` |
| `focused` | ok | keep the focused field in the state; `cmds.focus(id)` moves the keyboard |
| `frame` | ok | `app.tests.Runtime` |
| `key` | ok | `Runtime.event(EV_KEY, ..)` |
| `scale` | ok | `Tx.scale`; X11 always reports 1.0: host |
| `update` | ok | put the work in state the threads share (`std.sync.Mutex`), then `app.handle.Handle.wake` |
| `ChromeInsets` | host | with `chrome_insets` |

### `tests/timings.rs`

| Rune | | Blood |
|---|---|---|
| `set_viewport` | ok | `Runtime.event` with the host event (`EV_FOCUS`, `EV_COMMIT`, `EV_RESIZE`, ..) |
| `frame` | ok | `app.tests.Runtime` |

### No Rune at all

`backend.rs`, `caret.rs`, `chrome.rs`, `focus.rs`, `pane.rs`, `platform_scenes.rs`, `title.rs`, `platform/mod.rs`, `platform/stats.rs`, `screen/bidi.rs`, `screen/row_tests.rs`, `updates/feed.rs`, `updates/fetch.rs`, `updates/install.rs`, `updates/json.rs`, `updates/sha256.rs`, `updates/version.rs`.

`crates/app/tests/*.rs` drives the binary and uses no Rune.

## The split

Four pieces, no file in two of them. Paths are under `blood/app`; line counts are the Rust sources with tests.

| Piece | Files | Lines | From `engine` | From `server` |
|---|---|---|---|---|
| **1. Screen** | `screen/*`, `metrics`, `boxdraw`, `colors`, `focus`, `images`, `caret`, `scrollbar`, `pane`, `backend`, `trace`, `debug`, `scenes`, `platform_scenes`; tests `live`, `bidi`, `timings` | 5,100 | `terminal`, `cell`, `style`, `selection`, `bidi`, `image`, `session`, `config` | `RemotePane` |
| **2. Window and input** | `main`, `app`, `view`, `tx`, `handle`, `actions`, `app_actions`, `keys`, `mouse`, `links`, `clipboard`, `drop`, `events`, `extras`, `server`, `reload`; tests `mod`, `input`, `mouse`, `selection`, `links`, `clipboard`, `extras` | 6,500 | `input`, `terminal` events and modes, `selection`, `detect`, `config` (keybindings, watch), `session` | `Client`, `DisplayEvent`, `Launch`, `Pin`, `View`, `layout`, `dispatch` |
| **3. Chrome** | `chrome`, `backdrop`, `tabs`, `tabbar`, `tab_input`, `title`, `rename`, `native_tabs`, `overlay`, `search`, `searchbar`, `themes`, `menus/*`, `dialog/mod`, `status`, `notify`, `editor`; tests `tabs`, `host_tabs`, `search`, `menus`, `status` | 5,700 | `search`, `config` (tabs, themes, chords), progress and status types, `detect` | `Launch`, `Pin`, `TabAction` |
| **4. Host and system** | `vendor/**`, `dialog/gtk`, `platform/*`, `updates/*`, `crates/app/tests/*` | 4,500 + 2,100 of tests, and the C and Objective-C behind every `host` and `sys` above | `config`, `terminal` notification types | `Launch`, `Pin`, `session_list_json`; the running host for the control tests |

**First, before the four start:** piece 2 writes the shared types with no logic: `Term`, `Msg`, `Tx`, `Extras`, and the `Pane`, `Tab`, `Metrics` and `Notice` structs in the files that own them. `impl Term` is spread over 31 files, so everyone needs the fields. `Msg` gets one variant per piece holding that piece's own enum (`Msg.Tab { msg: app.tabs.Msg }`), so nobody edits another's list.

**Piece 4 goes first inside its own list with** what the others wait for: ink bounds and fonts from memory (piece 1), cursor shapes, primary selection and drops (piece 2), window drag, minimize, attention and full-screen state (piece 3).

Pieces 1 and 2 need the engine's `terminal`, `input`, `config` and `session` ported. Piece 3's view code and all of piece 4 but the control tests can start without them.
