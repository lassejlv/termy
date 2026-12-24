# pkg/ui/linux — the Linux host behind `ui.Window` (`pkg/ui/window/shell.blood`).

Wayland (xdg-shell, X11 fallback) or headless shell, a wgpu-native v29 Vulkan renderer (`shaders.wgsl.inc`, the port of
`../mac/shaders.metal.inc`), and HarfBuzz + FreeType + Fontconfig text. It reads `../mac/ui_types.h` (derived from
`../gpu/abi.blood`) and speaks the Mac host's `HostEvent` codes: Ctrl arrives as Cmd (bit 0), Super as the Mac's Ctrl (bit 3).

## The first check
`blood test pkg/ui/linux_shell_tests.blood` (plain and `BLOOD_RT_SCRUB=1`): clang-23 `-std=c23 -Wall -Wextra -Wshadow -Werror`
on the translation units in `linux_c()` (`shell_linux.c` includes the Wayland and X11 backends), then `smoke_linux.c` headless through real Vulkan into a checked PNG. On Linux these need
`libwayland-dev libfreetype-dev libharfbuzz-dev libfontconfig-dev libxkbcommon-dev libxcb1-dev` (plus optional `libxcb-randr0-dev`), wgpu-native v29 in
`/usr/local/{include/webgpu,lib}`; the compile check skips without the pkg-config flags or `webgpu.h`, and the render check skips without the flags or `libwgpu_native.so`. The smoke also needs a Vulkan driver (`mesa-vulkan-drivers` gives lavapipe).

## Traps
- Termy: a frame redraws only what `termy_damage.c` says changed, from the bounds in `termy_bounds.c`. A change to how far an instance reaches (`quad_vs`' pad, a stroke's feather) belongs in its `*_bounds` as well, or its edge is not redrawn. `app/tests/render/run.sh` in Termy's tree compares frames drawn in part with the same frames drawn whole.
- Termy: the GPU draws every frame. A machine without one needs a software Vulkan driver; with no driver at all `ui_gpu_create` answers NULL and `termy_app_gpu_missing` why.
- Termy: like `../mac/shaders.metal.inc`, the WGSL blends in encoded sRGB on a plain `Unorm` target, with Rune's edges, borders, shadows and text gamma. `ink()` is the one place a linear color is encoded.
- `shaders_wgsl.h` embeds `shaders.wgsl.inc` directly with C23 `#embed`. Keep the `.inc` suffix: the native object cache tracks it as a header dependency.
- `third_party/` is `wayland-scanner` 1.22 output for xdg-shell and xdg-decoration-unstable-v1; regenerate, never hand-edit. The optional text-input-v3 bindings are absent. Termy: AT-SPI is on when D-Bus' headers are there (`a11y_linux.c`), and asleep until the desktop turns accessibility on.
- WGSL storage carries no f16: each `f16x4` is `vec2<u32>` read by `unpack2x16float`; `meta` is `info` (reserved word).
- App-specific desktop host pieces (icons, SVG, dictionary, media, notifications, tabs, file watching, daemon socket) stay in each app's own host layer.
