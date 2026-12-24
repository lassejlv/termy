/* Cross-platform stub for `pkg/ui_desktop` on Linux and Windows. */
#include "desktop_abi.h"

#include <stddef.h>

static void stub_clear_out(uint64_t *out_token, uint64_t *out_len) {
    if (out_token != NULL) *out_token = 0;
    if (out_len != NULL) *out_len = 0;
}

int32_t blood_ui_desktop_open_files(
    const uint8_t *title, uint64_t title_len,
    const uint8_t *prompt, uint64_t prompt_len,
    const uint8_t *dir, uint64_t dir_len,
    const uint8_t *exts_nl, uint64_t exts_nl_len,
    uint32_t flags,
    uint64_t *out_token,
    uint64_t *out_len
) {
    (void)title; (void)title_len;
    (void)prompt; (void)prompt_len;
    (void)dir; (void)dir_len;
    (void)exts_nl; (void)exts_nl_len;
    (void)flags;
    stub_clear_out(out_token, out_len);
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_save_file(
    const uint8_t *title, uint64_t title_len,
    const uint8_t *prompt, uint64_t prompt_len,
    const uint8_t *dir, uint64_t dir_len,
    const uint8_t *default_name, uint64_t default_name_len,
    const uint8_t *exts_nl, uint64_t exts_nl_len,
    uint64_t *out_token,
    uint64_t *out_len
) {
    (void)title; (void)title_len;
    (void)prompt; (void)prompt_len;
    (void)dir; (void)dir_len;
    (void)default_name; (void)default_name_len;
    (void)exts_nl; (void)exts_nl_len;
    stub_clear_out(out_token, out_len);
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

uint64_t blood_ui_desktop_result_copy(uint64_t token, uint8_t *out, uint64_t out_cap) {
    (void)token;
    (void)out;
    (void)out_cap;
    return 0;
}

void blood_ui_desktop_result_free(uint64_t token) {
    (void)token;
}

int32_t blood_ui_desktop_set_dock_badge(uint32_t has_label, const uint8_t *label, uint64_t label_len) {
    (void)has_label;
    (void)label;
    (void)label_len;
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_open_url(const uint8_t *url, uint64_t url_len) {
    (void)url;
    (void)url_len;
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_reveal_file(const uint8_t *path, uint64_t path_len) {
    (void)path;
    (void)path_len;
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_notify(
    const uint8_t *title, uint64_t title_len,
    const uint8_t *body, uint64_t body_len,
    uint32_t has_subtitle, const uint8_t *subtitle, uint64_t subtitle_len,
    uint32_t has_identifier, const uint8_t *identifier, uint64_t identifier_len
) {
    (void)title; (void)title_len;
    (void)body; (void)body_len;
    (void)has_subtitle; (void)subtitle; (void)subtitle_len;
    (void)has_identifier; (void)identifier; (void)identifier_len;
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_notify_with(
    const uint8_t *title, uint64_t title_len,
    const uint8_t *body, uint64_t body_len,
    uint32_t has_subtitle, const uint8_t *subtitle, uint64_t subtitle_len,
    uint32_t has_identifier, const uint8_t *identifier, uint64_t identifier_len,
    uint32_t sound, const uint8_t *actions, uint64_t actions_len
) {
    (void)sound; (void)actions; (void)actions_len;
    return blood_ui_desktop_notify(title, title_len, body, body_len, has_subtitle, subtitle, subtitle_len,
        has_identifier, identifier, identifier_len);
}

int32_t blood_ui_desktop_dismiss_notification(const uint8_t *identifier, uint64_t identifier_len) {
    (void)identifier;
    (void)identifier_len;
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_poll_notification_click(uint64_t *out_token, uint64_t *out_len) {
    stub_clear_out(out_token, out_len);
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_clipboard_read_files(uint64_t *out_token, uint64_t *out_len) {
    stub_clear_out(out_token, out_len);
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_clipboard_write_files(const uint8_t *paths_nul, uint64_t paths_nul_len) {
    (void)paths_nul;
    (void)paths_nul_len;
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_clipboard_read_png(uint64_t *out_token, uint64_t *out_len) {
    stub_clear_out(out_token, out_len);
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}

int32_t blood_ui_desktop_clipboard_write_png(const uint8_t *png, uint64_t png_len) {
    (void)png;
    (void)png_len;
    return BLOOD_DESKTOP_ERR_UNSUPPORTED;
}
