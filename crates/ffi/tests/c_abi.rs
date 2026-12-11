//! The C side: `tests/c/smoke.c` built with the system compiler against `termy.h` and
//! `libtermy.a`, and the header compiled as strict C11 and C++17.

mod common;

use std::path::Path;

use common::{compile, has, run, scratch};

#[test]
fn c_smoke_test_passes() {
    let dir = scratch("c-smoke");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/c/smoke.c");
    let exe = dir.join("smoke");
    compile("cc", "-std=c11", &[&src], &exe, true);
    let out = run(&exe);
    assert!(out.ends_with("smoke: ok\n"), "{out}");
}

#[test]
fn header_compiles_as_strict_c_and_cpp() {
    let dir = scratch("c-header");
    let c = dir.join("header.c");
    std::fs::write(&c, "#include \"termy.h\"\nint main(void) { return termy_abi_version() == TERMY_ABI_VERSION ? 0 : 1; }\n").unwrap();
    compile("cc", "-std=c11", &[&c], &dir.join("header-c"), true);
    if has("c++") {
        let cpp = dir.join("header.cpp");
        std::fs::write(&cpp, "#include \"termy.h\"\nint main() { termy_cell_t cell{}; return static_cast<int>(cell.content); }\n").unwrap();
        compile("c++", "-std=c++17", &[&cpp], &dir.join("header-cpp"), true);
    }
}
