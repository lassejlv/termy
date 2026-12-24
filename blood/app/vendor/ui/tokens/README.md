# `ui.tokens`

Zero-C, zero-FFI shared UI tokens, key vocabulary, cell-lane layout constants, whole-cell `Area`, and grapheme-aware text wrapping/truncation (`namespace ui.tokens`; `caps: []`). Shared across `pkg/ui`, `pkg/terminal`, and `pkg/tui`.

## Key files

- `package.blood` — package manifest
- `keys.blood` — shared `Key` vocabulary and `KEY_*` / `MOD_*` tables
- `cell_bits.blood`, `area.blood` — packed 16-byte terminal cell-lane constants, SGR/color bits, and whole-cell `Area`
- `theme.blood`, `spec.blood`, `theme_table.blood` — surface roles, value-type `ThemeSpec` with WCAG 2.1 helpers, and immutable SoA `ThemeTable` / `ThemeBank`
- `dtcg.blood` — DTCG JSON parser, alias resolver, OKLCH-to-sRGB converter, and `.blood` constant generator
- `bidi.blood`, `measure.blood`, `text.blood`, `rich_text.blood` — UAX #9 bidi classes, cluster-boundary truncation, grapheme/width-aware wrapping, and `Pt64` rich-text layout
- `*_tests.blood` — unit tests (`dtcg_tests.blood`, `rich_text_tests.blood`, `spec_tests.blood`, `text_tests.blood`, `theme_table_tests.blood`, `theme_tests.blood`, `tokens_tests.blood`)

## Check & test

```sh
blood check pkg/ui/tokens/
blood test pkg/ui/tokens/
```
