//! ReGIS (DCS p): drawing on the 800 x 480 bitmap laid over the text area.

mod common;

use common::*;
use termy_engine::{ImagePlacement, Terminal};

fn screen() -> Terminal {
    let mut t = term(80, 24);
    t.set_cell_pixel_size(10, 20);
    t.set_regis_reports(true);
    t
}

#[test]
fn reports_require_opt_in_and_never_echo_punctuation() {
    let mut t = term(80, 24);
    regis(&mut t, "R(PEL)");
    assert!(t.take_output().is_none());
    t.set_regis_reports(true);
    regis(&mut t, "L(A1\"bad;name\")R(L)");
    assert!(t.take_output().is_none());
    regis(
        &mut t,
        &format!("W({}{})", "(".repeat(3000), ")".repeat(3000)),
    );
    regis(&mut t, "R(P)");
    assert_eq!(reply(&mut t), "[0,0]\r");
}

/// A ReGIS string that goes on from the last one's state (Pm 0).
fn regis(t: &mut Terminal, body: &str) {
    t.feed(format!("\x1bP0p{body}\x1b\\").as_bytes());
}

fn layers(t: &Terminal) -> Vec<ImagePlacement> {
    let mut out = Vec::new();
    t.image_placements(&mut out);
    out
}

/// The bitmap's pixel at (x, y).
fn at(t: &Terminal, x: u32, y: u32) -> [u8; 4] {
    let l = layers(t);
    assert_eq!(l.len(), 1, "one bitmap");
    let img = t.image(l[0].image).unwrap();
    assert_eq!((img.width, img.height), (800, 480));
    let i = ((y * img.width + x) * 4) as usize;
    img.rgba[i..i + 4].try_into().unwrap()
}

const CLEAR: [u8; 4] = [0, 0, 0, 0];
/// VT340 color 2 (80% 13% 13%) and 3 (20% 80% 20%).
const RED: [u8; 4] = [204, 33, 33, 255];
const GREEN: [u8; 4] = [51, 204, 51, 255];

#[test]
fn vectors_positions_and_the_overlay() {
    let mut t = screen();
    regis(&mut t, "S(E)W(I2)P[100,100]V[200,100][+0,+50];P[10,10]");
    assert_eq!(
        (at(&t, 100, 100), at(&t, 200, 100), at(&t, 150, 100)),
        (RED, RED, RED)
    );
    assert_eq!(at(&t, 200, 150), RED, "relative");
    assert_eq!(
        (at(&t, 99, 100), at(&t, 300, 300)),
        (CLEAR, CLEAR),
        "the rest shows the text"
    );
    let l = &layers(&t)[0];
    assert_eq!(
        (l.x, l.y, l.cols, l.rows),
        (0, 0, 80, 24),
        "over the whole text area"
    );
    // Pixel vectors: 0 right, 2 up, 6 down, scaled by the multiplier.
    regis(&mut t, "W(I3)P[400,400]V(P10)0000;P(P1)");
    assert_eq!((at(&t, 440, 400), at(&t, 441, 400)), (GREEN, CLEAR));
    // A dot.
    regis(&mut t, "P[600,10]V[]");
    assert_ne!(at(&t, 600, 10), CLEAR);
}

#[test]
fn circles_arcs_and_fills() {
    let mut t = screen();
    regis(&mut t, "W(I2)P[400,240]C[+100]");
    assert_eq!((at(&t, 500, 240), at(&t, 400, 140)), (RED, RED));
    assert_eq!(at(&t, 400, 240), CLEAR, "the center");
    regis(&mut t, "S(E)P[400,240]C(C)[300,240]");
    assert_eq!(
        (at(&t, 200, 240), at(&t, 500, 240)),
        (RED, CLEAR),
        "C(C): the coordinate is the center"
    );
    regis(&mut t, "S(E)P[400,240]C(A90)[+100]");
    assert_eq!(
        (at(&t, 500, 240), at(&t, 400, 140), at(&t, 300, 240)),
        (RED, RED, CLEAR),
        "a quarter, counterclockwise"
    );
    regis(
        &mut t,
        "S(E)W(I3)P[10,10]F(V[100,10][100,100][10,100][10,10])",
    );
    assert_eq!((at(&t, 50, 50), at(&t, 150, 50)), (GREEN, CLEAR));
    regis(&mut t, "S(E)P[600,300]F(C[+20])");
    assert_eq!((at(&t, 600, 300), at(&t, 600, 330)), (GREEN, CLEAR));
    // A closed figure returns to its start; a curve through points.
    regis(&mut t, "S(E)P[0,400]V(B)[+50][,+50](E)");
    assert_eq!(at(&t, 25, 425), GREEN, "the diagonal back to the start");
    regis(&mut t, "S(E)P[100,400]C(S)[150,350][200,400][250,350](E)");
    assert_eq!(at(&t, 200, 400), GREEN);
}

#[test]
fn write_controls_and_the_color_map() {
    let mut t = screen();
    // Pattern 2 is dashes: 11110000, two pixels a bit.
    regis(&mut t, "W(I2,P2)P[0,0]V[63,0]");
    assert_eq!(
        (at(&t, 0, 0), at(&t, 7, 0), at(&t, 8, 0), at(&t, 16, 0)),
        (RED, RED, CLEAR, RED)
    );
    regis(&mut t, "W(P1,N1)P[0,10]V[10,10];W(N0)");
    assert_eq!(at(&t, 5, 10), CLEAR, "negated solid draws nothing");
    regis(&mut t, "W(E)P[0,0]V[63,0];W(V)");
    assert_eq!(at(&t, 0, 0), CLEAR, "erase");
    regis(&mut t, "S(M2(R))W(I2)P[0,20]V[5,20]");
    assert_eq!(
        at(&t, 3, 20),
        [255, 0, 0, 255],
        "S(M): color 2 is now pure red"
    );
    regis(&mut t, "S(M2(H120L50S100))");
    assert_eq!(at(&t, 3, 20), [255, 0, 0, 255], "DEC hue 120 is red");
    regis(&mut t, "W(I(G))P[0,30]V[5,30]");
    assert_eq!(at(&t, 3, 30), GREEN, "a color spec picks the nearest entry");
    regis(&mut t, "S(I3)W(I2,R,P4)P[0,40]V[7,40]");
    assert_eq!(
        (at(&t, 0, 40), at(&t, 2, 40)),
        ([255, 0, 0, 255], GREEN),
        "replace: off bits paint the background"
    );
}

#[test]
fn text_and_loaded_alphabets() {
    let mut t = screen();
    regis(&mut t, "W(I2)P[100,100]T'I'");
    let lit = (100..109)
        .flat_map(|x| (100..120).map(move |y| (x, y)))
        .filter(|&(x, y)| at(&t, x, y) == RED)
        .count();
    assert!(lit > 10, "{lit}");
    regis(&mut t, "S(E)L(A1\"MINE\")\"a\"FF,FF;T(A1)P[0,0]T'a'");
    assert_eq!(
        (at(&t, 0, 0), at(&t, 7, 0), at(&t, 0, 4)),
        (RED, RED, CLEAR),
        "two rows of eight"
    );
    t.feed(b"\x1bP0pR(L)\x1b\\");
    assert_eq!(reply(&mut t), "A1\"MINE\"\r");
}

#[test]
fn reports_and_macrographs() {
    let mut t = screen();
    t.feed(b"\x1bP1pP[12,34]R(P)\x1b\\");
    assert_eq!(reply(&mut t), "[12,34]\r");
    // A macrograph: 10 pixels right; run three times.
    regis(&mut t, "@:AV[+10]@;W(I2)P[0,0]@A@A@A");
    assert_eq!((at(&t, 30, 0), at(&t, 31, 0)), (RED, CLEAR));
    t.feed(b"\x1bP0pR(P)\x1b\\");
    assert_eq!(reply(&mut t), "[30,0]\r", "Pm 0 keeps the position");
    // Recursion stops.
    regis(&mut t, "@:BV[+1]@B@;P[0,200]@B");
    assert_eq!(
        (at(&t, 8, 200), at(&t, 9, 200)),
        (RED, CLEAR),
        "eight levels deep"
    );
    // Pm 1 resets the state: the default gray.
    t.feed(b"\x1bP1pP[0,300]V[5,300]\x1b\\");
    assert_eq!(at(&t, 3, 300), [135, 135, 135, 255]);
}

#[test]
fn redrawn_in_place_and_split_anywhere() {
    let body = "S(E)W(I2)P[10,10]V[90,10]C[+20]T'Hi'F(V[300,300][320,300][320,320])";
    let mut whole = screen();
    regis(&mut whole, body);
    let input = format!("\x1bP1p{body}\x1b\\");
    let mut split = screen();
    for b in input.as_bytes() {
        split.feed(std::slice::from_ref(b));
    }
    let image = |t: &Terminal| t.image(layers(t)[0].image).unwrap().rgba.to_vec();
    assert_eq!(image(&whole), image(&split));
    // Another string redraws the same image.
    let id = layers(&whole)[0].image;
    regis(&mut whole, "P[700,400]V[710,400]");
    assert_eq!(layers(&whole).len(), 1);
    assert_eq!(layers(&whole)[0].image, id);
    assert_eq!(at(&whole, 705, 400), RED);
    // Erased with the screen, it is placed again.
    whole.feed(b"\x1b[2J");
    assert!(layers(&whole).is_empty());
    regis(&mut whole, "P[1,1]V[2,1]");
    assert_eq!(at(&whole, 1, 1), RED);
}

#[test]
fn random_strings_end_and_stay_bounded() {
    const ALPHABET: &[u8] = b"PVCFTWSLR@()[],;+-0123456789'\"ABEIMNPSX:. \r\n";
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let start = std::time::Instant::now();
    let mut t = screen();
    for _ in 0..300 {
        let len = (next() % 400) as usize;
        let body: Vec<u8> = (0..len)
            .map(|_| ALPHABET[(next() % ALPHABET.len() as u64) as usize])
            .collect();
        t.feed(b"\x1bP0p");
        t.feed(&body);
        t.feed(b"\x1b\\");
        let _ = t.take_output();
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(60));
    assert!(layers(&t).len() <= 1);
}
