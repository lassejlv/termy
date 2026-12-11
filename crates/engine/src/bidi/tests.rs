use super::*;

/// The Unicode 17.0 conformance files: sampled copies in the repository (every 40th test),
/// the full ones from `tools/fetch_bidi_tests.sh` for the ignored tests.
fn data(name: &str, full: bool) -> String {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    let path = if full {
        format!("{dir}/ucd/{name}.txt")
    } else {
        format!("{dir}/{name}-sample.txt")
    };
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{path}: {e} (run crates/engine/tools/fetch_bidi_tests.sh)"))
}

fn class_named(name: &str) -> BidiClass {
    CLASSES[[
        "L", "R", "AL", "EN", "ES", "ET", "AN", "CS", "NSM", "BN", "B", "S", "WS", "ON", "LRE",
        "LRO", "RLE", "RLO", "PDF", "LRI", "RLI", "FSI", "PDI",
    ]
    .iter()
    .position(|&n| n == name)
    .unwrap_or_else(|| panic!("class {name}"))]
}

/// Levels as the files write them: `x` for removed characters.
fn shown_levels(bidi: &Bidi, line_levels: &[u8]) -> Vec<Option<u8>> {
    (0..line_levels.len())
        .map(|i| (!bidi.is_removed(i)).then_some(line_levels[i]))
        .collect()
}

fn shown_order(bidi: &Bidi, order: &[usize]) -> Vec<usize> {
    order
        .iter()
        .copied()
        .filter(|&i| !bidi.is_removed(i))
        .collect()
}

fn parse_levels(s: &str) -> Vec<Option<u8>> {
    s.split_whitespace()
        .map(|l| (l != "x").then(|| l.parse().unwrap()))
        .collect()
}

fn parse_order(s: &str) -> Vec<usize> {
    s.split_whitespace().map(|i| i.parse().unwrap()).collect()
}

fn bidi_test(full: bool) -> usize {
    let text = data("BidiTest", full);
    let (mut levels, mut order) = (Vec::new(), Vec::new());
    let mut bidi = Bidi::default();
    let (mut line_levels, mut line_order) = (Vec::new(), Vec::new());
    let mut cases = 0;
    let mut failures = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap().trim();
        if let Some(l) = line.strip_prefix("@Levels:") {
            levels = parse_levels(l);
            continue;
        }
        if let Some(o) = line.strip_prefix("@Reorder:") {
            order = parse_order(o);
            continue;
        }
        let Some((classes, bits)) = line.split_once(';') else {
            continue;
        };
        let classes: Vec<BidiClass> = classes.split_whitespace().map(class_named).collect();
        let bits: u8 = bits.trim().parse().unwrap();
        for (bit, dir) in [
            (1, Direction::Auto),
            (2, Direction::Ltr),
            (4, Direction::Rtl),
        ] {
            if bits & bit == 0 {
                continue;
            }
            cases += 1;
            bidi.resolve_classes(&classes, dir);
            bidi.line(0..classes.len(), &mut line_levels, &mut line_order);
            let got = (
                shown_levels(&bidi, &line_levels),
                shown_order(&bidi, &line_order),
            );
            if got != (levels.clone(), order.clone()) && failures.len() < 10 {
                failures.push(format!(
                    "{line} {dir:?}: got {got:?}, want {levels:?} {order:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    cases
}

fn bidi_character_test(full: bool) -> usize {
    let text = data("BidiCharacterTest", full);
    let mut bidi = Bidi::default();
    let (mut line_levels, mut line_order) = (Vec::new(), Vec::new());
    let mut cases = 0;
    let mut failures = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split(';').collect();
        let chars: Vec<char> = f[0]
            .split_whitespace()
            .map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap())
            .collect();
        let dir = match f[1] {
            "0" => Direction::Ltr,
            "1" => Direction::Rtl,
            _ => Direction::Auto,
        };
        let paragraph: u8 = f[2].parse().unwrap();
        cases += 1;
        bidi.resolve(chars.iter().copied(), dir);
        bidi.line(0..chars.len(), &mut line_levels, &mut line_order);
        let got = (
            bidi.paragraph_level(0),
            shown_levels(&bidi, &line_levels),
            shown_order(&bidi, &line_order),
        );
        let want = (paragraph, parse_levels(f[3]), parse_order(f[4]));
        if got != want && failures.len() < 10 {
            failures.push(format!("{line}: got {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    cases
}

#[test]
fn bidi_test_sample() {
    assert!(bidi_test(false) > 1000);
}

#[test]
fn bidi_character_test_sample() {
    assert!(bidi_character_test(false) > 1000);
}

/// Every case of BidiTest.txt.
#[test]
#[ignore = "needs the full UCD files: crates/engine/tools/fetch_bidi_tests.sh"]
fn bidi_test_full() {
    assert_eq!(bidi_test(true), 770_241);
}

/// Every case of BidiCharacterTest.txt.
#[test]
#[ignore = "needs the full UCD files: crates/engine/tools/fetch_bidi_tests.sh"]
fn bidi_character_test_full() {
    assert_eq!(bidi_character_test(true), 91_707);
}

#[test]
fn properties() {
    assert_eq!(bidi_class('a'), BidiClass::L);
    assert_eq!(bidi_class('\u{5d0}'), BidiClass::R);
    assert_eq!(bidi_class('\u{627}'), BidiClass::AL);
    assert_eq!(bidi_class('\u{661}'), BidiClass::AN);
    assert_eq!(bidi_class('\u{2067}'), BidiClass::RLI);
    // Unassigned code points in right-to-left blocks default to R and AL.
    assert_eq!(bidi_class('\u{5ff}'), BidiClass::R);
    assert_eq!(bidi_class('\u{8ff}'), BidiClass::NSM);
    assert!(is_mirrored('(') && is_mirrored('\u{221b}') && !is_mirrored('a'));
    assert_eq!(mirror('«'), Some('»'));
    assert_eq!(
        mirror('\u{221b}'),
        None,
        "mirrored, but no mirror character"
    );
    assert_eq!(bracket('\u{2329}'), Some((0x3009, true)));
    assert_eq!(bracket('\u{3009}'), Some((0x3009, false)));
}

#[test]
fn a_mixed_paragraph() {
    let mut bidi = Bidi::default();
    // "car is AUTO in hebrew": english, then hebrew with a number.
    let text: Vec<char> = "car \u{5de}\u{5db}\u{5d5}\u{5e0}\u{5d9}\u{5ea} 12."
        .chars()
        .collect();
    bidi.resolve(text.iter().copied(), Direction::Auto);
    assert_eq!(bidi.paragraph_level(0), 0);
    let (mut levels, mut order) = (Vec::new(), Vec::new());
    bidi.line(0..text.len(), &mut levels, &mut order);
    assert_eq!(levels, [0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 2, 2, 0]);
    assert_eq!(order, [0, 1, 2, 3, 11, 12, 10, 9, 8, 7, 6, 5, 4, 13]);
}
