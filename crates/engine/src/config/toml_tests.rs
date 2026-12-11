use super::*;

fn get<'t>(t: &'t Table, path: &str) -> &'t Value {
    let mut table = t;
    let mut parts = path.split('.').peekable();
    loop {
        let item = table
            .get(parts.next().unwrap())
            .unwrap_or_else(|| panic!("missing {path}"));
        if parts.peek().is_none() {
            return &item.value;
        }
        let Value::Table(next) = &item.value else {
            panic!("{path} is not a table")
        };
        table = next;
    }
}

fn err(src: &str) -> ParseError {
    parse(src).expect_err(src)
}

fn s(v: &str) -> Value {
    Value::String(v.into())
}

#[test]
fn parses_scalars() {
    let t = parse(
        r#"
# comment
a = "basic \"q\" \\ \t \n \u00e9 \U0001F600"  # trailing comment
b = 'C:\literal\path'
c = 42
d = -17
e = +1_000
f = 0xdead_BEEF
g = 0o755
h = 0b1010
i = 3.25
j = -1e-3
k = 6.02E+23
l = true
m = false
n = inf
o = -inf
p = 0
q = 1_0.5_0
"#,
    )
    .unwrap();
    assert_eq!(*get(&t, "a"), s("basic \"q\" \\ \t \n é 😀"));
    assert_eq!(*get(&t, "b"), s("C:\\literal\\path"));
    assert_eq!(*get(&t, "c"), Value::Integer(42));
    assert_eq!(*get(&t, "d"), Value::Integer(-17));
    assert_eq!(*get(&t, "e"), Value::Integer(1000));
    assert_eq!(*get(&t, "f"), Value::Integer(0xdead_beef));
    assert_eq!(*get(&t, "g"), Value::Integer(0o755));
    assert_eq!(*get(&t, "h"), Value::Integer(10));
    assert_eq!(*get(&t, "i"), Value::Float(3.25));
    assert_eq!(*get(&t, "j"), Value::Float(-1e-3));
    assert_eq!(*get(&t, "k"), Value::Float(6.02e23));
    assert_eq!(*get(&t, "l"), Value::Boolean(true));
    assert_eq!(*get(&t, "m"), Value::Boolean(false));
    assert_eq!(*get(&t, "n"), Value::Float(f64::INFINITY));
    assert_eq!(*get(&t, "o"), Value::Float(f64::NEG_INFINITY));
    assert_eq!(*get(&t, "p"), Value::Integer(0));
    assert_eq!(*get(&t, "q"), Value::Float(10.5));
    assert!(
        matches!(parse("x = nan").unwrap().get("x").unwrap().value, Value::Float(f) if f.is_nan())
    );
}

#[test]
fn parses_keys_and_tables() {
    let t = parse(
        "top = 1\n\"quoted key\" = 2\n'lit' = 3\na.b . c = 4\n\n[font]\nsize = 14\n[window.padding]\nx = 1\n[ \"q\" . r ]\ny = 2\r\n",
    )
    .unwrap();
    assert_eq!(*get(&t, "top"), Value::Integer(1));
    assert_eq!(*get(&t, "quoted key"), Value::Integer(2));
    assert_eq!(*get(&t, "lit"), Value::Integer(3));
    assert_eq!(*get(&t, "a.b.c"), Value::Integer(4));
    assert_eq!(*get(&t, "font.size"), Value::Integer(14));
    assert_eq!(*get(&t, "window.padding.x"), Value::Integer(1));
    assert_eq!(*get(&t, "q.r.y"), Value::Integer(2));
    let names: Vec<_> = t.entries.iter().map(|(k, _, _)| k.as_str()).collect();
    assert_eq!(
        names,
        ["top", "quoted key", "lit", "a", "font", "window", "q"]
    );
}

#[test]
fn parses_arrays_and_inline_tables() {
    let t = parse(
        "a = [1, 2, 3]\nb = [\n  \"x\", # first\n  'y',\n\n]\nc = []\nd = [[1], [\"mixed\", 2.5]]\ne = { x = 12, y.z = 10 }\nf = {}\ng = [{ k = true }]\n",
    )
    .unwrap();
    let ints = |v: &[i64]| {
        Value::Array(
            v.iter()
                .map(|&i| Item {
                    value: Value::Integer(i),
                    pos: Pos::default(),
                })
                .collect(),
        )
    };
    let strip = |v: &Value| -> Value {
        fn strip(v: &Value) -> Value {
            match v {
                Value::Array(items) => Value::Array(
                    items
                        .iter()
                        .map(|i| Item {
                            value: strip(&i.value),
                            pos: Pos::default(),
                        })
                        .collect(),
                ),
                other => other.clone(),
            }
        }
        strip(v)
    };
    assert_eq!(strip(get(&t, "a")), ints(&[1, 2, 3]));
    let Value::Array(b) = get(&t, "b") else {
        panic!()
    };
    assert_eq!(
        b.iter().map(|i| i.value.clone()).collect::<Vec<_>>(),
        [s("x"), s("y")]
    );
    assert_eq!(b[1].pos, Pos { line: 4, col: 3 });
    assert_eq!(*get(&t, "c"), Value::Array(Vec::new()));
    let Value::Array(d) = get(&t, "d") else {
        panic!()
    };
    assert_eq!(d.len(), 2);
    assert_eq!(*get(&t, "e.x"), Value::Integer(12));
    assert_eq!(*get(&t, "e.y.z"), Value::Integer(10));
    assert!(matches!(get(&t, "f"), Value::Table(t) if t.entries.is_empty()));
    let Value::Array(g) = get(&t, "g") else {
        panic!()
    };
    assert!(matches!(&g[0].value, Value::Table(t) if t.get("k").is_some()));
}

#[test]
fn records_positions() {
    let t = parse("\n[font]\n  size =   14\n").unwrap();
    let Value::Table(font) = get(&t, "font") else {
        panic!()
    };
    let (_, key_pos, item) = &font.entries[0];
    assert_eq!(*key_pos, Pos { line: 3, col: 3 });
    assert_eq!(item.pos, Pos { line: 3, col: 12 });
}

#[test]
fn reports_errors_with_line_and_column() {
    let cases = [
        ("a = ", 1, 5, "expected a value"),
        ("a = 1\nb = \"open", 2, 10, "unterminated string"),
        ("a = 'open\nb = 1", 1, 10, "unterminated string"),
        ("a = 1 2", 1, 7, "expected end of line"),
        ("a = 1\na = 2", 2, 1, "duplicate key `a`"),
        ("[t]\n[t]", 2, 1, "defined twice"),
        ("a = 1\n[a]", 2, 2, "already defined as a value"),
        ("a = 1\na.b = 2", 2, 1, "already defined as a value"),
        ("t = { x = 1 }\n[t]", 2, 2, "already defined as a value"),
        ("t = { x = 1 }\nt.y = 2", 2, 1, "already defined as a value"),
        ("[[t]]", 1, 2, "arrays of tables"),
        ("a = \"\"\"x\"\"\"", 1, 5, "multi-line strings"),
        ("a = '''x'''", 1, 5, "multi-line strings"),
        ("a = 1979-05-27", 1, 5, "dates"),
        ("a = 07:32:00", 1, 5, "dates"),
        ("a = 1__0", 1, 5, "invalid number"),
        ("a = _1", 1, 5, "expected a value"),
        ("a = 1_", 1, 5, "invalid number"),
        ("a = 01", 1, 5, "invalid number"),
        ("a = 1.", 1, 5, "invalid number"),
        ("a = .5", 1, 5, "expected a value"),
        ("a = 0xg", 1, 5, "invalid number"),
        ("a = -0x1", 1, 5, "invalid number"),
        ("a = 99999999999999999999", 1, 5, "invalid number"),
        ("a = \"\\q\"", 1, 8, "invalid escape"),
        ("a = \"\\u12\"", 1, 8, "hex digits"),
        ("a = \"\\uD800\"", 1, 8, "not a unicode scalar"),
        ("a = [1, 2", 1, 10, "expected `]`"),
        ("a = [1 2]", 1, 8, "expected `]`"),
        ("a = { x = 1 y = 2 }", 1, 13, "expected `}`"),
        ("= 1", 1, 1, "expected a key"),
        ("a 1", 1, 3, "expected `=`"),
        ("a = tru", 1, 5, "expected a value"),
        ("a = \"x\u{1}\"", 1, 7, "control character"),
        ("# \u{7f}", 1, 3, "control character in comment"),
        ("é = 1", 1, 1, "expected a key"),
        ("x = 'é' é", 1, 9, "expected end of line"),
    ];
    for (src, line, col, message) in cases {
        let e = err(src);
        assert!(e.message.contains(message), "{src:?}: {e}");
        assert_eq!((e.pos.line, e.pos.col), (line, col), "{src:?}: {e}");
    }
}

#[test]
fn deep_nesting_is_an_error_not_a_stack_overflow() {
    let deep = 1_000_000;
    let dotted = vec!["a"; deep].join(".");
    for src in [
        format!("a = {}", "[".repeat(deep)),
        format!("a = {}", "{ b = ".repeat(deep)),
        format!("a = [{}", "{ b = [".repeat(deep)),
        format!("{dotted} = 1"),
        format!("[{dotted}]\nx = 1"),
        format!("a = {{ {dotted} = 1 }}"),
    ] {
        let e = err(&src);
        assert_eq!(e.message, "nested too deeply", "{}", &src[..20]);
    }
    let ok = |levels: usize| {
        let src = format!("a = {}1{}", "[".repeat(levels), "]".repeat(levels));
        parse(&src).is_ok()
    };
    assert!(ok(MAX_DEPTH) && !ok(MAX_DEPTH + 1));
    let keys = |n: usize| parse(&format!("{} = 1", vec!["k"; n].join("."))).is_ok();
    assert!(keys(MAX_DEPTH) && !keys(MAX_DEPTH + 1));
}

#[test]
fn long_lines_and_big_tables_parse_in_linear_time() {
    let time = |n: usize| {
        let line = format!("a = [{}] # é", vec!["\"é\""; n].join(","));
        let start = std::time::Instant::now();
        let table = parse(&line).unwrap();
        let Value::Array(items) = get(&table, "a") else {
            panic!("not an array")
        };
        assert_eq!(items[n - 1].pos.col as usize, 6 + 4 * (n - 1));
        start.elapsed()
    };
    // Best of five, so a busy machine doesn't decide it.
    let best = |n: usize| (0..5).map(|_| time(n)).min().unwrap();
    let (short, long) = (best(10_000), best(80_000));
    // Recounting the line for every position made this about 64 times slower.
    assert!(
        long < short * 24,
        "{short:?} for 10 000, {long:?} for 80 000"
    );

    let keys = |n: usize| (0..n).map(|i| format!("k{i} = 1\n")).collect::<String>();
    assert!(parse(&keys(MAX_KEYS)).is_ok());
    let e = err(&keys(MAX_KEYS + 1));
    assert_eq!(
        (e.pos.line, e.message.as_str()),
        (1025, "more than 1024 keys in one table")
    );
    let dotted: String = (0..=MAX_KEYS).map(|i| format!("t.k{i} = 1\n")).collect();
    assert!(err(&dotted).message.starts_with("more than"));
}
