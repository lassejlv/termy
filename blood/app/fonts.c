// The Symbols Nerd Font (MIT: SymbolsNerdFontMono-LICENSE.txt), in the binary. tools/embed.py copies it here.
#include <stdint.h>

extern uint64_t blood_ui_add_font(const uint8_t *data, uint64_t len);

static const uint8_t symbols[] = {
#embed "assets/SymbolsNerdFontMono-Regular.ttf"
};

uint64_t termy_app_add_symbols(void) {
    return blood_ui_add_font(symbols, sizeof(symbols));
}

/* A window is about to open. The Linux host has much to look up first, and starts at once. */
#ifdef __linux__
extern void blood_ui_warm(void);
extern void blood_ui_warm_font(const uint8_t *spec, uint64_t len);
void termy_app_warm(void) { blood_ui_warm(); }
void termy_app_warm_font(const uint8_t *spec, uint64_t len) { blood_ui_warm_font(spec, len); }
#else
void termy_app_warm(void) {}
void termy_app_warm_font(const uint8_t *spec, uint64_t len) { (void)spec; (void)len; }
#endif
