//! The scanner: URLs and file paths in one line of text, with no regular expressions.

use super::Kind;

/// A link found in a line: chars `start..end` (indices into the scanned text), what it opens
/// and, for paths, the line and column written after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    /// The URL to open (`www.` gets `https://`), or the path as written, without quotes or
    /// `:line:col`.
    pub target: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// Schemes recognised before `//`.
#[rustfmt::skip]
const SLASH_SCHEMES: &[&str] = &[
    "https", "http", "ftp", "ftps", "sftp", "file", "ssh", "git", "git+ssh", "git+https", "ws",
    "wss", "gemini", "gopher", "irc", "ircs", "smb", "telnet", "vnc", "rtsp", "s3", "ipfs",
    "ipns", "spotify", "vscode", "zed", "jetbrains", "obsidian", "slack", "zoommtg", "afp",
    "nfs", "rsync", "svn", "svn+ssh", "hg", "ldap", "ldaps", "redis", "postgres", "postgresql",
    "mysql", "mongodb", "amqp",
];

/// Schemes recognised before `:` alone.
const COLON_SCHEMES: &[&str] = &["mailto", "magnet", "news", "tel", "sms", "xmpp"];

/// File extensions that make a word without a slash a file name.
#[rustfmt::skip]
const EXTENSIONS: &[&str] = &[
    "rs", "toml", "lock", "md", "markdown", "txt", "json", "jsonc", "json5", "yaml", "yml",
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "py", "pyi", "ipynb", "rb", "go",
    "mod", "sum", "java", "kt", "kts", "scala", "sc", "groovy", "gradle", "c", "h", "cc", "cpp",
    "cxx", "hpp", "hh", "hxx", "m", "mm", "swift", "cs", "fs", "fsx", "vb", "php", "pl", "pm",
    "r", "dart", "lua", "zig", "nim", "ex", "exs", "erl", "hrl", "hs", "ml", "mli", "clj",
    "cljs", "edn", "elm", "sh", "bash", "zsh", "fish", "ps1", "psm1", "bat", "cmd", "vim", "el",
    "html", "htm", "css", "scss", "sass", "less", "vue", "svelte", "astro", "xml", "svg", "png",
    "jpg", "jpeg", "gif", "webp", "avif", "ico", "bmp", "tiff", "pdf", "csv", "tsv", "log",
    "cfg", "conf", "ini", "env", "properties", "sql", "proto", "graphql", "gql", "tf", "tfvars",
    "hcl", "nix", "cmake", "mk", "make", "diff", "patch", "rst", "adoc", "tex", "bib", "wasm",
    "zip", "tar", "gz", "tgz", "xz", "bz2", "zst", "dmg", "pkg", "deb", "rpm", "exe", "dll",
    "so", "dylib", "a", "o", "plist", "xcconfig", "pbxproj", "storyboard", "xib", "service",
    "socket", "timer", "desktop", "dockerfile", "containerfile", "mdx", "prisma", "sol", "v",
    "sv", "vhd", "jl", "rkt", "lisp", "scm", "pas", "f90", "asm", "s", "pem", "crt", "key",
    "pub", "gpg", "asc", "mp3", "mp4", "mov", "wav", "flac", "ogg", "webm", "mkv", "ttf", "otf",
    "woff", "woff2", "snap", "spec", "orig", "rej", "bak", "tmp", "pid",
];

/// File names that are files without a slash or an extension.
#[rustfmt::skip]
const NAMES: &[&str] = &[
    "Makefile", "makefile", "GNUmakefile", "Dockerfile", "Containerfile", "Justfile",
    "justfile", "Rakefile", "Gemfile", "Procfile", "Vagrantfile", "Brewfile", "Podfile",
    "Fastfile", "Jenkinsfile", "Caddyfile", "Pipfile", "README", "LICENSE", "LICENCE",
    "CHANGELOG", "CONTRIBUTING", "AUTHORS", "NOTICE", "COPYING", "TODO", "CODEOWNERS",
];

/// Every URL (when `urls`) and file path (when `paths`) in `text`, by position; paths never
/// overlap URLs.
pub fn scan(text: &[char], urls: bool, paths: bool) -> Vec<Span> {
    let mut spans = Vec::new();
    if urls {
        scan_urls(text, &mut spans);
    }
    if paths {
        let found = spans.len();
        scan_paths(text, &mut spans);
        if found > 0 {
            let (url_spans, path_spans) = spans.split_at(found);
            let keep: Vec<bool> = path_spans
                .iter()
                .map(|p| !url_spans.iter().any(|u| p.start < u.end && u.start < p.end))
                .collect();
            let mut keep = keep.into_iter();
            let mut i = 0;
            spans.retain(|_| {
                i += 1;
                i <= found || keep.next().unwrap_or(false)
            });
        }
        spans.sort_by_key(|s| s.start);
    }
    spans
}

fn starts_with_ci(text: &[char], at: usize, word: &str) -> bool {
    let mut i = at;
    for w in word.chars() {
        match text.get(i) {
            Some(c) if c.eq_ignore_ascii_case(&w) => i += 1,
            _ => return false,
        }
    }
    true
}

/// Box drawing, blocks and other frame characters end links: TUIs draw them right after text.
fn is_frame(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{e0a0}'..='\u{e0d7}')
}

fn url_char(c: char) -> bool {
    !(c.is_whitespace()
        || c.is_control()
        || matches!(c, '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^')
        || is_frame(c))
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '+' | '-' | '.' | '_')
}

fn scan_urls(text: &[char], out: &mut Vec<Span>) {
    let mut i = 0;
    while i < text.len() {
        if i > 0 && word_char(text[i - 1]) || !text[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let Some((body, prefix)) = url_start(text, i) else {
            i += 1;
            continue;
        };
        let mut end = body;
        while end < text.len() && url_char(text[end]) {
            end += 1;
        }
        let end = trim_url(text, i, end);
        let has_host = text[body..end].iter().any(|c| c.is_alphanumeric());
        if end > body && has_host {
            let mut target: String = prefix.to_owned();
            target.extend(&text[i..end]);
            out.push(Span {
                kind: Kind::Url,
                start: i,
                end,
                target,
                line: None,
                column: None,
            });
            i = end;
        } else {
            i += 1;
        }
    }
}

/// Where the URL at `at` has its body, and the scheme to prepend (for `www.`).
fn url_start(text: &[char], at: usize) -> Option<(usize, &'static str)> {
    for scheme in SLASH_SCHEMES {
        let len = scheme.len();
        if starts_with_ci(text, at, scheme) && starts_with_ci(text, at + len, "://") {
            return Some((at + len + 3, ""));
        }
    }
    for scheme in COLON_SCHEMES {
        let len = scheme.len();
        if starts_with_ci(text, at, scheme) && text.get(at + len) == Some(&':') {
            return Some((at + len + 1, ""));
        }
    }
    let www =
        starts_with_ci(text, at, "www.") && text.get(at + 4).is_some_and(|c| c.is_alphanumeric());
    www.then_some((at + 4, "https://"))
}

/// Drops trailing punctuation and closing brackets the URL doesn't open, as kitty does.
fn trim_url(text: &[char], start: usize, mut end: usize) -> usize {
    while end > start {
        let last = text[end - 1];
        let unbalanced = |open: char, close: char| {
            let span = &text[start..end];
            span.iter().filter(|&&c| c == close).count()
                > span.iter().filter(|&&c| c == open).count()
        };
        let drop = match last {
            '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '*' | '…' => true,
            ')' => unbalanced('(', ')'),
            ']' => unbalanced('[', ']'),
            _ => false,
        };
        if !drop {
            break;
        }
        end -= 1;
    }
    end
}

/// Characters that end a word that may be a path.
fn path_delimiter(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '"' | '\''
                | '`'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | '|'
                | ','
                | ';'
                | '='
        )
        || is_frame(c)
}

fn scan_paths(text: &[char], out: &mut Vec<Span>) {
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        if c == '"' || c == '\'' {
            if let Some(next) = quoted_path(text, i, out) {
                i = next;
                continue;
            }
            i += 1;
            continue;
        }
        if path_delimiter(c) {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < text.len() && !path_delimiter(text[end]) {
            end += 1;
        }
        word_path(text, i, end, out);
        i = end;
    }
}

/// A quoted path (`"My Files/a b.txt"`, Python's `File "x.py", line 3`). Returns where scanning
/// continues when it found one.
fn quoted_path(text: &[char], open: usize, out: &mut Vec<Span>) -> Option<usize> {
    let quote = text[open];
    let close = open + 1 + text[open + 1..].iter().position(|&c| c == quote)?;
    let inner: String = text[open + 1..close].iter().collect();
    if inner.trim() != inner || !looks_like_path(&inner, true) {
        return None;
    }
    let mut span = Span {
        kind: Kind::Path,
        start: open + 1,
        end: close,
        target: inner,
        line: None,
        column: None,
    };
    let mut next = close + 1;
    // Python: `File "x.py", line 12`.
    if starts_with_ci(text, close + 1, ", line ") {
        let (n, after) = number(text, close + 8);
        if let Some(n) = n {
            span.line = Some(n);
            span.end = after;
            next = after;
        }
    } else if let Some((line, column, after)) = colon_position(text, close + 1) {
        span.line = Some(line);
        span.column = column;
        span.end = after;
        next = after;
    }
    out.push(span);
    Some(next)
}

/// Digits at `at`: their value and where they end.
fn number(text: &[char], at: usize) -> (Option<u32>, usize) {
    let mut end = at;
    let mut value: u32 = 0;
    while let Some(d) = text.get(end).and_then(|c| c.to_digit(10)) {
        value = value.saturating_mul(10).saturating_add(d);
        end += 1;
    }
    ((end > at).then_some(value), end)
}

/// `:line[:col]` at `at` (`:12`, `:12:5`, `:12:5:`): line, column and where it ends (a trailing
/// colon is left out).
fn colon_position(text: &[char], at: usize) -> Option<(u32, Option<u32>, usize)> {
    if text.get(at) != Some(&':') {
        return None;
    }
    let (line, after) = number(text, at + 1);
    let line = line?;
    if text.get(after) == Some(&':')
        && let (Some(column), end) = number(text, after + 1)
    {
        return Some((line, Some(column), end));
    }
    Some((line, None, after))
}

/// `(line)` or `(line,col)` at `at`, as tsc and MSBuild write them.
fn paren_position(text: &[char], at: usize) -> Option<(u32, Option<u32>, usize)> {
    if text.get(at) != Some(&'(') {
        return None;
    }
    let (line, after) = number(text, at + 1);
    let line = line?;
    match text.get(after) {
        Some(')') => Some((line, None, after + 1)),
        Some(',') => {
            let (column, end) = number(text, after + 1);
            (text.get(end) == Some(&')')).then_some((line, Some(column?), end + 1))
        }
        _ => None,
    }
}

/// The path in the word `text[start..end]`, if there is one.
fn word_path(text: &[char], mut start: usize, end: usize, out: &mut Vec<Span>) {
    let word = &text[start..end];
    if contains(word, "://") {
        return;
    }
    // `--manifest-path=...` is split at `=` already; a leading `+++`/`---` is its own word.
    while start < end && matches!(text[start], '+' | '*' | '•' | '·' | '›' | '»') {
        start += 1;
    }
    // The path runs to `::` (pytest node ids) or to a `:` before a line number.
    let mut path_end = start;
    let mut position = None;
    while path_end < end {
        if text[path_end] == ':' {
            if text.get(path_end + 1) == Some(&':') {
                break;
            }
            if let Some(found) = colon_position(text, path_end) {
                position = Some(found);
                break;
            }
            // `C:\` and `C:/` belong to a Windows path.
            let drive = path_end == start + 1 && matches!(text.get(path_end + 1), Some('\\' | '/'));
            if !drive {
                break;
            }
        }
        path_end += 1;
    }
    let path_end = trim_path(text, start, path_end);
    if path_end <= start {
        return;
    }
    let path: String = text[start..path_end].iter().collect();
    if !looks_like_path(&path, false) {
        return;
    }
    let mut span = Span {
        kind: Kind::Path,
        start,
        end: path_end,
        target: path,
        line: None,
        column: None,
    };
    if let Some((line, column, after)) = position {
        span.line = Some(line);
        span.column = column;
        span.end = after;
    } else if path_end == end
        && let Some((line, column, after)) = paren_position(text, end)
    {
        span.line = Some(line);
        span.column = column;
        span.end = after;
    }
    out.push(span);
}

fn contains(haystack: &[char], needle: &str) -> bool {
    let needle: Vec<char> = needle.chars().collect();
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_slice())
}

/// Drops trailing punctuation a sentence or a listing adds after a path.
fn trim_path(text: &[char], start: usize, mut end: usize) -> usize {
    while end > start && matches!(text[end - 1], '.' | ',' | ':' | ';' | '!' | '?' | '…') {
        // Keep `.` and `..` themselves.
        let word = &text[start..end];
        if word.iter().all(|&c| c == '.') {
            break;
        }
        end -= 1;
    }
    end
}

/// Whether `s` reads as a file path. `quoted` paths may hold spaces.
fn looks_like_path(s: &str, quoted: bool) -> bool {
    if s.is_empty() || s.chars().any(|c| c.is_control()) || (!quoted && s.contains(' ')) {
        return false;
    }
    if s.contains("://") {
        return false;
    }
    let has_alnum = s.chars().any(|c| c.is_alphanumeric());
    if let Some(rest) = s.strip_prefix('/') {
        // `/` alone, `//comment` and `/1/2` aren't paths.
        return !rest.is_empty() && !rest.starts_with('/') && s.chars().any(char::is_alphabetic);
    }
    if s.starts_with("~/") || s.starts_with("./") || s.starts_with("../") {
        return s.len() > 2 && has_alnum;
    }
    let bytes = s.as_bytes();
    if bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    if s.contains('/') {
        return relative_with_slash(s, quoted);
    }
    file_name(s, quoted)
}

/// `src/main.rs`, `docs/`, `a/b/c`: segments of name characters with a letter somewhere, not
/// a fraction or date (`1/2`, `2024/01/02`), not `and/or` style word pairs without a file part.
fn relative_with_slash(s: &str, quoted: bool) -> bool {
    // `@scope/package@1.0` is an npm package.
    if s.starts_with('/') || s.starts_with('@') || s.contains("//") {
        return false;
    }
    let segments: Vec<&str> = s.trim_end_matches('/').split('/').collect();
    if segments.iter().any(|seg| seg.is_empty()) {
        return false;
    }
    if !s.chars().any(char::is_alphabetic) {
        return false;
    }
    let valid = |seg: &&str| {
        seg.chars().all(|c| {
            c.is_alphanumeric()
                || !c.is_ascii()
                || matches!(
                    c,
                    '.' | '_' | '-' | '+' | '@' | '~' | '%' | '#' | '$' | '&' | '!'
                )
                || quoted && c == ' '
        })
    };
    if !segments.iter().all(valid) {
        return false;
    }
    // Two short words joined by a slash (`and/or`, `w/o`, `I/O`) read as prose unless the
    // last one is a file name.
    let last = segments.last().copied().unwrap_or_default();
    segments.len() > 2
        || s.ends_with('/')
        || file_name(last, quoted)
        || segments[0].len() > 3
        || last.len() > 3
}

/// `main.rs`, `Cargo.toml`, `Makefile`, `.gitignore`: a name with a known extension, or a
/// known file name.
fn file_name(s: &str, quoted: bool) -> bool {
    if NAMES.contains(&s) || DOTFILES.contains(&s) {
        return true;
    }
    let Some((stem, ext)) = s.rsplit_once('.') else {
        return false;
    };
    stem.chars().any(char::is_alphanumeric)
        && stem.chars().all(|c| {
            c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@') || quoted && c == ' '
        })
        && EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

/// Dotfiles that are files on their own.
#[rustfmt::skip]
const DOTFILES: &[&str] = &[
    ".gitignore", ".gitattributes", ".gitmodules", ".editorconfig", ".env", ".envrc", ".bashrc",
    ".zshrc", ".zshenv", ".zprofile", ".profile", ".bash_profile", ".vimrc", ".npmrc", ".nvmrc",
    ".prettierrc", ".eslintrc", ".dockerignore", ".tool-versions", ".rustfmt.toml",
];
