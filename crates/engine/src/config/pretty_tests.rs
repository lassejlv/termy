use super::prettify;

#[test]
fn spacing_quotes_and_blank_lines_become_canonical() {
    let src = "\n\n# Termy\n[ font ]\n\n\"family\"=\"Menlo\"\nsize   =14.0\n\n\n\n[window]\npadding={x=12,y  =  8}\n\n\n";
    let want = "# Termy\n[font]\nfamily = \"Menlo\"\nsize = 14.0\n\n[window]\npadding = { x = 12, y = 8 }\n";
    assert_eq!(prettify(src).unwrap(), want);
}

#[test]
fn comments_stay_and_trailing_ones_line_up() {
    let src = "[general]\nwarn_on_quit = false # ask\nshow_debug_overlay = false   # fps\n#   kept  as is\n[font] # the font\n";
    let want = "[general]\nwarn_on_quit = false        # ask\nshow_debug_overlay = false  # fps\n\n#   kept  as is\n[font]  # the font\n";
    assert_eq!(prettify(src).unwrap(), want);
}

#[test]
fn a_header_follows_one_blank_line_with_its_comments() {
    let src = "a = 1\n# about b\n[b]\nc = 2\n";
    assert_eq!(prettify(src).unwrap(), "a = 1\n\n# about b\n[b]\nc = 2\n");
}

#[test]
fn arrays_go_on_one_line_unless_long_or_commented() {
    let src = "[shell]\nargs=[ \"-l\" ,\"-i\", ]\n[theme]\npalette = [\n  \"#000000\", # black\n  \"#ff0000\"\n]\n";
    let want = "[shell]\nargs = [\"-l\", \"-i\"]\n\n[theme]\npalette = [\n    \"#000000\",  # black\n    \"#ff0000\",\n]\n";
    assert_eq!(prettify(src).unwrap(), want);
    let long: Vec<String> = (0..16).map(|i| format!("\"#{i:06x}\"")).collect();
    let out = prettify(&format!("palette = [{}]\n", long.join(","))).unwrap();
    assert!(out.starts_with("palette = [\n    \"#000000\",\n"), "{out}");
    assert!(out.ends_with("    \"#00000f\",\n]\n"), "{out}");
}

#[test]
fn keys_keep_quotes_they_need_and_strings_stay_as_written() {
    let src = "[keybindings]\n\"ctrl+shift+c\" = 'copy'\n\"plain\" = \"a\\tb # not a comment\"\na . b = 0x1F\n";
    let want =
        "[keybindings]\n\"ctrl+shift+c\" = 'copy'\nplain = \"a\\tb # not a comment\"\na.b = 0x1F\n";
    assert_eq!(prettify(src).unwrap(), want);
}

#[test]
fn the_result_parses_to_the_same_config_and_is_stable() {
    let example = include_str!("legacy_samples/custom_config.toml");
    let once = prettify(example).unwrap();
    assert_eq!(
        prettify(&once).unwrap(),
        once,
        "prettifying twice changes nothing"
    );
    let (a, _) = crate::Config::from_toml_str(example).unwrap();
    let (b, _) = crate::Config::from_toml_str(&once).unwrap();
    assert_eq!(a, b);
}

#[test]
fn a_file_that_does_not_parse_is_refused() {
    assert!(prettify("[font\nsize = 1\n").is_err());
    assert!(prettify("a = \"open\n").is_err());
}

#[test]
fn crlf_becomes_lf() {
    assert_eq!(prettify("a = 1\r\nb = 2\r\n").unwrap(), "a = 1\nb = 2\n");
}
