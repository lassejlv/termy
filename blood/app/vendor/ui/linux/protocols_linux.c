// Conditional wrapper around the generated wayland-scanner protocol sources so third_party/*.c
// stays verbatim and headless Linux hosts without libwayland-dev still compile cleanly.
#include "ui_linux.h"

#if UI_LINUX_HAS_WAYLAND_PROTO && UI_LINUX_HAS_SHELL
UI_LINUX_DEP_LIB("wayland-client");
#include "third_party/xdg-shell-protocol.c"
#undef WL_PRIVATE
#include "third_party/xdg-decoration-unstable-v1-protocol.c"
#if UI_LINUX_HAS_TEXT_INPUT && __has_include("third_party/text-input-unstable-v3-protocol.c")
#undef WL_PRIVATE
#include "third_party/text-input-unstable-v3-protocol.c"
#endif
#else
typedef int ui_linux_protocols_stub_t;
#endif
