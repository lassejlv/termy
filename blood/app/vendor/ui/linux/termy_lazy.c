// Termy: the desktop's libraries, opened when something first calls them. The session host and
// 'termy ctl' are this same program and use none, and a window needs only its display's. Linked, they
// cost every start 2 ms and the host half its memory.
//
// Each function below is a jump through a slot. Until its library is there the slot leads to
// lazy_bind, which opens the library, fills all of its slots and goes on to the function. A function
// that is called and not listed is an undefined symbol when the program links: add it to its library.
// scripts/package-linux.sh reads the names of the libraries here.
#include "ui_linux.h"

#if UI_LINUX_LAZY
#include <dlfcn.h>
#include <stdatomic.h>
#include <stdio.h>
#include <unistd.h>

#define XCB(F) \
    F(xcb_change_property) F(xcb_change_window_attributes) F(xcb_configure_window) F(xcb_connect) \
    F(xcb_connection_has_error) F(xcb_convert_selection) F(xcb_create_colormap) F(xcb_create_cursor) \
    F(xcb_create_gc) F(xcb_create_pixmap) F(xcb_create_window) F(xcb_delete_property) F(xcb_depth_next) \
    F(xcb_depth_visuals_iterator) F(xcb_destroy_window) F(xcb_disconnect) F(xcb_flush) F(xcb_free_cursor) \
    F(xcb_free_gc) F(xcb_free_pixmap) F(xcb_generate_id) F(xcb_get_extension_data) \
    F(xcb_get_file_descriptor) F(xcb_get_geometry) F(xcb_get_geometry_reply) F(xcb_get_input_focus) \
    F(xcb_get_input_focus_reply) F(xcb_get_keyboard_mapping) F(xcb_get_keyboard_mapping_keysyms) \
    F(xcb_get_keyboard_mapping_keysyms_length) F(xcb_get_keyboard_mapping_reply) \
    F(xcb_get_maximum_request_length) F(xcb_get_modifier_mapping) F(xcb_get_modifier_mapping_keycodes) \
    F(xcb_get_modifier_mapping_keycodes_length) F(xcb_get_modifier_mapping_reply) F(xcb_get_property) \
    F(xcb_get_property_reply) F(xcb_get_property_value) F(xcb_get_property_value_length) \
    F(xcb_get_selection_owner) F(xcb_get_selection_owner_reply) F(xcb_get_setup) F(xcb_intern_atom) \
    F(xcb_intern_atom_reply) F(xcb_map_window) F(xcb_poll_for_event) F(xcb_poll_for_queued_event) \
    F(xcb_poly_fill_rectangle) F(xcb_prefetch_extension_data) F(xcb_query_pointer) \
    F(xcb_query_pointer_reply) F(xcb_request_check) F(xcb_screen_allowed_depths_iterator) F(xcb_screen_next) \
    F(xcb_send_event) F(xcb_send_request) F(xcb_set_selection_owner) F(xcb_setup_roots_iterator) \
    F(xcb_translate_coordinates) F(xcb_translate_coordinates_reply) F(xcb_ungrab_pointer) \
    F(xcb_unmap_window) F(xcb_visualtype_next) F(xcb_wait_for_reply)
#define XKB(F) \
    F(xkb_compose_state_feed) F(xkb_compose_state_get_status) F(xkb_compose_state_get_utf8) \
    F(xkb_compose_state_new) F(xkb_compose_state_reset) F(xkb_compose_state_unref) \
    F(xkb_compose_table_new_from_locale) F(xkb_compose_table_unref) F(xkb_context_new) F(xkb_context_unref) \
    F(xkb_keymap_key_get_syms_by_level) F(xkb_keymap_key_repeats) F(xkb_keymap_max_keycode) \
    F(xkb_keymap_min_keycode) F(xkb_keymap_mod_get_index) F(xkb_keymap_new_from_names) \
    F(xkb_keymap_new_from_string) F(xkb_keymap_num_layouts_for_key) F(xkb_keymap_num_levels_for_key) \
    F(xkb_keymap_unref) F(xkb_keysym_to_lower) F(xkb_keysym_to_upper) F(xkb_keysym_to_utf32) \
    F(xkb_state_key_get_layout) F(xkb_state_key_get_level) F(xkb_state_key_get_one_sym) \
    F(xkb_state_key_get_utf32) F(xkb_state_mod_name_is_active) F(xkb_state_new) F(xkb_state_serialize_mods) \
    F(xkb_state_unref) F(xkb_state_update_key) F(xkb_state_update_mask)
#define RANDR(F) \
    F(xcb_randr_get_crtc_info) F(xcb_randr_get_crtc_info_outputs) F(xcb_randr_get_crtc_info_outputs_length) \
    F(xcb_randr_get_crtc_info_reply) F(xcb_randr_get_output_info) F(xcb_randr_get_output_info_name) \
    F(xcb_randr_get_output_info_name_length) F(xcb_randr_get_output_info_reply) \
    F(xcb_randr_get_output_primary) F(xcb_randr_get_output_primary_reply) \
    F(xcb_randr_get_screen_resources_current) F(xcb_randr_get_screen_resources_current_crtcs) \
    F(xcb_randr_get_screen_resources_current_crtcs_length) F(xcb_randr_get_screen_resources_current_reply)
#define IMDKIT(F) \
    F(xcb_compound_text_init) F(xcb_compound_text_to_utf8) F(xcb_xim_close) F(xcb_xim_create) \
    F(xcb_xim_create_ic) F(xcb_xim_create_nested_list) F(xcb_xim_destroy) F(xcb_xim_destroy_ic) \
    F(xcb_xim_filter_event) F(xcb_xim_forward_event) F(xcb_xim_get_encoding) F(xcb_xim_open) \
    F(xcb_xim_set_ic_focus) F(xcb_xim_set_ic_values) F(xcb_xim_set_im_callback) \
    F(xcb_xim_set_use_compound_text) F(xcb_xim_set_use_utf8_string) F(xcb_xim_unset_ic_focus)
#define XCURSOR(F) \
    F(xcb_cursor_context_free) F(xcb_cursor_context_new) F(xcb_cursor_load_cursor)
#define WAYLAND(F) \
    F(wl_display_cancel_read) F(wl_display_connect) F(wl_display_disconnect) F(wl_display_dispatch_pending) \
    F(wl_display_flush) F(wl_display_get_error) F(wl_display_get_fd) F(wl_display_prepare_read) \
    F(wl_display_read_events) F(wl_display_roundtrip) F(wl_proxy_add_listener) F(wl_proxy_destroy) \
    F(wl_proxy_get_version) F(wl_proxy_marshal_flags)
#define WLCURSOR(F) \
    F(wl_cursor_image_get_buffer) F(wl_cursor_theme_destroy) F(wl_cursor_theme_get_cursor) \
    F(wl_cursor_theme_load)
#define WGPU(F) \
    F(wgpuAdapterRelease) F(wgpuAdapterRequestDevice) F(wgpuBindGroupLayoutRelease) F(wgpuBindGroupRelease) \
    F(wgpuBufferGetConstMappedRange) F(wgpuBufferGetSize) F(wgpuBufferMapAsync) F(wgpuBufferRelease) \
    F(wgpuBufferUnmap) F(wgpuCommandBufferRelease) F(wgpuCommandEncoderBeginRenderPass) \
    F(wgpuCommandEncoderCopyTextureToBuffer) F(wgpuCommandEncoderCopyTextureToTexture) \
    F(wgpuCommandEncoderFinish) F(wgpuCommandEncoderRelease) F(wgpuCreateInstance) \
    F(wgpuDeviceCreateBindGroup) F(wgpuDeviceCreateBindGroupLayout) F(wgpuDeviceCreateBuffer) \
    F(wgpuDeviceCreateCommandEncoder) F(wgpuDeviceCreatePipelineLayout) F(wgpuDeviceCreateRenderPipeline) \
    F(wgpuDeviceCreateSampler) F(wgpuDeviceCreateShaderModule) F(wgpuDeviceCreateTexture) \
    F(wgpuDeviceGetQueue) F(wgpuDevicePoll) F(wgpuDeviceRelease) F(wgpuInstanceCreateSurface) \
    F(wgpuInstanceEnumerateAdapters) F(wgpuInstanceProcessEvents) F(wgpuInstanceRelease) \
    F(wgpuInstanceRequestAdapter) F(wgpuPipelineLayoutRelease) F(wgpuQueueRelease) F(wgpuQueueSubmit) \
    F(wgpuQueueWriteBuffer) F(wgpuQueueWriteTexture) F(wgpuRenderPassEncoderDraw) \
    F(wgpuRenderPassEncoderEnd) F(wgpuRenderPassEncoderRelease) F(wgpuRenderPassEncoderSetBindGroup) \
    F(wgpuRenderPassEncoderSetPipeline) F(wgpuRenderPassEncoderSetScissorRect) F(wgpuRenderPipelineRelease) \
    F(wgpuSamplerRelease) F(wgpuShaderModuleRelease) F(wgpuSurfaceCapabilitiesFreeMembers) \
    F(wgpuSurfaceConfigure) F(wgpuSurfaceGetCapabilities) F(wgpuSurfaceGetCurrentTexture) \
    F(wgpuSurfacePresent) F(wgpuSurfaceRelease) F(wgpuSurfaceUnconfigure) F(wgpuTextureCreateView) \
    F(wgpuTextureRelease) F(wgpuTextureViewRelease)
#define HARFBUZZ(F) \
    F(hb_buffer_add_utf8) F(hb_buffer_allocation_successful) F(hb_buffer_clear_contents) F(hb_buffer_create) \
    F(hb_buffer_destroy) F(hb_buffer_get_direction) F(hb_buffer_get_glyph_infos) \
    F(hb_buffer_get_glyph_positions) F(hb_buffer_guess_segment_properties) F(hb_buffer_set_direction) \
    F(hb_font_destroy) F(hb_font_set_scale) F(hb_ft_font_create_referenced) F(hb_ft_font_set_load_flags) \
    F(hb_ot_font_set_funcs) F(hb_script_to_iso15924_tag) F(hb_shape) F(hb_tag_to_string) \
    F(hb_unicode_funcs_get_default) F(hb_unicode_general_category) F(hb_unicode_script)
#define FONTCONFIG(F) \
    F(FcCharSetAddChar) F(FcCharSetCreate) F(FcCharSetDestroy) F(FcConfigSubstitute) F(FcDefaultSubstitute) \
    F(FcFontMatch) F(FcInit) F(FcLangSetAdd) F(FcLangSetCreate) F(FcLangSetDestroy) F(FcPatternAddCharSet) \
    F(FcPatternAddInteger) F(FcPatternAddLangSet) F(FcPatternAddString) F(FcPatternCreate) \
    F(FcPatternDestroy) F(FcPatternGetInteger) F(FcPatternGetMatrix) F(FcPatternGetString)
#define FREETYPE(F) \
    F(FT_Done_Face) F(FT_Done_FreeType) F(FT_Done_MM_Var) F(FT_Get_Char_Index) F(FT_Get_MM_Var) \
    F(FT_Get_Sfnt_Table) F(FT_Init_FreeType) F(FT_Load_Glyph) F(FT_Load_Sfnt_Table) F(FT_MulFix) \
    F(FT_New_Face) F(FT_New_Memory_Face) F(FT_Outline_Get_Bitmap) F(FT_Outline_Transform) \
    F(FT_Outline_Translate) F(FT_Render_Glyph) F(FT_Select_Size) F(FT_Set_Char_Size) F(FT_Set_Transform) \
    F(FT_Set_Var_Design_Coordinates)
#define DBUS(F) \
    F(dbus_address_escape_value) F(dbus_bus_add_match) F(dbus_bus_get_private) F(dbus_bus_get_unique_name) \
    F(dbus_bus_register) F(dbus_connection_close) F(dbus_connection_dispatch) F(dbus_connection_flush) \
    F(dbus_connection_get_is_connected) F(dbus_connection_get_outgoing_size) F(dbus_connection_get_unix_fd) \
    F(dbus_connection_has_messages_to_send) F(dbus_connection_open_private) F(dbus_connection_pop_message) \
    F(dbus_connection_read_write) F(dbus_connection_register_fallback) F(dbus_connection_send) \
    F(dbus_connection_send_with_reply_and_block) F(dbus_connection_set_exit_on_disconnect) \
    F(dbus_connection_unref) F(dbus_error_free) F(dbus_error_init) F(dbus_free) F(dbus_message_append_args) \
    F(dbus_message_get_args) F(dbus_message_get_interface) F(dbus_message_get_member) \
    F(dbus_message_get_no_reply) F(dbus_message_get_path) F(dbus_message_get_type) \
    F(dbus_message_has_signature) F(dbus_message_is_method_call) F(dbus_message_is_signal) \
    F(dbus_message_iter_append_basic) F(dbus_message_iter_close_container) F(dbus_message_iter_get_arg_type) \
    F(dbus_message_iter_get_basic) F(dbus_message_iter_get_element_type) F(dbus_message_iter_init) \
    F(dbus_message_iter_init_append) F(dbus_message_iter_next) F(dbus_message_iter_open_container) \
    F(dbus_message_iter_recurse) F(dbus_message_new_error) F(dbus_message_new_method_call) \
    F(dbus_message_new_method_return) F(dbus_message_new_signal) F(dbus_message_unref) \
    F(dbus_threads_init_default) F(dbus_validate_utf8)

// Every library, by the name its major version has.
#define LIBRARIES(L) \
    L(XCB, "libxcb.so.1") \
    L(XKB, "libxkbcommon.so.0") \
    L(RANDR, "libxcb-randr.so.0") \
    L(IMDKIT, "libxcb-imdkit.so.1") \
    L(XCURSOR, "libxcb-cursor.so.0") \
    L(WAYLAND, "libwayland-client.so.0") \
    L(WLCURSOR, "libwayland-cursor.so.0") \
    L(WGPU, "libwgpu_native.so") \
    L(HARFBUZZ, "libharfbuzz.so.0") \
    L(FONTCONFIG, "libfontconfig.so.1") \
    L(FREETYPE, "libfreetype.so.6") \
    L(DBUS, "libdbus-1.so.3")

// lazy_bind keeps the caller's arguments, in whichever registers they came, over the binding.
__asm__(
    ".text\n.type lazy_bind, @function\nlazy_bind:\n"
    "  pushq %rbp\n  movq %rsp, %rbp\n"
    "  pushq %rax\n  pushq %rdi\n  pushq %rsi\n  pushq %rdx\n  pushq %rcx\n  pushq %r8\n  pushq %r9\n  pushq %r10\n"
    "  subq $144, %rsp\n"
    "  movups %xmm0, (%rsp)\n  movups %xmm1, 16(%rsp)\n  movups %xmm2, 32(%rsp)\n  movups %xmm3, 48(%rsp)\n"
    "  movups %xmm4, 64(%rsp)\n  movups %xmm5, 80(%rsp)\n  movups %xmm6, 96(%rsp)\n  movups %xmm7, 112(%rsp)\n"
    "  movq %r11, 128(%rsp)\n"
    "  movq %r11, %rdi\n  call ui_lazy_open\n"
    "  movq 128(%rsp), %r11\n"
    "  movups (%rsp), %xmm0\n  movups 16(%rsp), %xmm1\n  movups 32(%rsp), %xmm2\n  movups 48(%rsp), %xmm3\n"
    "  movups 64(%rsp), %xmm4\n  movups 80(%rsp), %xmm5\n  movups 96(%rsp), %xmm6\n  movups 112(%rsp), %xmm7\n"
    "  addq $144, %rsp\n"
    "  popq %r10\n  popq %r9\n  popq %r8\n  popq %rcx\n  popq %rdx\n  popq %rsi\n  popq %rdi\n  popq %rax\n  popq %rbp\n"
    "  jmp *(%r11)\n.size lazy_bind, . - lazy_bind\n");

#define STUB(name) \
    __asm__(".pushsection .data.lazy,\"aw\",@progbits\n.balign 8\nlazy_" #name ": .quad 1f\n.popsection\n" \
            ".text\n.globl " #name "\n.type " #name ", @function\n" #name ":\n  jmp *lazy_" #name "(%rip)\n" \
            "1:  leaq lazy_" #name "(%rip), %r11\n  jmp lazy_bind\n.size " #name ", . - " #name "\n"); \
    extern _Atomic(void *) lazy_##name __attribute__((visibility("hidden")));
#define STUBS(list, so) list(STUB)
LIBRARIES(STUBS)

typedef struct { _Atomic(void *) *slot; const char *name; } Function;
#define FUNCTION(name) { &lazy_##name, #name },
#define FUNCTIONS(list, so) static const Function list##_functions[] = { list(FUNCTION) };
LIBRARIES(FUNCTIONS)

static const struct { const char *so; const Function *functions; size_t n; } libraries[] = {
#define LIBRARY(list, so) { so, list##_functions, sizeof(list##_functions) / sizeof(Function) },
    LIBRARIES(LIBRARY)
};

// Opens the library the function of 'slot' is in. Two threads may do it at once, to the same end.
__attribute__((used, visibility("hidden"))) void ui_lazy_open(_Atomic(void *) *slot) {
    for (size_t l = 0; l < sizeof(libraries) / sizeof(libraries[0]); l++) {
        const Function *f = libraries[l].functions;
        size_t n = libraries[l].n, at = 0;
        while (at < n && f[at].slot != slot) at++;
        if (at == n) continue;
        void *lib = dlopen(libraries[l].so, RTLD_LAZY | RTLD_LOCAL);
        if (!lib) {
            fprintf(stderr, "termy: %s\n", dlerror());
            _exit(1);
        }
        for (size_t i = 0; i < n; i++) {
            void *found = dlsym(lib, f[i].name);
            // An older library may lack one: that ends the program only when it is called.
            if (found) atomic_store_explicit(f[i].slot, found, memory_order_release);
            else if (i == at) {
                fprintf(stderr, "termy: %s has no %s\n", libraries[l].so, f[i].name);
                _exit(1);
            }
        }
        return;
    }
}
#endif
