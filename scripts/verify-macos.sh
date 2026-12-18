#!/usr/bin/env bash
# Termy verification for macOS: builds and tests Termy on this machine, renders its scenes,
# opens a real window running a scripted shell session, checks fonts, and packs every log and
# picture into one tarball to send back.
#
#   scripts/verify-macos.sh            # everything (the first build takes a few minutes)
#   scripts/verify-macos.sh --quick    # skip `cargo test --workspace`
#   scripts/verify-macos.sh --no-window
#
# Safe to run: no sudo, nothing is installed, and everything it writes goes under one new
# temporary directory (the build uses this checkout's target/ directory as usual). It also
# runs on Linux, as a dry run of the same steps. Written for the bash 3.2 macOS ships.

set -u

quick=0
window=1
for arg in "$@"; do
    case $arg in
        --quick) quick=1 ;;
        --no-window) window=0 ;;
        -h | --help)
            sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "unknown option: $arg (try --help)" >&2
            exit 2
            ;;
    esac
done

root=$(cd "$(dirname "$0")/.." && pwd)
os=$(uname -s)
stamp=$(date +%Y%m%d-%H%M%S)
work=$(mktemp -d "${TMPDIR:-/tmp}/termy-verify.XXXXXX")
name="termy-macos-report-$stamp"
report="$work/$name"
logs="$report/logs"
png="$report/png"
mkdir -p "$logs" "$png"
summary="$report/SUMMARY.txt"
failures=0

say() { printf '%s\n' "$*" | tee -a "$summary"; }

# record STATUS NAME DETAIL
record() {
    printf '%-5s %-28s %s\n' "$1" "$2" "$3" | tee -a "$summary"
    if [ "$1" = FAIL ]; then failures=$((failures + 1)); fi
}

# timed SECONDS LOG CMD...: runs CMD with output in LOG, killed after SECONDS (macOS has no
# `timeout`). Returns CMD's status, 124 when it was killed.
timed() {
    local secs=$1 log=$2
    shift 2
    "$@" >"$log" 2>&1 &
    local pid=$!
    (
        sleep "$secs"
        kill -TERM "$pid" 2>/dev/null && touch "$log.timeout"
    ) 2>/dev/null &
    local watcher=$!
    wait "$pid"
    local status=$?
    pkill -P "$watcher" sleep 2>/dev/null
    kill "$watcher" 2>/dev/null
    wait "$watcher" 2>/dev/null
    if [ -e "$log.timeout" ]; then
        rm -f "$log.timeout"
        return 124
    fi
    return "$status"
}

say "Termy verification, $(date)"
say "checkout: $root"
say "work dir: $work"
say ""

# 1. System and toolchain --------------------------------------------------------------------
{
    echo "== uname"; uname -a
    if [ "$os" = Darwin ]; then
        echo "== sw_vers"; sw_vers
        echo "== hardware"; sysctl -n machdep.cpu.brand_string hw.model hw.memsize 2>/dev/null
        echo "== xcode-select"; xcode-select -p 2>&1
        echo "== clang"; clang --version 2>&1 | head -2
        echo "== swift"; swift --version 2>&1 | head -2
    else
        echo "== os-release"; cat /etc/os-release 2>/dev/null
        echo "== cc"; cc --version 2>&1 | head -1
    fi
    echo "== rustc"; rustc -Vv 2>&1
    echo "== cargo"; cargo -V 2>&1
    echo "== rustup"; rustup show active-toolchain 2>&1
    echo "== git"; git -C "$root" rev-parse HEAD 2>&1; git -C "$root" status --short 2>&1 | head -20
    echo "== shells"
    for s in /bin/bash /bin/zsh bash zsh fish; do
        command -v "$s" >/dev/null 2>&1 && echo "$s: $("$s" --version 2>&1 | head -1)"
    done
} >"$logs/system.txt" 2>&1
if command -v cargo >/dev/null 2>&1; then
    record PASS toolchain "$(rustc -V 2>/dev/null), see logs/system.txt"
else
    record FAIL toolchain "cargo not found: install Rust from https://rustup.rs, then rerun"
fi
if [ "$os" = Darwin ] && ! xcode-select -p >/dev/null 2>&1; then
    record FAIL xcode-tools "no Command Line Tools: run xcode-select --install, then rerun"
fi

# 2. Build ------------------------------------------------------------------------------------
cd "$root" || exit 1
app="$root/target/release/termy"
if timed 3600 "$logs/build.txt" cargo build --release -p termy --features tooling &&
    timed 1800 "$logs/build-ffi.txt" cargo build --release -p termy-ffi; then
    record PASS build "release app (with tooling) and libtermy"
else
    record FAIL build "see logs/build.txt and logs/build-ffi.txt"
fi

# 3. Tests ------------------------------------------------------------------------------------
if [ "$quick" = 1 ]; then
    record SKIP tests "--quick"
elif timed 3600 "$logs/test.txt" cargo test --workspace; then
    record PASS tests "$(grep -c '^test .* ok$' "$logs/test.txt") passed"
else
    record FAIL tests "$(grep -c 'FAILED$' "$logs/test.txt") failed, see logs/test.txt"
fi

# 4. Platform smoke: pty (kqueue exit fd), session, config watch (kqueue), shell integration ---
if timed 900 "$logs/smoke.txt" cargo test -p termy-engine --lib -- pty:: session:: config::watch shell_integration; then
    record PASS platform-smoke "$(grep -c '^test .* ok$' "$logs/smoke.txt") pty/session/watch/shell tests"
else
    record FAIL platform-smoke "see logs/smoke.txt"
fi

# A config for the app runs: themes that follow the appearance, everything else default.
config_home="$work/config"
mkdir -p "$config_home/termy"
cat >"$config_home/termy/config.toml" <<'EOF'
[theme]
name = { light = "catppuccin-latte", dark = "tokyo-night" }
EOF

# 5. Headless renders ---------------------------------------------------------------------------
if [ -x "$app" ]; then
    scenes=$(XDG_CONFIG_HOME="$config_home" "$app" --list-scenes 2>"$logs/list-scenes.txt")
    rendered=0
    missing=""
    for theme in light dark; do
        for scene in $scenes; do
            out="$png/scene-$scene-$theme.png"
            XDG_CONFIG_HOME="$config_home" timed 120 "$logs/snap-$scene-$theme.txt" \
                "$app" --snap "$out" --scene "$scene" --theme "$theme" --scale 2
            if [ -s "$out" ]; then rendered=$((rendered + 1)); else missing="$missing $scene/$theme"; fi
        done
    done
    XDG_CONFIG_HOME="$config_home" timed 120 "$logs/tree.txt" \
        "$app" --tree "$report/tree-ls.json" --scene ls
    if [ -z "$missing" ] && [ "$rendered" -gt 0 ]; then
        record PASS renders "$rendered PNGs (light and dark) in png/, tree-ls.json"
    else
        record FAIL renders "missing:${missing:- all}; see logs/snap-*.txt"
    fi
else
    record SKIP renders "no app binary"
fi

# 6. A real window: your login shell, typed into by a script --------------------------------------
can_window=0
if [ "$os" = Darwin ]; then
    can_window=1
elif [ -n "${WAYLAND_DISPLAY-}${DISPLAY-}" ]; then
    can_window=1
fi
if [ "$window" = 0 ]; then
    record SKIP window "--no-window"
elif [ "$can_window" = 0 ] || [ ! -x "$app" ]; then
    record SKIP window "no display or no app binary"
else
    cat >"$work/session.json" <<'EOF'
{"events": [
  {"t": 1.5, "type": "type", "text": "echo termy-verify $TERM $COLORTERM; printf '\\e[1;31mred \\e[32mgreen \\e[34mblue\\e[0m'; echo"},
  {"t": 4.0, "type": "key", "name": "Enter"},
  {"t": 4.5, "type": "type", "text": "echo '⏺ Update(src/main.rs)  ⎿ 3 lines  漢字かな 😀 👩‍💻 ⣿ │├─┤'"},
  {"t": 6.5, "type": "key", "name": "Enter"},
  {"t": 7.0, "type": "type", "text": "false; ls -la | head -5; cd /tmp"},
  {"t": 8.5, "type": "key", "name": "Enter"},
  {"t": 10.0, "type": "mark", "name": "shot"},
  {"t": 12.0, "type": "type", "text": "exit"},
  {"t": 12.5, "type": "key", "name": "Enter"}
]}
EOF
    (
        sleep 10.5
        if [ "$os" = Darwin ]; then
            screencapture -x "$png/window-screen.png" 2>"$logs/screencapture.txt"
        elif command -v import >/dev/null 2>&1; then
            import -window root "$png/window-screen.png" 2>"$logs/screencapture.txt"
        fi
    ) &
    shot=$!
    TERMY_RUNTIME_DIR="$work/runtime" XDG_CONFIG_HOME="$config_home" "$app" --window-script "$work/session.json" >"$logs/window.txt" 2>&1 &
    app_pid=$!
    status=timeout
    for _ in $(seq 1 40); do
        if ! kill -0 "$app_pid" 2>/dev/null; then
            wait "$app_pid"
            status=$?
            break
        fi
        if grep -q rune-script-error "$logs/window.txt"; then
            status=script-error
            break
        fi
        sleep 1
    done
    kill "$app_pid" 2>/dev/null
    TERMY_RUNTIME_DIR="$work/runtime" "$app" ctl shutdown >"$logs/server.txt" 2>&1
    wait "$shot" 2>/dev/null
    case $status in
        0) record PASS window "opened, ran the script, closed when the shell exited; png/window-screen.png" ;;
        timeout) record FAIL window "still open after 40 s (killed); see logs/window.txt" ;;
        script-error) record FAIL window "$(grep -m1 rune-script-error "$logs/window.txt" | cut -c1-120)" ;;
        *) record FAIL window "exit status $status; see logs/window.txt" ;;
    esac
    if [ "$os" = Darwin ] && [ ! -s "$png/window-screen.png" ]; then
        say "      (no screenshot: allow Screen Recording for your terminal app in System Settings > Privacy & Security, or ignore)"
    fi
fi

# 7. Fonts: monospace families and where fallback finds the glyphs Termy needs ----------------
if [ "$os" = Darwin ]; then
    cat >"$work/fonts.swift" <<'EOF'
import CoreText
import Foundation

let families = CTFontManagerCopyAvailableFontFamilyNames() as! [String]
let mono = families.filter { name in
    let font = CTFontCreateWithName(name as CFString, 12, nil)
    return CTFontGetSymbolicTraits(font).contains(.traitMonoSpace)
}
print("monospace families (\(mono.count)): \(mono.joined(separator: ", "))")
for baseName in ["JetBrains Mono", "Menlo", "SF Mono"] {
    let base = CTFontCreateWithName(baseName as CFString, 14, nil)
    print("\n\(baseName) resolves to \(CTFontCopyPostScriptName(base))")
    let samples: [(String, String)] = [
        ("record ⏺ U+23FA", "⏺"), ("corner ⎿ U+23BF", "⎿"), ("CJK 漢", "漢"), ("kana か", "か"),
        ("emoji 😀", "😀"), ("ZWJ 👩‍💻", "👩‍💻"), ("braille ⣿", "⣿"), ("box │", "│"),
        ("powerline U+E0B0", "\u{E0B0}"), ("nerd U+F09B", "\u{F09B}"),
    ]
    for (label, text) in samples {
        let font = CTFontCreateForString(base, text as CFString, CFRange(location: 0, length: (text as NSString).length))
        print("  \(label) -> \(CTFontCopyPostScriptName(font))")
    }
}
EOF
    if command -v swift >/dev/null 2>&1 && timed 180 "$logs/fonts.txt" swift "$work/fonts.swift"; then
        record PASS fonts "CoreText fallback per glyph in logs/fonts.txt"
    else
        record SKIP fonts "swift unavailable or failed; see logs/fonts.txt"
    fi
elif command -v fc-match >/dev/null 2>&1; then
    {
        echo "monospace: $(fc-match monospace)"
        for cp in 23fa 23bf 6f22 304b 1f600 28ff 2502 e0b0 f09b; do
            echo "U+$cp -> $(fc-match "monospace:charset=$cp")"
        done
    } >"$logs/fonts.txt" 2>&1
    record PASS fonts "fontconfig fallback per glyph in logs/fonts.txt"
else
    record SKIP fonts "no fc-match"
fi

# Pack ---------------------------------------------------------------------------------------
say ""
say "$failures failed step(s)."
tarball="$work/$name.tar.gz"
tar -czf "$tarball" -C "$work" "$name"
echo
echo "Report: $tarball"
echo
echo "Next steps:"
echo "  1. Send that file back (it holds logs/, png/ and SUMMARY.txt; nothing else)."
if [ "$os" = Darwin ]; then
    echo "     open -R '$tarball'   # shows it in Finder"
fi
echo "  2. Look at SUMMARY.txt for anything marked FAIL; logs/ has the details."
echo "  3. Delete $work when done."
[ "$failures" = 0 ]
