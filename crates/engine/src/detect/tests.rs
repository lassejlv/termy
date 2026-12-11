use super::*;

/// (span text as it appears in the line, kind, target, line, column)
type Want<'a> = (&'a str, Kind, &'a str, Option<u32>, Option<u32>);
type Got = (String, Kind, String, Option<u32>, Option<u32>);

const U: Kind = Kind::Url;
const P: Kind = Kind::Path;

fn url(s: &str) -> Want<'_> {
    (s, U, s, None, None)
}

fn path(s: &str) -> Want<'_> {
    (s, P, s, None, None)
}

fn at<'a>(span: &'a str, target: &'a str, line: u32, column: Option<u32>) -> Want<'a> {
    (span, P, target, Some(line), column)
}

fn check(line: &str, want: &[Want<'_>]) {
    let chars: Vec<char> = line.chars().collect();
    let got: Vec<Got> = scan(&chars, true, true)
        .into_iter()
        .map(|s| {
            (
                chars[s.start..s.end].iter().collect(),
                s.kind,
                s.target,
                s.line,
                s.column,
            )
        })
        .collect();
    let want: Vec<Got> = want
        .iter()
        .map(|&(t, k, target, l, c)| (t.to_owned(), k, target.to_owned(), l, c))
        .collect();
    assert_eq!(got, want, "line: {line:?}");
}

#[test]
fn compilers_and_test_runners() {
    let cases: &[(&str, &[Want])] = &[
        // rustc / cargo
        (
            "  --> src/main.rs:10:5",
            &[at("src/main.rs:10:5", "src/main.rs", 10, Some(5))],
        ),
        (
            "   --> crates/engine/src/lib.rs:3:1",
            &[at(
                "crates/engine/src/lib.rs:3:1",
                "crates/engine/src/lib.rs",
                3,
                Some(1),
            )],
        ),
        ("error[E0425]: cannot find value `x` in this scope", &[]),
        ("warning: unused variable: `y`", &[]),
        (
            "   Compiling termy-engine v0.1.0 (/home/lasse/src/termy/crates/engine)",
            &[path("/home/lasse/src/termy/crates/engine")],
        ),
        (
            "thread 'main' panicked at src/main.rs:4:5:",
            &[at("src/main.rs:4:5", "src/main.rs", 4, Some(5))],
        ),
        (
            "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.52s",
            &[],
        ),
        (
            "     Running unittests src/lib.rs (target/debug/deps/termy-1f2e)",
            &[path("src/lib.rs"), path("target/debug/deps/termy-1f2e")],
        ),
        (
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
            &[],
        ),
        // tsc, MSBuild
        (
            "src/index.ts(12,5): error TS2322: Type 'string' is not assignable to type 'number'.",
            &[at("src/index.ts(12,5)", "src/index.ts", 12, Some(5))],
        ),
        (
            "src/app.tsx(3): error TS1005",
            &[at("src/app.tsx(3)", "src/app.tsx", 3, None)],
        ),
        (
            "src/index.ts:12:5 - error TS2322: Type 'string' is not assignable.",
            &[at("src/index.ts:12:5", "src/index.ts", 12, Some(5))],
        ),
        (
            "C:\\src\\app\\Program.cs(42,13): error CS0103",
            &[at(
                "C:\\src\\app\\Program.cs(42,13)",
                "C:\\src\\app\\Program.cs",
                42,
                Some(13),
            )],
        ),
        // eslint
        (
            "/home/lasse/web/src/App.jsx",
            &[path("/home/lasse/web/src/App.jsx")],
        ),
        (
            "  12:5  error  'x' is defined but never used  no-unused-vars",
            &[],
        ),
        ("✖ 3 problems (3 errors, 0 warnings)", &[]),
        // go
        (
            "./main.go:12:3: undefined: foo",
            &[at("./main.go:12:3", "./main.go", 12, Some(3))],
        ),
        ("--- FAIL: TestAdd (0.00s)", &[]),
        (
            "    math_test.go:15: got 3, want 4",
            &[at("math_test.go:15", "math_test.go", 15, None)],
        ),
        (
            "FAIL\tgithub.com/lasse/termy/pkg\t0.004s",
            &[path("github.com/lasse/termy/pkg")],
        ),
        // pytest / python
        (
            "tests/test_parser.py:42: AssertionError",
            &[at(
                "tests/test_parser.py:42",
                "tests/test_parser.py",
                42,
                None,
            )],
        ),
        (
            "FAILED tests/test_parser.py::test_empty - assert 1 == 2",
            &[path("tests/test_parser.py")],
        ),
        (
            "  File \"/usr/lib/python3.12/json/decoder.py\", line 337, in decode",
            &[at(
                "/usr/lib/python3.12/json/decoder.py\", line 337",
                "/usr/lib/python3.12/json/decoder.py",
                337,
                None,
            )],
        ),
        (
            "  File \"app/main.py\", line 7, in <module>",
            &[at("app/main.py\", line 7", "app/main.py", 7, None)],
        ),
        ("E       AssertionError: assert 'a' == 'b'", &[]),
        // gcc / clang
        (
            "main.c:12:5: error: expected ';' before 'return'",
            &[at("main.c:12:5", "main.c", 12, Some(5))],
        ),
        (
            "In file included from include/termy.h:3,",
            &[at("include/termy.h:3", "include/termy.h", 3, None)],
        ),
        // java / kotlin stack traces
        (
            "\tat com.example.Foo.bar(Foo.java:42)",
            &[at("Foo.java:42", "Foo.java", 42, None)],
        ),
        (
            "e: /work/app/src/Main.kt: (10, 5): Unresolved reference",
            &[path("/work/app/src/Main.kt")],
        ),
        // swift
        (
            "/Users/lasse/App/Sources/App.swift:10:15: error: cannot find 'x'",
            &[at(
                "/Users/lasse/App/Sources/App.swift:10:15",
                "/Users/lasse/App/Sources/App.swift",
                10,
                Some(15),
            )],
        ),
        // node stack
        (
            "    at Object.<anonymous> (/srv/app/index.js:3:9)",
            &[at("/srv/app/index.js:3:9", "/srv/app/index.js", 3, Some(9))],
        ),
        ("    at node:internal/main:1:1", &[]),
        // zig, nim, elixir, ruby
        (
            "src/main.zig:5:9: error: use of undeclared identifier",
            &[at("src/main.zig:5:9", "src/main.zig", 5, Some(9))],
        ),
        (
            "lib/app.ex:10: warning: variable unused",
            &[at("lib/app.ex:10", "lib/app.ex", 10, None)],
        ),
        (
            "app/models/user.rb:23:in `save'",
            &[at("app/models/user.rb:23", "app/models/user.rb", 23, None)],
        ),
        // shellcheck, mypy, ruff
        ("In deploy.sh line 4:", &[path("deploy.sh")]),
        (
            "app/core.py:18: error: Incompatible types",
            &[at("app/core.py:18", "app/core.py", 18, None)],
        ),
        (
            "app/core.py:18:1: F401 `os` imported but unused",
            &[at("app/core.py:18:1", "app/core.py", 18, Some(1))],
        ),
    ];
    for (line, want) in cases {
        check(line, want);
    }
}

#[test]
fn grep_git_and_listings() {
    let cases: &[(&str, &[Want])] = &[
        (
            "src/main.rs:42:fn main() {",
            &[at("src/main.rs:42", "src/main.rs", 42, None)],
        ),
        (
            "crates/app/src/view.rs:118:    let x = 1;",
            &[at(
                "crates/app/src/view.rs:118",
                "crates/app/src/view.rs",
                118,
                None,
            )],
        ),
        (
            "README.md:3:A fast terminal",
            &[at("README.md:3", "README.md", 3, None)],
        ),
        (
            "Binary file target/debug/termy matches",
            &[path("target/debug/termy")],
        ),
        ("\tmodified:   src/main.rs", &[path("src/main.rs")]),
        ("\tnew file:   docs/guide.md", &[path("docs/guide.md")]),
        (
            "\trenamed:    old.txt -> new.txt",
            &[path("old.txt"), path("new.txt")],
        ),
        ("?? scratch.log", &[path("scratch.log")]),
        (" M Cargo.toml", &[path("Cargo.toml")]),
        (
            "diff --git a/src/lib.rs b/src/lib.rs",
            &[path("a/src/lib.rs"), path("b/src/lib.rs")],
        ),
        ("--- a/src/lib.rs", &[path("a/src/lib.rs")]),
        ("+++ b/src/lib.rs", &[path("b/src/lib.rs")]),
        ("@@ -1,4 +1,5 @@ fn main() {", &[]),
        ("index 83db48f..bf269f4 100644", &[]),
        (" src/main.rs | 12 ++++++------", &[path("src/main.rs")]),
        (" 2 files changed, 7 insertions(+), 5 deletions(-)", &[]),
        (
            "-rw-r--r--  1 lasse staff  1310 Dec 11 09:12 Cargo.toml",
            &[path("Cargo.toml")],
        ),
        ("drwxr-xr-x  5 lasse staff   160 Dec 10 20:17 crates", &[]),
        (
            "lrwxr-xr-x  1 lasse staff    11 Dec 10 20:17 latest -> crates/app",
            &[path("crates/app")],
        ),
        (
            "-rwxr-xr-x  1 lasse staff  2190 Dec 10 20:17 build.sh",
            &[path("build.sh")],
        ),
        (
            "Makefile  README.md  src/  .gitignore",
            &[
                path("Makefile"),
                path("README.md"),
                path("src/"),
                path(".gitignore"),
            ],
        ),
        ("find: './private': Permission denied", &[path("./private")]),
        ("/etc/hosts", &[path("/etc/hosts")]),
        (
            "cat ~/.config/termy/config.toml",
            &[path("~/.config/termy/config.toml")],
        ),
        ("cd ../termy-old && ls", &[path("../termy-old")]),
        (
            "rm -rf node_modules/ dist/",
            &[path("node_modules/"), path("dist/")],
        ),
        ("cp a.txt b.txt", &[path("a.txt"), path("b.txt")]),
        ("tar -xzf release.tar.gz", &[path("release.tar.gz")]),
        (
            "cargo build --manifest-path=crates/app/Cargo.toml",
            &[path("crates/app/Cargo.toml")],
        ),
    ];
    for (line, want) in cases {
        check(line, want);
    }
}

#[test]
fn urls_in_text() {
    let cases: &[(&str, &[Want])] = &[
        ("see https://example.com", &[url("https://example.com")]),
        (
            "https://example.com/path?q=1&r=2#frag",
            &[url("https://example.com/path?q=1&r=2#frag")],
        ),
        ("Visit https://example.com.", &[url("https://example.com")]),
        (
            "(see https://example.com/a)",
            &[url("https://example.com/a")],
        ),
        (
            "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            &[url(
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            )],
        ),
        (
            "(https://en.wikipedia.org/wiki/Rust_(programming_language))",
            &[url(
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            )],
        ),
        (
            "[docs](https://docs.rs/termy/latest/termy/)",
            &[url("https://docs.rs/termy/latest/termy/")],
        ),
        ("<https://example.com/x>", &[url("https://example.com/x")]),
        ("\"https://example.com/q\"", &[url("https://example.com/q")]),
        ("'https://example.com/q'", &[url("https://example.com/q")]),
        (
            "`https://example.com/code`",
            &[url("https://example.com/code")],
        ),
        (
            "https://example.com/a, https://example.com/b; done",
            &[url("https://example.com/a"), url("https://example.com/b")],
        ),
        (
            "http://[::1]:8080/health",
            &[url("http://[::1]:8080/health")],
        ),
        ("http://127.0.0.1:3000/", &[url("http://127.0.0.1:3000/")]),
        (
            "  Local:   http://localhost:5173/",
            &[url("http://localhost:5173/")],
        ),
        (
            "ftp://ftp.example.org/pub/file.tar.gz",
            &[url("ftp://ftp.example.org/pub/file.tar.gz")],
        ),
        (
            "file:///home/lasse/report.html",
            &[url("file:///home/lasse/report.html")],
        ),
        (
            "mailto:lasse@example.com",
            &[url("mailto:lasse@example.com")],
        ),
        (
            "ssh://git@github.com:22/lasse/termy.git",
            &[url("ssh://git@github.com:22/lasse/termy.git")],
        ),
        (
            "git://github.com/lasse/termy",
            &[url("git://github.com/lasse/termy")],
        ),
        (
            "go to www.example.com now",
            &[("www.example.com", U, "https://www.example.com", None, None)],
        ),
        ("HTTPS://EXAMPLE.COM/UP", &[url("HTTPS://EXAMPLE.COM/UP")]),
        ("https://", &[]),
        ("xhttps://example.com", &[]),
        (
            "https://example.com/söme/päth",
            &[url("https://example.com/söme/päth")],
        ),
        ("│ https://example.com │", &[url("https://example.com")]),
        ("https://example.com/a...", &[url("https://example.com/a")]),
        ("Is it https://example.com?", &[url("https://example.com")]),
        (
            "https://github.com/lassejlv/termy/pull/489#issuecomment-1",
            &[url(
                "https://github.com/lassejlv/termy/pull/489#issuecomment-1",
            )],
        ),
        (
            "remote: https://github.com/lassejlv/termy/pull/new/rewrite",
            &[url("https://github.com/lassejlv/termy/pull/new/rewrite")],
        ),
        (
            "[2026-12-11T09:12:00Z INFO server] listening on http://0.0.0.0:8080",
            &[url("http://0.0.0.0:8080")],
        ),
        (
            "GET https://api.example.com/v1/users?id=42 200 12ms",
            &[url("https://api.example.com/v1/users?id=42")],
        ),
        (
            "magnet:?xt=urn:btih:abc123",
            &[url("magnet:?xt=urn:btih:abc123")],
        ),
        (
            "wss://stream.example.com/socket",
            &[url("wss://stream.example.com/socket")],
        ),
        (
            "Download: https://example.com/file.zip!",
            &[url("https://example.com/file.zip")],
        ),
    ];
    for (line, want) in cases {
        check(line, want);
    }
}

#[test]
fn quoted_paths_logs_and_prose() {
    let cases: &[(&str, &[Want])] = &[
        (
            "open \"My Documents/report final.pdf\"",
            &[path("My Documents/report final.pdf")],
        ),
        (
            "'/Volumes/Backup Disk/photos'",
            &[path("/Volumes/Backup Disk/photos")],
        ),
        (
            "\"src/main.rs\":10:2",
            &[at("src/main.rs\":10:2", "src/main.rs", 10, Some(2))],
        ),
        ("\"hello world\"", &[]),
        (
            "2026-12-11 09:12:00 ERROR [db] failed to open /var/lib/app/data.db: permission denied",
            &[path("/var/lib/app/data.db")],
        ),
        (
            "INFO loaded config from ~/.config/app/config.yaml",
            &[path("~/.config/app/config.yaml")],
        ),
        (
            "Dec 11 09:12:00 host sshd[123]: Accepted key for lasse",
            &[],
        ),
        (
            "wrote 12 bytes to out/result.json.",
            &[path("out/result.json")],
        ),
        (
            "see docs/README.md, then src/lib.rs!",
            &[path("docs/README.md"), path("src/lib.rs")],
        ),
        ("and/or the I/O layer w/o tests", &[]),
        ("ratio 1/2 and 2024/01/02", &[]),
        ("version 1.2.3 and v2.0", &[]),
        ("example.com is a domain", &[]),
        ("e.g. this, i.e. that", &[]),
        ("the end.", &[]),
        ("// a comment", &[]),
        ("/", &[]),
        ("/1/2", &[]),
        ("TCP/IP stack", &[]),
        ("client/server model", &[path("client/server")]),
        ("Saved to ./build/output.bin", &[path("./build/output.bin")]),
        ("~", &[]),
        ("..", &[]),
        ("fn main() -> Result<(), Box<dyn Error>> {", &[]),
        ("let path = \"/tmp/x\";", &[path("/tmp/x")]),
        ("import { a } from './lib/a.js';", &[path("./lib/a.js")]),
        ("use crate::config::Config;", &[]),
        ("#include <stdio.h>", &[path("stdio.h")]),
        ("  ⏺ Update(src/main.rs)", &[path("src/main.rs")]),
        (
            "  ⎿  Wrote 12 lines to crates/app/src/view.rs",
            &[path("crates/app/src/view.rs")],
        ),
        ("Read(~/notes/todo.md)", &[path("~/notes/todo.md")]),
        ("├── src/main.rs", &[path("src/main.rs")]),
        ("│   └── lib.rs", &[path("lib.rs")]),
        (
            "docs: https://termy.dev/docs and file docs/index.md",
            &[url("https://termy.dev/docs"), path("docs/index.md")],
        ),
        (
            "C:/Users/lasse/project/main.go:5",
            &[at(
                "C:/Users/lasse/project/main.go:5",
                "C:/Users/lasse/project/main.go",
                5,
                None,
            )],
        ),
        ("PATH=/usr/local/bin", &[path("/usr/local/bin")]),
        (
            "@lasse/termy-ui@1.0.0 build /home/lasse/ui",
            &[path("/home/lasse/ui")],
        ),
        ("src/😀/emoji.txt", &[path("src/😀/emoji.txt")]),
        ("日本語/ファイル.txt を開く", &[path("日本語/ファイル.txt")]),
    ];
    for (line, want) in cases {
        check(line, want);
    }
}

#[test]
fn only_what_is_asked_for() {
    let chars: Vec<char> = "https://example.com src/main.rs".chars().collect();
    let urls_only = scan(&chars, true, false);
    assert_eq!(urls_only.len(), 1);
    assert_eq!(urls_only[0].kind, Kind::Url);
    let paths_only = scan(&chars, false, true);
    assert_eq!(paths_only.len(), 1);
    assert_eq!(paths_only[0].target, "src/main.rs");
}

#[test]
fn candidates_resolve_against_the_shell_directory() {
    assert_eq!(candidates("/etc/hosts", Some("/home/u")), ["/etc/hosts"]);
    assert_eq!(candidates("~/x", None), ["~/x"]);
    assert_eq!(candidates("src/main.rs", None), Vec::<String>::new());
    assert_eq!(
        candidates("src/main.rs", Some("/home/u/p")),
        ["/home/u/p/src/main.rs"]
    );
    assert_eq!(
        candidates("../q/./r.rs", Some("/home/u/p")),
        ["/home/u/q/r.rs"]
    );
    assert_eq!(candidates("../../../../x", Some("/a")), ["/x"]);
    assert_eq!(candidates("dist/", Some("/w")), ["/w/dist/"]);
    assert_eq!(
        candidates("a/src/lib.rs", Some("/w")),
        ["/w/a/src/lib.rs", "/w/src/lib.rs"]
    );
    assert_eq!(candidates("C:\\x\\y.cs", Some("/w")), ["C:\\x\\y.cs"]);
    assert_eq!(
        candidates("src/a.cs", Some("/C:/Users/me")),
        ["C:/Users/me/src/a.cs"]
    );
}
