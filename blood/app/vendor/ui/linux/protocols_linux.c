// Conditional wrapper around the generated wayland-scanner protocol sources so third_party/*.c
// stays verbatim and headless Linux hosts without libwayland-dev still compile cleanly.
#include "ui_linux.h"

#if UI_LINUX_HAS_WAYLAND_PROTO && UI_LINUX_HAS_SHELL
UI_LINUX_DEP_LIB("wayland-client");
#if UI_LINUX_LAZY
#include "third_party/wayland-protocol.c" // which libwayland-client has as data, not to be opened late
#undef WL_PRIVATE
#endif
#include "third_party/xdg-shell-protocol.c"
#undef WL_PRIVATE
#include "third_party/xdg-decoration-unstable-v1-protocol.c"
#if UI_LINUX_HAS_TEXT_INPUT && __has_include("third_party/text-input-unstable-v3-protocol.c")
#undef WL_PRIVATE
#include "third_party/text-input-unstable-v3-protocol.c"
#endif
// Termy: cursor shapes, the primary selection, activation, fractional scales and blur.
#undef WL_PRIVATE
#include "third_party/cursor-shape-v1-protocol.c"
#undef WL_PRIVATE
#include "third_party/tablet-unstable-v2-protocol.c"
#undef WL_PRIVATE
#include "third_party/primary-selection-unstable-v1-protocol.c"
#undef WL_PRIVATE
#include "third_party/xdg-activation-v1-protocol.c"
#undef WL_PRIVATE
#include "third_party/fractional-scale-v1-protocol.c"
#undef WL_PRIVATE
#include "third_party/viewporter-protocol.c"
#undef WL_PRIVATE
#include "third_party/ext-background-effect-v1-protocol.c"
#undef WL_PRIVATE
#include "third_party/org-kde-kwin-blur-protocol.c"
#else
typedef int ui_linux_protocols_stub_t;
#endif
