use crate::terminal::Terminal;

#[test]
fn translates_g0_dec_vertical_line() {
    let mut terminal = Terminal::new(1, 3);

    terminal.process(b"A\x1b(0x\x1b(BB");

    assert_eq!(terminal.screen().cell(0, 0).unwrap().contents(), "A");
    assert_eq!(terminal.screen().cell(0, 1).unwrap().contents(), "│");
    assert_eq!(terminal.screen().cell(0, 2).unwrap().contents(), "B");
}

#[test]
fn translates_g1_dec_vertical_line() {
    let mut terminal = Terminal::new(1, 3);

    terminal.process(b"A\x1b)0\x0ex\x0fB");

    assert_eq!(terminal.screen().cell(0, 0).unwrap().contents(), "A");
    assert_eq!(terminal.screen().cell(0, 1).unwrap().contents(), "│");
    assert_eq!(terminal.screen().cell(0, 2).unwrap().contents(), "B");
}

#[test]
fn preserves_utf8_vertical_line() {
    let mut terminal = Terminal::new(1, 3);

    terminal.process("A│B".as_bytes());

    assert_eq!(terminal.screen().cell(0, 0).unwrap().contents(), "A");
    assert_eq!(terminal.screen().cell(0, 1).unwrap().contents(), "│");
    assert_eq!(terminal.screen().cell(0, 2).unwrap().contents(), "B");
}

#[test]
fn does_not_translate_csi_while_dec_graphics_is_active() {
    let mut terminal = Terminal::new(1, 2);

    terminal.process(b"\x1b(0\x1b[31mx");

    let cell = terminal.screen().cell(0, 0).unwrap();
    assert_eq!(cell.contents(), "│");
    assert_eq!(cell.fgcolor(), vt100::Color::Idx(1));
}

#[test]
fn normalizes_hvp_to_cup() {
    let mut terminal = Terminal::new(3, 3);

    terminal.process(b"\x1b[2;3fX");

    assert_eq!(terminal.screen().cell(1, 2).unwrap().contents(), "X");
}

#[test]
fn normalizes_hvp_while_dec_graphics_is_active() {
    let mut terminal = Terminal::new(3, 3);

    terminal.process(b"\x1b(0\x1b[2;3fx");

    assert_eq!(terminal.screen().cell(1, 2).unwrap().contents(), "│");
}

#[test]
fn tracks_application_cursor_mode_across_process_calls() {
    let mut terminal = Terminal::new(1, 1);

    terminal.process(b"\x1b[?");
    terminal.process(b"1h");

    assert!(terminal.application_cursor_keys());

    terminal.process(b"\x1b[");
    terminal.process(b"?1l");

    assert!(!terminal.application_cursor_keys());
}

#[test]
fn paste_is_unwrapped_by_default() {
    let terminal = Terminal::new(1, 1);

    assert!(!terminal.screen().bracketed_paste());
    assert_eq!(terminal.paste_bytes("hello"), b"hello");
    assert_eq!(terminal.paste_bytes(""), b"");
}

#[test]
fn paste_follows_bracketed_paste_mode_changes() {
    let mut terminal = Terminal::new(1, 1);

    terminal.process(b"\x1b[?1h");
    assert_eq!(terminal.paste_bytes("text"), b"text");

    terminal.process(b"\x1b[?2004h");
    assert!(terminal.screen().bracketed_paste());
    assert_eq!(terminal.paste_bytes("text"), b"\x1b[200~text\x1b[201~");
    assert_eq!(terminal.paste_bytes(""), b"\x1b[200~\x1b[201~");

    terminal.process(b"\x1b[?2004l");
    assert!(!terminal.screen().bracketed_paste());
    assert_eq!(terminal.paste_bytes("text"), b"text");

    terminal.process(b"\x1b[?1;2004h");
    assert!(terminal.screen().bracketed_paste());
    assert_eq!(terminal.paste_bytes("text"), b"\x1b[200~text\x1b[201~");
    terminal.process(b"\x1b[?2004;1l");
    assert!(!terminal.screen().bracketed_paste());
    assert_eq!(terminal.paste_bytes("text"), b"text");
}

#[test]
fn paste_mode_changes_only_after_split_sequences_complete() {
    let enable = b"\x1b[?2004h";
    let disable = b"\x1b[?2004l";

    for split in 1..enable.len() {
        let mut terminal = Terminal::new(1, 1);

        terminal.process(&enable[..split]);
        assert_eq!(terminal.paste_bytes("x"), b"x", "enable split at {split}");
        terminal.process(&enable[split..]);
        assert_eq!(terminal.paste_bytes("x"), b"\x1b[200~x\x1b[201~", "enable split at {split}");

        terminal.process(&disable[..split]);
        assert_eq!(terminal.paste_bytes("x"), b"\x1b[200~x\x1b[201~", "disable split at {split}");
        terminal.process(&disable[split..]);
        assert_eq!(terminal.paste_bytes("x"), b"x", "disable split at {split}");
    }
}

#[test]
fn paste_preserves_multiline_unicode_and_control_bytes() {
    let mut terminal = Terminal::new(1, 1);
    // This tests encoding only; an embedded paste-end marker can terminate
    // the outer terminal's bracketed-paste event before it reaches this method.
    let text = "line 1\r\n雪🙂\t\0\x1b[201~\x7f\nend";

    assert_eq!(terminal.paste_bytes(text), b"line 1\r\n\xe9\x9b\xaa\xf0\x9f\x99\x82\t\0\x1b[201~\x7f\nend");

    terminal.process(b"\x1b[?2004h");
    assert_eq!(terminal.paste_bytes(text), b"\x1b[200~line 1\r\n\xe9\x9b\xaa\xf0\x9f\x99\x82\t\0\x1b[201~\x7f\nend\x1b[201~");
}

#[test]
fn paste_follows_mode_across_alternate_screen_switches() {
    let mut terminal = Terminal::new(1, 1);

    terminal.process(b"\x1b[?2004h\x1b[?1049h");
    assert!(terminal.screen().alternate_screen());
    assert!(terminal.screen().bracketed_paste());
    assert_eq!(terminal.paste_bytes("x"), b"\x1b[200~x\x1b[201~");

    terminal.process(b"\x1b[?2004l\x1b[?1049l");
    assert!(!terminal.screen().alternate_screen());
    assert!(!terminal.screen().bracketed_paste());
    assert_eq!(terminal.paste_bytes("x"), b"x");

    terminal.process(b"\x1b[?1049h");
    assert!(terminal.screen().alternate_screen());
    assert_eq!(terminal.paste_bytes("x"), b"x");
    terminal.process(b"\x1b[?2004h\x1b[?1049l");
    assert!(!terminal.screen().alternate_screen());
    assert!(terminal.screen().bracketed_paste());
    assert_eq!(terminal.paste_bytes("x"), b"\x1b[200~x\x1b[201~");
}
