use super::*;

crate::snapshot::record!(
    Text {
        cell,
        direction,
        italic,
        alphabet,
        spacing
    },
    |v| v.alphabet <= 3
        && (1..=1024).contains(&v.cell.0)
        && (1..=1024).contains(&v.cell.1)
        && v.italic.unsigned_abs() <= 360
        && v.direction.unsigned_abs() <= 360
);
crate::snapshot::record!(Figure { closed, points }, |v| v.points.len() <= MAX_POINTS);
crate::snapshot::record!(Regis {
    lexer, command, canvas, colors, pos, write, temp, text, saved_text, address, multiplier,
    positions, figure, center_mode, arc, filling, macros, alphabets, alphabet_names,
    load_alphabet, load_char, load_rows, expansion, dirty
} default { tokens, depth, reports }, |v| {
    (1..=3).contains(&v.load_alphabet)
        && v.alphabets.iter().all(|set| set.len() <= 96)
        && v.load_rows.len() <= 16
        && v.positions.len() <= MAX_STACK
        && v.macros.iter().flatten().all(|m|m.len() <= MAX_MACRO)
        && v.expansion <= MAX_EXPANSION
        && (0..=1000).contains(&v.multiplier)
        && [v.address.0,v.address.1,v.address.2,v.address.3].into_iter()
            .all(|a| a.unsigned_abs() <= 1_000_000)
});
