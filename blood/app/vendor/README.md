# Vendored Blood packages

`ui` (with its nested packages) and `abi` from [anomalyco/blood](https://github.com/anomalyco/blood) at tag `v0.0.19`, commit `2d107f137191b2c89b36998034017627a48fbf34`, MIT ([LICENSE](LICENSE)). Termy's Rust app pins a fork of Rune the same way.

They are workspace members and not a `.Blood` dependency for two reasons:

- 0.0.19 compiles the C of a fetched package with `-fno-gnu-inline-asm`, and `ui/linux/ui_linux.h` needs inline assembly to name its libraries. As a dependency it does not build on a Linux machine that has the desktop headers.
- Termy needs changes to its Linux host. Every one is marked `Termy:` in the source (`rg 'Termy:' blood/app/vendor`).

Left out of the copy: `android`, `win`, `web`, `ios`, `inbox`, `examples`, `terminal`, the `*_tests.blood` files, the C smoke programs. The `batches` and `test_deps` entries of each `package.blood` went with them.
