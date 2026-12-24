// The Symbols Nerd Font (crates/app/assets, MIT: SymbolsNerdFontMono-LICENSE.txt), in the binary.
#include <stdint.h>

extern uint64_t blood_ui_add_font(const uint8_t *data, uint64_t len);

static const uint8_t symbols[] = {
#embed "../../crates/app/assets/SymbolsNerdFontMono-Regular.ttf"
};

uint64_t termy_app_add_symbols(void) {
    return blood_ui_add_font(symbols, sizeof(symbols));
}
