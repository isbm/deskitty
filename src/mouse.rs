use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use vt100::{MouseProtocolEncoding, MouseProtocolMode};

/// Encodes a mouse event at already hit-tested, zero-based child coordinates.
pub fn encode_mouse(event: &MouseEvent, screen: &vt100::Screen, column: u16, row: u16) -> Option<Vec<u8>> {
    let mode = screen.mouse_protocol_mode();
    let encoding = screen.mouse_protocol_encoding();
    if mode == MouseProtocolMode::None {
        return None;
    }

    let button = |button| match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    let (mut code, release) = match event.kind {
        MouseEventKind::Down(b) => (button(b), false),
        MouseEventKind::Up(b) if mode != MouseProtocolMode::Press => (if encoding == MouseProtocolEncoding::Sgr { button(b) } else { 3 }, true),
        MouseEventKind::Drag(b) if matches!(mode, MouseProtocolMode::ButtonMotion | MouseProtocolMode::AnyMotion) => (32 + button(b), false),
        MouseEventKind::Moved if mode == MouseProtocolMode::AnyMotion => (35, false),
        MouseEventKind::ScrollUp if mode != MouseProtocolMode::Press => (64, false),
        MouseEventKind::ScrollDown if mode != MouseProtocolMode::Press => (65, false),
        MouseEventKind::ScrollLeft if mode != MouseProtocolMode::Press => (66, false),
        MouseEventKind::ScrollRight if mode != MouseProtocolMode::Press => (67, false),
        _ => return None,
    };

    if mode != MouseProtocolMode::Press {
        // Mouse protocols encode only Shift, Alt and Control. Ignore other
        // modifier bits instead of dropping a press or its matching release.
        if event.modifiers.contains(KeyModifiers::SHIFT) {
            code += 4;
        }
        if event.modifiers.contains(KeyModifiers::ALT) {
            code += 8;
        }
        if event.modifiers.contains(KeyModifiers::CONTROL) {
            code += 16;
        }
    }

    let x = u32::from(column) + 1;
    let y = u32::from(row) + 1;
    match encoding {
        MouseProtocolEncoding::Sgr => {
            let suffix = if release { 'm' } else { 'M' };
            Some(format!("\x1b[<{code};{x};{y}{suffix}").into_bytes())
        }
        MouseProtocolEncoding::Default => {
            if x > 223 || y > 223 {
                return None;
            }
            Some(vec![b'\x1b', b'[', b'M', code + 32, (x + 32) as u8, (y + 32) as u8])
        }
        MouseProtocolEncoding::Utf8 => {
            if x > 2015 || y > 2015 {
                return None;
            }
            let mut bytes = b"\x1b[M".to_vec();
            for value in [u32::from(code) + 32, x + 32, y + 32] {
                let ch = char::from_u32(value)?;
                let mut buffer = [0; 4];
                bytes.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
            }
            Some(bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser(mode: &[u8], encoding: &[u8]) -> vt100::Parser {
        let mut parser = vt100::Parser::new(24, 80, 0);
        parser.process(mode);
        parser.process(encoding);
        parser
    }

    fn event(kind: MouseEventKind, modifiers: KeyModifiers) -> MouseEvent {
        MouseEvent { kind, column: 500, row: 600, modifiers }
    }

    #[test]
    fn tracking_mode_filters_each_event_kind() {
        use MouseButton::{Left, Middle, Right};
        use MouseEventKind::*;

        let kinds = [
            Down(Left),
            Down(Middle),
            Down(Right),
            Up(Left),
            Up(Middle),
            Up(Right),
            Drag(Left),
            Drag(Middle),
            Drag(Right),
            Moved,
            ScrollUp,
            ScrollDown,
            ScrollLeft,
            ScrollRight,
        ];
        let modes: [(&[u8], [bool; 14]); 5] = [
            (b"", [false; 14]),
            (b"\x1b[?9h", [true, true, true, false, false, false, false, false, false, false, false, false, false, false]),
            (b"\x1b[?1000h", [true, true, true, true, true, true, false, false, false, false, true, true, true, true]),
            (b"\x1b[?1002h", [true, true, true, true, true, true, true, true, true, false, true, true, true, true]),
            (b"\x1b[?1003h", [true; 14]),
        ];
        for (sequence, expected) in modes {
            let parser = parser(sequence, b"\x1b[?1006h");
            for (kind, expected) in kinds.into_iter().zip(expected) {
                assert_eq!(
                    encode_mouse(&event(kind, KeyModifiers::NONE), parser.screen(), 0, 0).is_some(),
                    expected,
                    "mode {sequence:?}, event {kind:?}"
                );
            }
        }
    }

    #[test]
    fn sgr_exact_codes_for_all_events() {
        use MouseButton::{Left, Middle, Right};
        use MouseEventKind::*;

        let parser = parser(b"\x1b[?1003h", b"\x1b[?1006h");
        let cases: [(MouseEventKind, &[u8]); 14] = [
            (Down(Left), b"\x1b[<0;5;8M"),
            (Down(Middle), b"\x1b[<1;5;8M"),
            (Down(Right), b"\x1b[<2;5;8M"),
            (Up(Left), b"\x1b[<0;5;8m"),
            (Up(Middle), b"\x1b[<1;5;8m"),
            (Up(Right), b"\x1b[<2;5;8m"),
            (Drag(Left), b"\x1b[<32;5;8M"),
            (Drag(Middle), b"\x1b[<33;5;8M"),
            (Drag(Right), b"\x1b[<34;5;8M"),
            (Moved, b"\x1b[<35;5;8M"),
            (ScrollUp, b"\x1b[<64;5;8M"),
            (ScrollDown, b"\x1b[<65;5;8M"),
            (ScrollLeft, b"\x1b[<66;5;8M"),
            (ScrollRight, b"\x1b[<67;5;8M"),
        ];
        for (kind, expected) in cases {
            assert_eq!(encode_mouse(&event(kind, KeyModifiers::NONE), parser.screen(), 4, 7).as_deref(), Some(expected), "{kind:?}");
        }
    }

    #[test]
    fn binary_encoding_exact_codes_including_release_and_modifiers() {
        use MouseButton::{Left, Middle, Right};
        use MouseEventKind::*;

        let cases: [(MouseEventKind, &[u8]); 14] = [
            (Down(Left), b"\x1b[M !!"),
            (Down(Middle), b"\x1b[M!!!"),
            (Down(Right), b"\x1b[M\"!!"),
            (Up(Left), b"\x1b[M#!!"),
            (Up(Middle), b"\x1b[M#!!"),
            (Up(Right), b"\x1b[M#!!"),
            (Drag(Left), b"\x1b[M@!!"),
            (Drag(Middle), b"\x1b[MA!!"),
            (Drag(Right), b"\x1b[MB!!"),
            (Moved, b"\x1b[MC!!"),
            (ScrollUp, b"\x1b[M`!!"),
            (ScrollDown, b"\x1b[Ma!!"),
            (ScrollLeft, b"\x1b[Mb!!"),
            (ScrollRight, b"\x1b[Mc!!"),
        ];
        for encoding in [b"".as_slice(), b"\x1b[?1005h"] {
            let parser = parser(b"\x1b[?1003h", encoding);
            for (kind, expected) in cases {
                assert_eq!(encode_mouse(&event(kind, KeyModifiers::NONE), parser.screen(), 0, 0).as_deref(), Some(expected), "{kind:?}");
            }
            let all = KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL;
            assert_eq!(encode_mouse(&event(Up(Right), all), parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[M?!!"[..]));
            assert_eq!(encode_mouse(&event(ScrollRight, all), parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[M\x7f!!"[..]));
        }
    }

    #[test]
    fn modifiers_are_independent_and_apply_to_all_report_types() {
        use MouseButton::Right;
        use MouseEventKind::*;

        let parser = parser(b"\x1b[?1003h", b"\x1b[?1006h");
        for (modifiers, bits) in [
            (KeyModifiers::NONE, 0),
            (KeyModifiers::SHIFT, 4),
            (KeyModifiers::ALT, 8),
            (KeyModifiers::CONTROL, 16),
            (KeyModifiers::SHIFT | KeyModifiers::ALT, 12),
            (KeyModifiers::SHIFT | KeyModifiers::CONTROL, 20),
            (KeyModifiers::ALT | KeyModifiers::CONTROL, 24),
            (KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL, 28),
        ] {
            for (kind, base, suffix) in [(Down(Right), 2, 'M'), (Up(Right), 2, 'm'), (Drag(Right), 34, 'M'), (Moved, 35, 'M'), (ScrollDown, 65, 'M')]
            {
                let expected = format!("\x1b[<{};1;1{suffix}", base + bits).into_bytes();
                assert_eq!(encode_mouse(&event(kind, modifiers), parser.screen(), 0, 0), Some(expected));
            }
        }
        for extra in [KeyModifiers::SUPER, KeyModifiers::HYPER, KeyModifiers::META, KeyModifiers::from_bits_retain(0x80)] {
            assert_eq!(encode_mouse(&event(Down(Right), extra | KeyModifiers::SHIFT), parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[<6;1;1M"[..]));
        }
    }

    #[test]
    fn x10_ignores_all_modifiers_even_with_other_encodings() {
        let modifiers = KeyModifiers::all();
        for (encoding, expected) in [(b"".as_slice(), b"\x1b[M\"!!".as_slice()), (b"\x1b[?1005h", b"\x1b[M\"!!"), (b"\x1b[?1006h", b"\x1b[<2;1;1M")] {
            let parser = parser(b"\x1b[?9h", encoding);
            assert_eq!(encode_mouse(&event(MouseEventKind::Down(MouseButton::Right), modifiers), parser.screen(), 0, 0).as_deref(), Some(expected));
        }
    }

    #[test]
    fn legacy_coordinate_boundaries_on_both_axes() {
        let parser = parser(b"\x1b[?1000h", b"");
        let event = event(MouseEventKind::Down(MouseButton::Left), KeyModifiers::NONE);
        assert_eq!(encode_mouse(&event, parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[M !!"[..]));
        assert_eq!(encode_mouse(&event, parser.screen(), 222, 222).as_deref(), Some(&b"\x1b[M \xff\xff"[..]));
        assert_eq!(encode_mouse(&event, parser.screen(), 223, 0), None);
        assert_eq!(encode_mouse(&event, parser.screen(), 0, 223), None);
        assert_eq!(encode_mouse(&event, parser.screen(), u16::MAX, u16::MAX), None);
    }

    #[test]
    fn utf8_coordinate_boundaries_and_event_bytes() {
        let parser = parser(b"\x1b[?1003h", b"\x1b[?1005h");
        let down = event(MouseEventKind::Down(MouseButton::Left), KeyModifiers::NONE);
        assert_eq!(encode_mouse(&down, parser.screen(), 93, 94).as_deref(), Some(&b"\x1b[M \x7e\x7f"[..]));
        assert_eq!(encode_mouse(&down, parser.screen(), 95, 2014).as_deref(), Some(&b"\x1b[M \xc2\x80\xdf\xbf"[..]));
        assert_eq!(encode_mouse(&down, parser.screen(), 222, 0).as_deref(), Some(&b"\x1b[M \xc3\xbf!"[..]));
        assert_eq!(encode_mouse(&down, parser.screen(), 2014, 2014).as_deref(), Some(&b"\x1b[M \xdf\xbf\xdf\xbf"[..]));
        assert_eq!(encode_mouse(&down, parser.screen(), 2015, 0), None);
        assert_eq!(encode_mouse(&down, parser.screen(), 0, 2015), None);
        assert_eq!(encode_mouse(&down, parser.screen(), u16::MAX, u16::MAX), None);
        let all = KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL;
        assert_eq!(encode_mouse(&event(MouseEventKind::ScrollRight, all), parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[M\x7f!!"[..]));
        assert_eq!(encode_mouse(&event(MouseEventKind::Up(MouseButton::Middle), all), parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[M?!!"[..]));
    }

    #[test]
    fn sgr_widens_coordinates_and_uses_child_coordinates() {
        let parser = parser(b"\x1b[?1000h", b"\x1b[?1006h");
        let event = event(MouseEventKind::Down(MouseButton::Left), KeyModifiers::NONE);
        assert_eq!(encode_mouse(&event, parser.screen(), u16::MAX, u16::MAX).as_deref(), Some(&b"\x1b[<0;65536;65536M"[..]));
        assert_eq!(encode_mouse(&event, parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[<0;1;1M"[..]));
    }

    #[test]
    fn uses_current_screen_modes_after_changes() {
        let mut parser = parser(b"\x1b[?1000h", b"\x1b[?1006h");
        let event = event(MouseEventKind::Up(MouseButton::Middle), KeyModifiers::NONE);
        assert_eq!(encode_mouse(&event, parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[<1;1;1m"[..]));
        parser.process(b"\x1b[?1006l");
        assert_eq!(encode_mouse(&event, parser.screen(), 0, 0).as_deref(), Some(&b"\x1b[M#!!"[..]));
        parser.process(b"\x1b[?1000l");
        assert_eq!(encode_mouse(&event, parser.screen(), 0, 0), None);
        parser.process(b"\x1b[?1002h\x1b[?1005h");
        assert_eq!(encode_mouse(&event, parser.screen(), 95, 0).as_deref(), Some(&b"\x1b[M#\xc2\x80!"[..]));
    }
}
