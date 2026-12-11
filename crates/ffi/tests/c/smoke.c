/* End-to-end check of the C ABI from C: terminal, rendering, input, config, session,
 * selection, protocols.
 * Built and run by tests/c_abi.rs; prints "smoke: ok" on success. */
#define _POSIX_C_SOURCE 200809L

#include <stdatomic.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "termy.h"

#define CHECK(cond)                                                                  \
  do {                                                                               \
    if (!(cond)) {                                                                   \
      fprintf(stderr, "%s:%d: CHECK(%s) failed (last error: %s)\n", __FILE__, __LINE__, \
              #cond, termy_last_error_message());                                    \
      return 1;                                                                      \
    }                                                                                \
  } while (0)

#define FEED(t, s) CHECK(termy_terminal_feed((t), (const uint8_t *)(s), strlen(s)) == TERMY_OK)

static int bytes_eq(const void *p, size_t len, const char *want) {
  return len == strlen(want) && (len == 0 || memcmp(p, want, len) == 0);
}

static int test_snapshot(void) {
  CHECK(termy_snapshot_version() == TERMY_SNAPSHOT_VERSION);
  termy_terminal_t *t = termy_terminal_new(20, 3, 100);
  CHECK(t != NULL);
  FEED(t, "\x1b[31mA\xe4\xb8");
  size_t len = 0;
  CHECK(termy_terminal_snapshot(t, NULL, 0, &len) == TERMY_ERR_BUFFER_TOO_SMALL);
  uint8_t *bytes = malloc(len);
  CHECK(bytes && termy_terminal_snapshot(t, bytes, len, &len) == TERMY_OK);
  termy_terminal_free(t);
  t = termy_terminal_new(5, 1, 0);
  CHECK(termy_terminal_restore(t, bytes, len - 1) == TERMY_ERR_INVALID);
  CHECK(termy_terminal_cols(t) == 5);
  CHECK(termy_terminal_restore(t, bytes, len) == TERMY_OK);
  free(bytes);
  FEED(t, "\xad");
  termy_row_t row;
  CHECK(termy_terminal_row(t, 0, &row) == TERMY_OK);
  CHECK(row.cols == 20 && row.len == 3 && row.cells[1].content == 0x4e2d);
  CHECK(TERMY_CELL_STYLE(row.cells[1]) == TERMY_CELL_STYLE(row.cells[0]));
  termy_terminal_free(t);
  return 0;
}

static int test_terminal(void) {
  termy_terminal_t *t = termy_terminal_new(20, 3, 100);
  CHECK(t != NULL);
  CHECK(termy_terminal_new(0, 3, 0) == NULL);
  CHECK(termy_terminal_cols(t) == 20 && termy_terminal_rows(t) == 3);

  FEED(t, "\x1b[1;31mred\x1b[0m \x1b[38;2;1;2;3mrgb\x1b[0m\r\n");
  FEED(t, "\xe4\xb8\xad" "e\xcc\x81" "\x1b]2;hello\x07\x07");

  termy_row_t row;
  CHECK(termy_terminal_row(t, 0, &row) == TERMY_OK);
  CHECK(row.len == 7 && row.cols == 20 && !row.wrapped);
  CHECK(row.cells[0].content == 'r' && row.cells[3].content == ' ');
  termy_style_t style;
  CHECK(termy_terminal_style(t, TERMY_CELL_STYLE(row.cells[0]), &style) == TERMY_OK);
  CHECK(style.attrs == TERMY_ATTR_BOLD);
  CHECK(style.fg.tag == TERMY_COLOR_INDEXED && style.fg.index == 1);
  CHECK(style.fg.rgb.r == 0xcd && style.fg.rgb.g == 0 && style.fg.rgb.b == 0);
  CHECK(termy_terminal_style(t, TERMY_CELL_STYLE(row.cells[4]), &style) == TERMY_OK);
  CHECK(style.fg.tag == TERMY_COLOR_RGB && style.fg.rgb.r == 1 && style.fg.rgb.b == 3);
  CHECK(style.bg.tag == TERMY_COLOR_DEFAULT);
  CHECK(termy_terminal_row(t, 3, &row) == TERMY_ERR_INVALID);

  CHECK(termy_terminal_row(t, 1, &row) == TERMY_OK);
  CHECK(row.cells[0].content == 0x4e2d && row.cells[0].flags == TERMY_CELL_WIDE);
  CHECK(row.cells[1].flags == TERMY_CELL_WIDE_SPACER);
  CHECK(row.cells[2].flags & TERMY_CELL_GRAPHEME);
  const char *cluster;
  size_t cluster_len;
  CHECK(termy_terminal_grapheme(t, row.cells[2], &cluster, &cluster_len) == TERMY_OK);
  CHECK(bytes_eq(cluster, cluster_len, "e\xcc\x81"));

  termy_run_t runs[8];
  uint8_t text[64];
  size_t n_runs, n_text;
  CHECK(termy_terminal_row_runs(t, 0, runs, 8, &n_runs, text, sizeof text, &n_text) == TERMY_OK);
  CHECK(n_runs == 3 && bytes_eq(text, n_text, "red rgb"));
  CHECK(runs[2].col == 4 && runs[2].width == 3 && runs[2].text_offset == 4);
  CHECK(termy_terminal_row_runs(t, 0, runs, 1, &n_runs, text, 64, &n_text) ==
        TERMY_ERR_BUFFER_TOO_SMALL);

  size_t title_len;
  const char *title = termy_terminal_title(t, &title_len);
  CHECK(bytes_eq(title, title_len, "hello"));
  termy_event_t ev;
  CHECK(termy_terminal_next_event(t, &ev) && ev.kind == TERMY_EVENT_TITLE);
  CHECK(bytes_eq(ev.data, ev.len, "hello"));
  CHECK(termy_terminal_next_event(t, &ev) && ev.kind == TERMY_EVENT_BELL);
  CHECK(!termy_terminal_next_event(t, &ev));

  termy_cursor_t cursor;
  CHECK(termy_terminal_cursor(t, &cursor) == TERMY_OK);
  CHECK(cursor.x == 3 && cursor.y == 1 && cursor.visible && cursor.shape == TERMY_CURSOR_BLOCK);

  FEED(t, "\x1b[6n");
  uint8_t reply[32];
  size_t reply_len;
  CHECK(termy_terminal_read_output(t, reply, sizeof reply, &reply_len) == TERMY_OK);
  CHECK(bytes_eq(reply, reply_len, "\x1b[2;4R"));

  CHECK(termy_terminal_clear_damage(t) == TERMY_OK);
  FEED(t, "\x1b[3;1Hz");
  uint16_t dirty[3];
  CHECK(termy_terminal_dirty_rows(t, dirty, 3) == 1 && dirty[0] == 2);

  termy_palette_t palette;
  CHECK(termy_terminal_palette(t, &palette) == TERMY_OK);
  palette.colors[1] = (termy_rgb_t){1, 2, 3};
  CHECK(termy_terminal_set_palette(t, &palette) == TERMY_OK);
  CHECK(termy_terminal_row(t, 0, &row) == TERMY_OK);
  CHECK(termy_terminal_style(t, TERMY_CELL_STYLE(row.cells[0]), &style) == TERMY_OK);
  CHECK(style.fg.rgb.r == 1 && style.fg.rgb.g == 2 && style.fg.rgb.b == 3);

  CHECK(termy_terminal_feed(NULL, (const uint8_t *)"x", 1) == TERMY_ERR_NULL);
  CHECK(termy_terminal_cursor(t, NULL) == TERMY_ERR_NULL);
  termy_terminal_free(t);
  termy_terminal_free(NULL);
  return 0;
}

static int test_input(void) {
  termy_input_modes_t modes;
  memset(&modes, 0, sizeof modes);
  uint8_t buf[32];
  size_t len;

  termy_key_event_t key;
  memset(&key, 0, sizeof key);
  key.key = TERMY_KEY_ENTER;
  CHECK(termy_encode_key(&key, &modes, buf, sizeof buf, &len) == TERMY_OK);
  CHECK(bytes_eq(buf, len, "\r"));
  key.key = TERMY_KEY_CHAR;
  key.codepoint = 'c';
  key.mods = TERMY_MOD_CTRL;
  CHECK(termy_encode_key(&key, &modes, buf, sizeof buf, &len) == TERMY_OK);
  CHECK(bytes_eq(buf, len, "\x03"));
  key.key = TERMY_KEY_UP;
  key.mods = 0;
  modes.app_cursor = true;
  CHECK(termy_encode_key(&key, &modes, buf, sizeof buf, &len) == TERMY_OK);
  CHECK(bytes_eq(buf, len, "\x1bOA"));
  key.key = TERMY_KEY_F(12);
  key.mods = TERMY_MOD_SHIFT;
  CHECK(termy_encode_key(&key, &modes, buf, 2, &len) == TERMY_ERR_BUFFER_TOO_SMALL && len == 7);
  key.key = 9999;
  CHECK(termy_encode_key(&key, &modes, buf, sizeof buf, &len) == TERMY_ERR_INVALID);

  termy_mouse_event_t mouse = {TERMY_MOUSE_PRESS, TERMY_MOUSE_BUTTON_LEFT, 0, 4, 1, false, 0, 0};
  CHECK(termy_encode_mouse(&mouse, &modes, buf, sizeof buf, &len) == TERMY_OK && len == 0);
  modes.mouse = TERMY_MOUSE_MODE_NORMAL;
  modes.mouse_encoding = TERMY_MOUSE_ENCODING_SGR;
  CHECK(termy_encode_mouse(&mouse, &modes, buf, sizeof buf, &len) == TERMY_OK);
  CHECK(bytes_eq(buf, len, "\x1b[<0;5;2M"));
  modes.mouse = TERMY_MOUSE_MODE_ANY_EVENT;
  modes.mouse_encoding = TERMY_MOUSE_ENCODING_SGR_PIXELS;
  termy_mouse_tracker_t tracker = {false, 0, 0};
  termy_mouse_event_t motion = {TERMY_MOUSE_MOTION, TERMY_MOUSE_BUTTON_NONE, 0, 4, 1, true, 37, 18};
  CHECK(termy_encode_mouse_tracked(&tracker, &motion, &modes, buf, sizeof buf, &len) == TERMY_OK);
  CHECK(bytes_eq(buf, len, "\x1b[<35;37;18M"));
  CHECK(termy_encode_mouse_tracked(&tracker, &motion, &modes, buf, sizeof buf, &len) == TERMY_OK &&
        len == 0);
  modes.mouse = TERMY_MOUSE_MODE_NONE;
  modes.alt_screen = true;
  modes.alternate_scroll = true;
  CHECK(termy_encode_scroll(1, &modes, buf, sizeof buf, &len) == TERMY_OK);
  CHECK(bytes_eq(buf, len, "\x1bOA"));
  modes.alt_screen = false;

  modes.bracketed_paste = true;
  CHECK(termy_encode_paste("a\nb", 3, &modes, buf, sizeof buf, &len) == TERMY_OK);
  CHECK(bytes_eq(buf, len, "\x1b[200~a\rb\x1b[201~"));
  CHECK(termy_encode_focus(true, &modes, buf, sizeof buf, &len) == TERMY_OK && len == 0);
  return 0;
}

static int test_config(void) {
  const char *src =
      "[font]\nsize = 16\nbogus = 1\nfamily = \"JetBrains Mono\"\n[theme]\nforeground = \"#ff0000\"\n";
  termy_config_t *config;
  CHECK(termy_config_parse(src, strlen(src), &config) == TERMY_OK);
  termy_font_config_t font;
  CHECK(termy_config_font(config, &font) == TERMY_OK);
  CHECK(font.size == 16.0f && bytes_eq(font.family, font.family_len, "JetBrains Mono"));
  CHECK(termy_config_warning_count(config) == 1);
  termy_config_warning_t warning;
  CHECK(termy_config_warning(config, 0, &warning) == TERMY_OK && warning.line == 3);
  termy_theme_t theme;
  CHECK(termy_config_theme(config, &theme) == TERMY_OK);
  CHECK(theme.foreground.r == 0xff && theme.foreground.g == 0);

  termy_terminal_t *t = termy_terminal_new_with_config(config, 10, 2);
  termy_config_free(config);
  CHECK(t != NULL);
  termy_style_t style;
  CHECK(termy_terminal_style(t, 0, &style) == TERMY_OK && style.fg.rgb.r == 0xff);
  termy_terminal_free(t);

  CHECK(termy_config_parse("[font", 5, &config) == TERMY_ERR_PARSE && config == NULL);
  CHECK(strstr(termy_last_error_message(), "1:") != NULL);
  return 0;
}

static atomic_int wakes;

static void on_wake(void *userdata) {
  (void)userdata;
  atomic_fetch_add(&wakes, 1);
}

struct capture {
  uint8_t text[256];
  size_t len;
  termy_result_t rc;
};

static void read_screen(termy_terminal_t *t, void *userdata) {
  struct capture *c = userdata;
  c->rc = termy_terminal_text(t, c->text, sizeof c->text, &c->len);
}

static void sleep_ms(long ms) {
  struct timespec ts = {0, ms * 1000000L};
  nanosleep(&ts, NULL);
}

static int test_session(void) {
  const char *args[] = {"-c", "printf hi"};
  termy_session_options_t opts;
  memset(&opts, 0, sizeof opts);
  opts.cols = 20;
  opts.rows = 3;
  opts.program = "/bin/sh";
  opts.args = args;
  opts.args_len = 2;

  termy_session_t *s;
  CHECK(termy_session_new(NULL, &opts, on_wake, NULL, &s) == TERMY_OK && s != NULL);
  for (int i = 0; i < 2000 && (atomic_load(&wakes) == 0 || termy_session_is_alive(s)); i++)
    sleep_ms(5);
  CHECK(atomic_load(&wakes) > 0);
  CHECK(!termy_session_is_alive(s));

  struct capture capture = {{0}, 0, 99};
  CHECK(termy_session_with_terminal(s, read_screen, &capture) == TERMY_OK);
  CHECK(capture.rc == TERMY_OK && bytes_eq(capture.text, capture.len, "hi"));
  termy_exit_status_t status;
  CHECK(termy_session_exit_status(s, &status) == TERMY_OK);
  CHECK(status.exited && status.code == 0 && status.signal == 0);
  termy_session_free(s);

  opts.cols = 0;
  CHECK(termy_session_new(NULL, &opts, NULL, NULL, &s) == TERMY_ERR_INVALID && s == NULL);
  return 0;
}

static int test_selection(void) {
  termy_terminal_t *t = termy_terminal_new(10, 3, 100);
  CHECK(t != NULL);
  FEED(t, "say hello wonderful\r\n\xe6\xbc\xa2\xe5\xad\x97 x,y");
  /* Row 0 "say hello " wraps onto row 1 "wonderful"; row 2 holds two wide characters. */
  uint64_t top = termy_terminal_viewport_line(t, 0);
  CHECK(termy_selection_mode(t) == TERMY_SELECTION_NONE);
  CHECK(termy_selection_start(t, top, 4, TERMY_SELECTION_WORD) == TERMY_OK);
  CHECK(termy_selection_mode(t) == TERMY_SELECTION_WORD);
  uint8_t text[64];
  size_t len;
  CHECK(termy_selection_text(t, text, sizeof text, &len) == TERMY_OK);
  CHECK(bytes_eq(text, len, "hello"));
  CHECK(termy_selection_start(t, top + 1, 2, TERMY_SELECTION_LINE) == TERMY_OK);
  CHECK(termy_selection_text(t, text, sizeof text, &len) == TERMY_OK);
  CHECK(bytes_eq(text, len, "say hello wonderful"));
  CHECK(termy_selection_text(t, text, 3, &len) == TERMY_ERR_BUFFER_TOO_SMALL && len == 19);

  CHECK(termy_selection_start(t, top + 1, 6, TERMY_SELECTION_SIMPLE) == TERMY_OK);
  termy_point_t a, b;
  CHECK(termy_selection_range(t, &a, &b) == TERMY_ERR_NOT_FOUND);
  CHECK(termy_selection_update(t, top + 2, 1) == TERMY_OK);
  CHECK(termy_selection_range(t, &a, &b) == TERMY_OK);
  CHECK(a.line == top + 1 && a.col == 6 && b.line == top + 2 && b.col == 1);
  CHECK(termy_selection_contains(t, top + 2, 0) && !termy_selection_contains(t, top + 2, 2));
  CHECK(termy_selection_text(t, text, sizeof text, &len) == TERMY_OK);
  CHECK(bytes_eq(text, len, "ful\n\xe6\xbc\xa2"));

  CHECK(termy_selection_set_word_separators(t, ",", 1) == TERMY_OK);
  CHECK(termy_selection_start(t, top + 2, 5, TERMY_SELECTION_WORD) == TERMY_OK);
  CHECK(termy_selection_text(t, text, sizeof text, &len) == TERMY_OK);
  CHECK(bytes_eq(text, len, "x"));
  CHECK(termy_selection_start(t, top, 0, TERMY_SELECTION_BLOCK) == TERMY_OK);
  CHECK(termy_selection_update(t, top + 1, 2) == TERMY_OK);
  CHECK(termy_selection_text(t, text, sizeof text, &len) == TERMY_OK);
  CHECK(bytes_eq(text, len, "say\nwon"));
  CHECK(termy_selection_start(t, top, 0, 99) == TERMY_ERR_INVALID);

  CHECK(termy_selection_clear(t) == TERMY_OK);
  CHECK(termy_selection_mode(t) == TERMY_SELECTION_NONE);
  CHECK(termy_selection_text(t, text, sizeof text, &len) == TERMY_OK && len == 0);
  termy_terminal_free(t);
  return 0;
}

static int test_bidi(void) {
  termy_terminal_t *t = termy_terminal_new(6, 2, 100);
  CHECK(t != NULL);
  FEED(t, "\x1b[2 kab \xd7\x90");
  uint16_t logical[6];
  uint8_t flags[6];
  bool rtl = false;
  CHECK(termy_terminal_visual_row(t, 0, logical, flags, 6, &rtl) == TERMY_OK && rtl);
  /* Right to left: erased 5 and 4 on the left, then alef (3), the space, "ab" (0 1). */
  CHECK(logical[0] == 5 && logical[1] == 4 && logical[2] == 3 && logical[3] == 2);
  CHECK(logical[4] == 0 && logical[5] == 1);
  CHECK((flags[3] & TERMY_VISUAL_RTL) && !(flags[0] & TERMY_VISUAL_RTL));
  /* A paragraph keeps the modes it was written under: the row below never got SCP 2. */
  CHECK(termy_terminal_visual_row(t, 1, logical, flags, 6, &rtl) == TERMY_ERR_NOT_FOUND);
  CHECK(termy_bidi_mirror('[') == ']');
  termy_terminal_free(t);
  return 0;
}

static int test_detect(void) {
  termy_terminal_t *t = termy_terminal_new(40, 3, 100);
  CHECK(t != NULL);
  FEED(t, "\x1b]7;file://h/w\x07see src/main.rs:10:5 or https://termy.dev");
  uint64_t top = termy_terminal_viewport_line(t, 0);
  termy_detected_t d;
  uint8_t buf[128];
  size_t len;
  CHECK(termy_detect_at(t, top, 6, TERMY_DETECT_URLS | TERMY_DETECT_PATHS, &d, buf, sizeof buf,
                        &len) == TERMY_OK);
  CHECK(d.kind == TERMY_DETECTED_PATH && d.start.col == 4 && d.end.col == 19);
  CHECK(d.line == 10 && d.column == 5);
  static const char want[] = "src/main.rs\0/w/src/main.rs";
  CHECK(len == sizeof want && memcmp(buf, want, len) == 0);
  termy_detected_t all[4];
  size_t count;
  CHECK(termy_detect_viewport(t, TERMY_DETECT_URLS, all, 4, &count) == TERMY_OK && count == 1);
  CHECK(all[0].kind == TERMY_DETECTED_URL && all[0].start.col == 24);
  termy_terminal_free(t);
  return 0;
}

static int test_protocols(void) {
  termy_terminal_t *t = termy_terminal_new(20, 3, 100);
  CHECK(t != NULL);
  termy_event_t ev;
  FEED(t, "\x1b]7501;state=working:app=make:progress=7:msg=YnVpbGRpbmc=\x1b\\");
  CHECK(termy_terminal_next_event(t, &ev) && ev.kind == TERMY_EVENT_PROGRAM_STATUS);
  CHECK(termy_terminal_status_count(t) == 1);
  termy_status_record_t rec;
  CHECK(termy_terminal_status_record(t, 0, &rec) == TERMY_OK);
  CHECK(rec.state == TERMY_STATUS_WORKING && rec.progress == 7 && rec.id_len == 0);
  CHECK(bytes_eq(rec.app, rec.app_len, "make") && bytes_eq(rec.msg, rec.msg_len, "building"));
  CHECK(termy_terminal_status_record(t, 1, &rec) == TERMY_ERR_NOT_FOUND);
  CHECK(termy_terminal_program_exited(t) == TERMY_OK && termy_terminal_status_count(t) == 0);

  FEED(t, "\x1b]9;4;1;42\x1b\\\x1b]22;pointer\x1b\\");
  termy_progress_state_t progress;
  uint8_t value;
  CHECK(termy_terminal_progress(t, &progress, &value) == TERMY_OK);
  CHECK(progress == TERMY_PROGRESS_NORMAL && value == 42);
  const char *shape;
  size_t shape_len;
  CHECK(termy_terminal_pointer_shape(t, &shape, &shape_len) == TERMY_OK);
  CHECK(bytes_eq(shape, shape_len, "pointer"));

  termy_rgb_t rgb;
  CHECK(termy_terminal_color(t, TERMY_COLOR_SELECTION_BACKGROUND, &rgb) == TERMY_ERR_NOT_FOUND);
  FEED(t, "\x1b]17;rgb:10/20/30\x1b\\");
  CHECK(termy_terminal_color(t, TERMY_COLOR_SELECTION_BACKGROUND, &rgb) == TERMY_OK);
  CHECK(rgb.r == 0x10 && rgb.g == 0x20 && rgb.b == 0x30);
  CHECK(termy_terminal_color(t, 99, &rgb) == TERMY_ERR_INVALID);

  CHECK(termy_terminal_set_color_scheme(t, TERMY_COLOR_SCHEME_LIGHT) == TERMY_OK);
  CHECK(termy_terminal_color_scheme(t) == TERMY_COLOR_SCHEME_LIGHT);
  uint8_t reply[128];
  size_t reply_len;
  FEED(t, "\x1b[?996n");
  CHECK(termy_terminal_read_output(t, reply, sizeof reply, &reply_len) == TERMY_OK);
  CHECK(bytes_eq(reply, reply_len, "\x1b[?997;2n"));

  while (termy_terminal_next_event(t, &ev)) {
  }
  FEED(t, "\x1b]99;i=job:u=2:a=report;Done\x1b\\");
  CHECK(termy_terminal_next_event(t, &ev) && ev.kind == TERMY_EVENT_DESKTOP_NOTIFICATION);
  CHECK(bytes_eq(ev.data, ev.len, "Done"));
  termy_desktop_notification_t n;
  CHECK(termy_terminal_event_notification(t, &n) == TERMY_OK);
  CHECK(bytes_eq(n.id.ptr, n.id.len, "job") && bytes_eq(n.title.ptr, n.title.len, "Done"));
  CHECK(n.urgency == TERMY_URGENCY_CRITICAL && n.occasion == TERMY_OCCASION_ALWAYS);
  CHECK(n.report && n.expires_ms == -1 && n.sound.ptr == NULL);
  CHECK(termy_terminal_notification_activated(t, "job", 3, -1) == TERMY_OK);
  CHECK(termy_terminal_read_output(t, reply, sizeof reply, &reply_len) == TERMY_OK);
  CHECK(bytes_eq(reply, reply_len, "\x1b]99;i=job;\x1b\\"));

  FEED(t, "\x1b]133;A;cl=line\x07$ \x1b]133;B\x07ls -l");
  CHECK(termy_terminal_at_prompt(t));
  uint64_t line;
  CHECK(termy_terminal_prompt_line(t, -1, false, &line) == TERMY_OK);
  termy_shell_marks_t marks;
  int32_t exit_status;
  CHECK(termy_terminal_line_marks(t, line, &marks, &exit_status) == TERMY_OK);
  CHECK(marks == (TERMY_MARK_PROMPT | TERMY_MARK_INPUT) && exit_status == -1);
  CHECK(termy_terminal_click_prompt(t, line, 2));
  CHECK(termy_terminal_read_output(t, reply, sizeof reply, &reply_len) == TERMY_OK);
  CHECK(bytes_eq(reply, reply_len, "\x1b[D\x1b[D\x1b[D\x1b[D\x1b[D"));
  FEED(t, "\r\n\x1b]133;C;cmdline_url=ls%20-l\x07");
  const char *command;
  size_t command_len;
  CHECK(termy_terminal_command_line(t, &command, &command_len) == TERMY_OK);
  CHECK(bytes_eq(command, command_len, "ls -l") && !termy_terminal_at_prompt(t));
  termy_command_t cmd;
  CHECK(termy_terminal_last_command(t, &cmd) == TERMY_OK);
  CHECK(cmd.prompt == (int64_t)line && !cmd.finished && cmd.exit_status == -1);

  termy_security_policy_t policy;
  CHECK(termy_terminal_security_policy(t, &policy) == TERMY_OK && !policy.allow_title_report);
  FEED(t, "\x1b[21t\x1b[5t");
  CHECK(termy_terminal_read_output(t, reply, sizeof reply, &reply_len) == TERMY_OK);
  CHECK(bytes_eq(reply, reply_len, "\x1b]l\x1b\\"));
  while (termy_terminal_next_event(t, &ev) && ev.kind != TERMY_EVENT_WINDOW_OP) {
  }
  termy_window_op_t op;
  CHECK(termy_terminal_event_window_op(t, &op) == TERMY_OK && op.kind == TERMY_WINDOW_RAISE);
  termy_window_state_t window = {.iconified = true};
  CHECK(termy_terminal_set_window_state(t, &window) == TERMY_OK);
  FEED(t, "\x1b[11t");
  CHECK(termy_terminal_read_output(t, reply, sizeof reply, &reply_len) == TERMY_OK);
  CHECK(bytes_eq(reply, reply_len, "\x1b[2t"));
  termy_terminal_free(t);
  return 0;
}

static int test_images(void) {
  termy_terminal_t *t = termy_terminal_new(20, 5, 100);
  CHECK(t != NULL);
  CHECK(termy_terminal_set_cell_pixel_size(t, 10, 20) == TERMY_OK);
  CHECK(termy_image_count(t) == 0 && termy_image_placements(t, NULL, 0) == 0);
  uint64_t generation = termy_image_generation(t);
  /* kitty: two RGB pixels, red and green, as image 7 */
  FEED(t, "\x1b_Ga=T,f=24,s=2,v=1,i=7;/wAAAP8A\x1b\\");
  uint8_t reply[64];
  size_t reply_len;
  CHECK(termy_terminal_read_output(t, reply, sizeof reply, &reply_len) == TERMY_OK);
  CHECK(bytes_eq(reply, reply_len, "\x1b_Gi=7;OK\x1b\\"));
  CHECK(termy_image_count(t) == 1 && termy_image_generation(t) != generation);
  termy_placement_t pl[4];
  CHECK(termy_image_placements(t, pl, 4) == 1);
  CHECK(pl[0].id == 7 && pl[0].placement == 0 && pl[0].x == 0 && pl[0].y == 0);
  CHECK(pl[0].cols == 1 && pl[0].rows == 1 && pl[0].z == 0);
  CHECK(pl[0].dest[0] == 0 && pl[0].dest[2] == 2 && pl[0].dest[3] == 1);
  CHECK(pl[0].src[0] == 0 && pl[0].src[2] == 2 && pl[0].src[3] == 1);
  termy_image_t img;
  CHECK(termy_image_get(t, pl[0].image, &img) == TERMY_OK);
  CHECK(img.id == pl[0].image && img.width == 2 && img.height == 1 && img.len == 8);
  static const uint8_t red_green[] = {0xff, 0, 0, 0xff, 0, 0xff, 0, 0xff};
  CHECK(memcmp(img.rgba, red_green, sizeof red_green) == 0);
  CHECK(termy_image_get(t, pl[0].image + 1000, &img) == TERMY_ERR_NOT_FOUND);
  /* sixel: one column of six blue pixels, transparent background */
  FEED(t, "\x1bP0;1q#1;2;0;0;100#1~\x1b\\");
  CHECK(termy_image_placements(t, NULL, 0) == 2 && termy_image_placements(t, pl, 4) == 2);
  CHECK(pl[1].id == 0 && termy_image_get(t, pl[1].image, &img) == TERMY_OK);
  static const uint8_t blue[] = {0, 0, 0xff, 0xff};
  CHECK(img.width == 1 && img.height == 6 && memcmp(img.rgba, blue, 4) == 0);
  /* animation: a second frame, shown 30 ms after the first, then 50 ms */
  uint64_t wake = 0;
  FEED(t, "\x1b_Ga=f,i=7,f=24,s=2,v=1,z=50,q=2;AAD//wAA\x1b\\");
  FEED(t, "\x1b_Ga=a,i=7,r=1,z=30\x1b\\\x1b_Ga=a,i=7,s=3,v=1\x1b\\");
  CHECK(termy_image_placements(t, pl, 4) == 2);
  uint32_t version = 0;
  for (size_t i = 0; i < 2; i++)
    if (pl[i].id == 7 && termy_image_get(t, pl[i].image, &img) == TERMY_OK) version = img.version;
  CHECK(termy_image_animate(t, 1000, &wake) && wake == 30);
  CHECK(termy_image_animate(t, 1030, &wake) && wake == 50);
  CHECK(termy_image_placements(t, pl, 4) == 2);
  for (size_t i = 0; i < 2; i++) {
    if (pl[i].id != 7) continue;
    CHECK(termy_image_get(t, pl[i].image, &img) == TERMY_OK && img.version != version);
    CHECK(memcmp(img.rgba, blue, 4) == 0);
  }
  /* ED 2 clears the screen's placements and frees the images they showed */
  FEED(t, "\x1b[2J");
  CHECK(termy_image_count(t) == 0 && !termy_image_animate(t, 2000, &wake));
  termy_terminal_free(t);
  return 0;
}

static int test_search(void) {
  termy_terminal_t *t = termy_terminal_new(12, 3, 100);
  CHECK(t != NULL);
  FEED(t, "say hello wonderful\r\nERR 404 err");
  /* Row 0 "say hello wo" wraps onto row 1 "nderful". */
  termy_query_t *q = NULL;
  CHECK(termy_search_query_new("won\\w+", 6, TERMY_SEARCH_CASE_SMART, true, &q, NULL) == TERMY_OK);
  termy_match_t m;
  CHECK(termy_search_next(t, q, NULL, TERMY_SEARCH_FORWARD, &m) == TERMY_OK);
  CHECK(m.start.line == 0 && m.start.col == 10 && m.end.line == 1 && m.end.col == 6);
  CHECK(termy_search_next(t, q, &m.start, TERMY_SEARCH_FORWARD, &m) == TERMY_ERR_NOT_FOUND);
  termy_search_query_free(q);

  CHECK(termy_search_query_new("err", 3, TERMY_SEARCH_CASE_SMART, false, &q, NULL) == TERMY_OK);
  termy_match_t all[4];
  size_t n = 0;
  CHECK(termy_search_all(t, q, all, 4, &n) == TERMY_OK && n == 2);
  CHECK(all[0].start.col == 0 && all[1].start.col == 8);
  termy_search_query_free(q);

  size_t pos = 0;
  CHECK(termy_search_query_new("a{3,1}", 6, TERMY_SEARCH_CASE_SMART, true, &q, &pos) == TERMY_ERR_PARSE);
  CHECK(q == NULL && pos == 1);
  uint64_t first, end;
  CHECK(termy_terminal_lines(t, &first, &end) == TERMY_OK && first == 0 && end == 3);
  termy_terminal_free(t);
  return 0;
}

int main(void) {
  if (test_snapshot()) return 1;
#ifdef SIGPIPE
  /* Exercise session cleanup as a C host with the default signal disposition. */
  CHECK(signal(SIGPIPE, SIG_DFL) != SIG_ERR);
#endif
  if (termy_abi_version() != TERMY_ABI_VERSION) return 1;
  if (test_terminal() || test_input() || test_config() || test_session() || test_selection() ||
      test_search() || test_detect() || test_bidi() || test_protocols() || test_images())
    return 1;
  printf("smoke: ok\n");
  return 0;
}
