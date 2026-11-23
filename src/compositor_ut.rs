use crate::compositor::{MenuItem, MenuOptions, MenuState, Mode, Notice, key_to_bytes, render, terminal_mouse_position};
use crate::scan::ScanState;
use crate::terminal::Terminal;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::{TerminalOptions, Viewport};

fn options() -> MenuOptions {
    MenuOptions { actions_stopped: false, show_desktop: true }
}

#[test]
fn menu_orders_tabs_toggles_and_quit() {
    let labels = vec![('t', "Editor".to_string())];
    let menu = MenuState::new(&labels, options(), 0);

    assert_eq!(menu.items.len(), 4);
    assert!(matches!(menu.items[0], MenuItem::Tab { .. }));
    assert!(matches!(menu.items[1], MenuItem::ToggleActions { stopped: false }));
    assert!(matches!(menu.items[2], MenuItem::ToggleDesktop { visible: true }));
    assert!(matches!(menu.items[3], MenuItem::Quit));
}

#[test]
fn navigation_wraps_through_every_item() {
    let labels = vec![('t', "Editor".to_string())];
    let mut menu = MenuState::new(&labels, options(), 0);

    menu.next();
    assert_eq!(menu.selected, 1);

    menu.prev();
    assert_eq!(menu.selected, 0);

    menu.prev();
    assert_eq!(menu.selected, 3);
}

#[test]
fn finds_toggle_shortcuts() {
    let labels = vec![('t', "Editor".to_string())];
    let menu = MenuState::new(&labels, MenuOptions { actions_stopped: true, show_desktop: false }, 0);

    assert_eq!(menu.find_by_shortcut('a'), Some(1));
    assert_eq!(menu.find_by_shortcut('d'), Some(2));
    assert_eq!(menu.find_by_shortcut('q'), Some(3));
}

#[test]
fn menu_selects_current_tab_each_time_and_falls_back_safely() {
    let labels = vec![('e', "Editor".to_string()), ('t', "Terminal".to_string()), ('b', "Browser".to_string())];
    assert_eq!(MenuState::new(&labels, options(), 0).selected, 0);
    let mut menu = MenuState::new(&labels, options(), 1);
    assert_eq!(menu.selected, 1);
    assert!(matches!(menu.items[menu.selected], MenuItem::Tab { idx: 1, .. }));
    menu.next();
    assert_eq!(menu.selected, 2);
    assert_eq!(MenuState::new(&labels, options(), 1).selected, 1);
    assert_eq!(MenuState::new(&labels, options(), 2).selected, 2);
    for invalid in [labels.len(), usize::MAX] {
        assert_eq!(MenuState::new(&labels, options(), invalid).selected, 0);
    }
    let empty = MenuState::new(&[], options(), usize::MAX);
    assert_eq!(empty.selected, 0);
    assert!(matches!(empty.items[0], MenuItem::ToggleActions { .. }));
}

fn menu_buffer(menu: MenuState, area: Rect) -> Buffer {
    menu_buffer_with_desktop(menu, area, false)
}

fn menu_buffer_with_desktop(menu: MenuState, area: Rect, desktop: bool) -> Buffer {
    let child = Terminal::new(1, 1);
    let backend = TestBackend::new(area.right(), area.bottom());
    let mut renderer = ratatui::Terminal::with_options(backend, TerminalOptions { viewport: Viewport::Fixed(area) }).unwrap();
    renderer.draw(|frame| render(frame, child.screen(), &[], 0, &Mode::Command(menu), None, false, desktop, &ScanState::default())).unwrap();
    renderer.backend().buffer().clone()
}

fn row_text(buffer: &Buffer, area: Rect, y: u16) -> String {
    (area.left()..area.right()).map(|x| buffer.cell((x, y)).unwrap().symbol()).collect()
}

#[test]
fn menu_divider_separates_tabs_from_all_standard_items_without_affecting_indices() {
    let area = Rect::new(4, 3, 60, 20);
    let labels = vec![('e', "Editor".to_string()), ('t', "Terminal".to_string())];
    for (index, text) in ["Editor", "Terminal", "Stop actions", "Hide desktop", "Quit"].into_iter().enumerate() {
        let mut menu = MenuState::new(&labels, options(), 1);
        menu.selected = index;
        let buffer = menu_buffer(menu, area);
        let y = 11 + index as u16 + u16::from(index >= labels.len());
        assert!(row_text(&buffer, area, y).contains(text));
        assert_eq!(buffer.cell((10, y)).unwrap().bg, crate::palette::HIGHLIGHT);
        assert_ne!(buffer.cell((10, 13)).unwrap().bg, crate::palette::HIGHLIGHT);
    }
    let buffer = menu_buffer(MenuState::new(&labels, options(), 1), area);
    for (y, text) in [(11, "Editor"), (12, "Terminal"), (14, "Stop actions"), (15, "Hide desktop"), (16, "Quit")] {
        assert!(row_text(&buffer, area, y).contains(text), "row {y}");
    }
    let divider = row_text(&buffer, area, 13);
    assert!(divider.contains(&"─".repeat(48)));

    let mut menu = MenuState::new(&labels, options(), 1);
    menu.next();
    assert_eq!(menu.selected, 2);
    assert!(matches!(menu.items[menu.selected], MenuItem::ToggleActions { .. }));
    assert_eq!(menu.find_by_shortcut('t'), Some(1));
    assert_eq!(menu.find_by_shortcut('a'), Some(2));
    assert_eq!(menu.find_by_shortcut('d'), Some(3));
    assert_eq!(menu.find_by_shortcut('q'), Some(4));
    menu.prev();
    assert_eq!(menu.selected, 1);
    menu.prev();
    menu.prev();
    assert_eq!(menu.selected, 4);
}

#[test]
fn menu_renders_toggle_labels_and_divider_even_without_tabs() {
    let area = Rect::new(0, 0, 60, 20);
    for (options, actions, desktop) in [
        (MenuOptions { actions_stopped: false, show_desktop: true }, "Stop actions", "Hide desktop"),
        (MenuOptions { actions_stopped: true, show_desktop: false }, "Resume actions", "Show desktop"),
    ] {
        let mut menu = MenuState::new(&[], options, 99);
        let buffer = menu_buffer(MenuState::new(&[], options, 99), area);
        assert!(row_text(&buffer, area, 9).contains(&"─".repeat(48)));
        assert!(row_text(&buffer, area, 10).contains(actions));
        assert!(row_text(&buffer, area, 11).contains(desktop));
        assert!(row_text(&buffer, area, 12).contains("Quit"));
        assert_eq!(buffer.cell((6, 10)).unwrap().bg, crate::palette::HIGHLIGHT);
        assert_ne!(buffer.cell((6, 9)).unwrap().bg, crate::palette::HIGHLIGHT);
        menu.prev();
        assert_eq!(menu.selected, 2);
        menu.next();
        assert_eq!(menu.selected, 0);
    }
}

#[test]
fn clipped_menu_keeps_selected_item_visible_and_handles_tiny_viewports() {
    let labels: Vec<_> = (0..8).map(|i| (char::from(b'b' + i), format!("Tab{i}"))).collect();
    let area = Rect::new(2, 3, 30, 7);
    for index in 0..labels.len() + 3 {
        let mut menu = MenuState::new(&labels, options(), 0);
        menu.selected = index;
        let expected =
            if index < labels.len() { format!("Tab{index}") } else { ["Stop actions", "Hide desktop", "Quit"][index - labels.len()].to_string() };
        let buffer = menu_buffer(menu, area);
        let selected_rows: Vec<_> = (area.top()..area.bottom())
            .filter(|&y| (area.left()..area.right()).any(|x| buffer.cell((x, y)).unwrap().bg == crate::palette::HIGHLIGHT))
            .collect();
        assert_eq!(selected_rows.len(), 1, "index {index}");
        assert!(row_text(&buffer, area, selected_rows[0]).contains(&expected), "index {index}");
    }
    for width in 0..=20 {
        for height in 0..=8 {
            let area = Rect::new(2, 3, width, height);
            for desktop in [false, true] {
                menu_buffer_with_desktop(MenuState::new(&labels, options(), 7), area, desktop);
                menu_buffer_with_desktop(MenuState::new(&[], options(), 0), area, desktop);
            }
        }
    }
}

#[test]
fn ctrl_alt_ascii_letters_preserve_both_modifiers() {
    for c in 'a'..='z' {
        let ctrl = c as u8 & 0x1f;
        for letter in [c, c.to_ascii_uppercase()] {
            for app_cursor in [false, true] {
                for shift in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
                    let key = KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL | KeyModifiers::ALT | shift);
                    assert_eq!(key_to_bytes(&key, app_cursor), Some(vec![0x1b, ctrl]), "{key:?}");
                    let key = KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL | shift);
                    assert_eq!(key_to_bytes(&key, app_cursor), Some(vec![ctrl]), "{key:?}");
                }
                assert_eq!(key_to_bytes(&KeyEvent::new(KeyCode::Char(letter), KeyModifiers::ALT), app_cursor), Some(vec![0x1b, letter as u8]));
                assert_eq!(key_to_bytes(&KeyEvent::new(KeyCode::Char(letter), KeyModifiers::NONE), app_cursor), Some(vec![letter as u8]));
            }
        }
    }
    assert_eq!(key_to_bytes(&KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL), false), None);
    assert_eq!(key_to_bytes(&KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL | KeyModifiers::ALT), false), Some(vec![0x1b, 0x1c]));
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::CONTROL | KeyModifiers::ALT] {
        assert_eq!(key_to_bytes(&KeyEvent::new(KeyCode::Char('é'), modifiers), false), None);
    }
    assert_eq!(key_to_bytes(&KeyEvent::new(KeyCode::Char('é'), KeyModifiers::ALT), false), Some("\x1bé".as_bytes().to_vec()));
}

#[test]
fn alt_modified_control_keys_keep_their_escape_prefix() {
    for (code, byte) in [(KeyCode::Enter, b'\r'), (KeyCode::Tab, b'\t'), (KeyCode::Backspace, 0x7f)] {
        assert_eq!(key_to_bytes(&KeyEvent::new(code, KeyModifiers::NONE), false), Some(vec![byte]));
        assert_eq!(key_to_bytes(&KeyEvent::new(code, KeyModifiers::ALT), false), Some(vec![0x1b, byte]));
    }
}

#[test]
fn ctrl_arrows_keep_modifiers_in_both_cursor_modes() {
    for app_cursor in [false, true] {
        for (code, expected) in [(KeyCode::Left, b"\x1b[1;5D"), (KeyCode::Right, b"\x1b[1;5C")] {
            assert_eq!(key_to_bytes(&KeyEvent::new(code, KeyModifiers::CONTROL), app_cursor), Some(expected.to_vec()));
        }
    }
}

#[test]
fn navigation_and_function_keys_encode_xterm_modifiers() {
    let keys = [
        (KeyCode::Up, "1", 'A'),
        (KeyCode::Down, "1", 'B'),
        (KeyCode::Right, "1", 'C'),
        (KeyCode::Left, "1", 'D'),
        (KeyCode::Home, "1", 'H'),
        (KeyCode::End, "1", 'F'),
        (KeyCode::Insert, "2", '~'),
        (KeyCode::Delete, "3", '~'),
        (KeyCode::PageUp, "5", '~'),
        (KeyCode::PageDown, "6", '~'),
        (KeyCode::F(1), "1", 'P'),
        (KeyCode::F(2), "1", 'Q'),
        (KeyCode::F(3), "1", 'R'),
        (KeyCode::F(4), "1", 'S'),
        (KeyCode::F(5), "15", '~'),
        (KeyCode::F(6), "17", '~'),
        (KeyCode::F(7), "18", '~'),
        (KeyCode::F(8), "19", '~'),
        (KeyCode::F(9), "20", '~'),
        (KeyCode::F(10), "21", '~'),
        (KeyCode::F(11), "23", '~'),
        (KeyCode::F(12), "24", '~'),
    ];
    for bits in 1..=7 {
        let mut modifiers = KeyModifiers::NONE;
        if bits & 1 != 0 {
            modifiers |= KeyModifiers::SHIFT;
        }
        if bits & 2 != 0 {
            modifiers |= KeyModifiers::ALT;
        }
        if bits & 4 != 0 {
            modifiers |= KeyModifiers::CONTROL;
        }
        for app_cursor in [false, true] {
            for (code, parameter, suffix) in keys {
                let expected = format!("\x1b[{parameter};{}{suffix}", bits + 1).into_bytes();
                assert_eq!(key_to_bytes(&KeyEvent::new(code, modifiers), app_cursor), Some(expected), "{code:?} {modifiers:?}");
            }
        }
    }
}

#[test]
fn unmodified_keys_preserve_csi_and_application_ss3() {
    for (code, suffix) in
        [(KeyCode::Up, 'A'), (KeyCode::Down, 'B'), (KeyCode::Right, 'C'), (KeyCode::Left, 'D'), (KeyCode::Home, 'H'), (KeyCode::End, 'F')]
    {
        for (app_cursor, prefix) in [(false, '['), (true, 'O')] {
            assert_eq!(key_to_bytes(&KeyEvent::new(code, KeyModifiers::NONE), app_cursor), Some(format!("\x1b{prefix}{suffix}").into_bytes()));
        }
    }
    for app_cursor in [false, true] {
        for (code, expected) in [
            (KeyCode::Insert, "\x1b[2~"),
            (KeyCode::Delete, "\x1b[3~"),
            (KeyCode::PageUp, "\x1b[5~"),
            (KeyCode::PageDown, "\x1b[6~"),
            (KeyCode::F(1), "\x1bOP"),
            (KeyCode::F(4), "\x1bOS"),
            (KeyCode::F(5), "\x1b[15~"),
            (KeyCode::F(12), "\x1b[24~"),
        ] {
            assert_eq!(key_to_bytes(&KeyEvent::new(code, KeyModifiers::NONE), app_cursor), Some(expected.as_bytes().to_vec()));
        }
        assert_eq!(key_to_bytes(&KeyEvent::new(KeyCode::F(13), KeyModifiers::CONTROL), app_cursor), None);
    }
}

// Capture the actual backend bytes, including Show/Hide and final MoveTo, not
// just the rendered cell buffer. A fixed viewport avoids querying a real TTY.
fn draw_cursor(terminal: &Terminal, desktop: bool, mode: &Mode, scan: &ScanState, area: Rect) -> vt100::Parser {
    let backend = CrosstermBackend::new(Vec::new());
    let mut renderer = ratatui::Terminal::with_options(backend, TerminalOptions { viewport: Viewport::Fixed(area) }).unwrap();
    renderer.draw(|frame| render(frame, terminal.screen(), &[], 0, mode, None, false, desktop, scan)).unwrap();
    let mut host = vt100::Parser::new(40, 100, 0);
    host.process(renderer.backend().writer());
    host
}

#[test]
fn cursor_stays_visible_at_pending_wrap_and_tracks_next_character() {
    for desktop in [false, true] {
        let area = if desktop { Rect::new(0, 0, 12, 7) } else { Rect::new(0, 0, 10, 4) };
        let offset = u16::from(desktop);
        let mut terminal = Terminal::new(4, 10);
        terminal.process(b"1234567890");
        assert_eq!(terminal.screen().cursor_position(), (0, 10), "vt100 pending wrap");
        let host = draw_cursor(&terminal, desktop, &Mode::Normal, &ScanState::default(), area);
        assert!(!host.screen().hide_cursor(), "visible child cursor must not become backend Hide at the right margin");
        assert_eq!(host.screen().cursor_position(), (offset, 9 + offset));
        terminal.process(b"x");
        let host = draw_cursor(&terminal, desktop, &Mode::Normal, &ScanState::default(), area);
        assert!(!host.screen().hide_cursor());
        assert_eq!(host.screen().cursor_position(), (1 + offset, 1 + offset));
    }
}

#[test]
fn cursor_tracks_typing_movement_and_child_visibility() {
    let mut terminal = Terminal::new(20, 78);
    let area = Rect::new(0, 0, 80, 23);
    for (bytes, position, hidden) in [
        (b"abc".as_slice(), (1, 4), false),
        (b"\x1b[4;7H".as_slice(), (4, 7), false),
        (b"\x1b[?25l".as_slice(), (4, 7), true),
        (b"\x1b[?25h\x1b[2D".as_slice(), (4, 5), false),
    ] {
        terminal.process(bytes);
        let host = draw_cursor(&terminal, true, &Mode::Normal, &ScanState::default(), area);
        assert_eq!(host.screen().hide_cursor(), hidden);
        if !hidden {
            assert_eq!(host.screen().cursor_position(), position);
        }
    }
}

#[test]
fn modal_windows_hide_child_cursor() {
    let terminal = Terminal::new(20, 78);
    for mode in [Mode::Command(MenuState::new(&[], options(), 0)), Mode::Notice(Notice::new("Notice", vec![]))] {
        let host = draw_cursor(&terminal, true, &mode, &ScanState::default(), Rect::new(0, 0, 80, 23));
        assert!(host.screen().hide_cursor());
    }
}

#[test]
fn scan_overlay_hides_only_the_cursor_it_covers() {
    let mut terminal = Terminal::new(20, 78);
    let events: crate::events::EventsConfig = serde_yaml::from_str("on_text:\n  input:\n    content: foobar\n").unwrap();
    let mut scan = ScanState::default();
    scan.update(&events.on_text, &[], terminal.screen(), &crate::events::EventRun::default(), &crate::events::DisappearRun::default());
    assert!(scan.active());
    for desktop in [false, true] {
        for (bytes, hidden) in [(b"\x1b[2;30H".as_slice(), true), (b"\x1b[15;3H".as_slice(), false)] {
            terminal.process(bytes);
            let host = draw_cursor(&terminal, desktop, &Mode::Normal, &scan, Rect::new(0, 0, 80, 23));
            assert_eq!(host.screen().hide_cursor(), hidden);
        }
    }
}

#[test]
fn clipped_cursor_is_not_moved_into_the_visible_grid() {
    let mut terminal = Terminal::new(20, 78);
    terminal.process(b"\x1b[2;20H");
    for area in [Rect::new(0, 0, 10, 4), Rect::new(0, 0, 0, 4), Rect::new(0, 0, 10, 0)] {
        let host = draw_cursor(&terminal, false, &Mode::Normal, &ScanState::default(), area);
        assert!(host.screen().hide_cursor());
    }
}

#[test]
fn mouse_position_respects_desktop_and_fullscreen_edges_with_offsets() {
    let terminal = Terminal::new(20, 30);
    let area = Rect::new(7, 11, 10, 6);
    for (desktop, points) in [
        (false, vec![((7, 11), Some((0, 0))), ((16, 16), Some((9, 5))), ((8, 13), Some((1, 2)))]),
        (true, vec![((8, 12), Some((0, 0))), ((15, 14), Some((7, 2))), ((10, 13), Some((2, 1)))]),
    ] {
        for ((column, row), expected) in points {
            assert_eq!(terminal_mouse_position(area, terminal.screen(), desktop, false, column, row), expected);
        }
    }
    for (column, row) in [(6, 11), (17, 11), (7, 10), (7, 17)] {
        assert_eq!(terminal_mouse_position(area, terminal.screen(), false, false, column, row), None);
    }
    // Desktop frame, the reserved row above the status bar, and status bar.
    for (column, row) in [(7, 12), (16, 12), (8, 11), (8, 15), (8, 16), (8, 17)] {
        assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, column, row), None);
    }
}

#[test]
fn mouse_position_clips_to_child_screen_and_viewport() {
    let area = Rect::new(2, 3, 10, 8);
    let mut terminal = Terminal::new(3, 4);
    for desktop in [false, true] {
        let offset = u16::from(desktop);
        let (x, y) = (area.x + offset, area.y + offset);
        assert_eq!(terminal_mouse_position(area, terminal.screen(), desktop, false, x + 3, y + 2), Some((3, 2)));
        assert_eq!(terminal_mouse_position(area, terminal.screen(), desktop, false, x + 4, y + 2), None);
        assert_eq!(terminal_mouse_position(area, terminal.screen(), desktop, false, x + 3, y + 3), None);
    }

    terminal.resize(20, 30);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), false, false, 11, 10), Some((9, 7)));
    assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, 10, 8), Some((7, 4)));
    assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, 11, 8), None);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, 10, 9), None);

    let empty_columns = Terminal::new(3, 0);
    for desktop in [false, true] {
        assert_eq!(terminal_mouse_position(area, empty_columns.screen(), desktop, false, 3, 4), None);
    }
}

#[test]
fn mouse_position_excludes_only_a_visible_scan_overlay() {
    let terminal = Terminal::new(30, 60);
    let area = Rect::new(5, 7, 40, 16);
    // The overlay is [6, 41) x [8, 18), including its border.
    for desktop in [false, true] {
        for (column, row) in [(6, 8), (40, 8), (6, 17), (40, 17)] {
            assert!(terminal_mouse_position(area, terminal.screen(), desktop, false, column, row).is_some());
            assert_eq!(terminal_mouse_position(area, terminal.screen(), desktop, true, column, row), None);
        }
        for (column, row) in [(41, 8), (6, 18)] {
            assert!(terminal_mouse_position(area, terminal.screen(), desktop, true, column, row).is_some());
        }
    }

    // At these sizes the scan is active but no overlay is drawn.
    for area in [Rect::new(5, 7, 14, 8), Rect::new(5, 7, 20, 3)] {
        assert_eq!(terminal_mouse_position(area, terminal.screen(), false, true, 6, 8), Some((1, 1)));
    }
    // The smallest drawable overlay is 10 columns by 2 rows.
    let area = Rect::new(5, 7, 15, 4);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), false, true, 6, 8), None);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), false, true, 15, 9), None);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), false, true, 16, 9), Some((11, 2)));
    assert_eq!(terminal_mouse_position(area, terminal.screen(), false, true, 6, 10), Some((1, 3)));

    // Larger areas use the overlay's maximum 50-column, 10-row dimensions.
    let terminal = Terminal::new(30, 90);
    let area = Rect::new(10, 20, 80, 23);
    for desktop in [false, true] {
        for (column, row) in [(36, 21), (85, 30)] {
            assert_eq!(terminal_mouse_position(area, terminal.screen(), desktop, true, column, row), None);
        }
        for (column, row) in [(35, 21), (86, 21), (36, 31)] {
            assert!(terminal_mouse_position(area, terminal.screen(), desktop, true, column, row).is_some());
        }
    }
}

#[test]
fn mouse_position_handles_empty_and_tiny_areas() {
    let terminal = Terminal::new(10, 10);
    for area in [Rect::new(5, 7, 0, 0), Rect::new(5, 7, 0, 5), Rect::new(5, 7, 5, 0)] {
        for desktop in [false, true] {
            assert_eq!(terminal_mouse_position(area, terminal.screen(), desktop, true, 5, 7), None);
        }
    }
    for area in [Rect::new(5, 7, 2, 8), Rect::new(5, 7, 8, 3), Rect::new(5, 7, 1, 1)] {
        for row in area.top()..area.bottom() {
            for column in area.left()..area.right() {
                assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, column, row), None);
            }
        }
    }
    let area = Rect::new(5, 7, 3, 4);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, 6, 8), Some((0, 0)));
    assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, 6, 9), None);
    let area = Rect::new(5, 7, 1, 1);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), false, false, 5, 7), Some((0, 0)));
    let area = Rect::new(u16::MAX, u16::MAX, 0, 0);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), true, true, u16::MAX, u16::MAX), None);
    let area = Rect::new(u16::MAX - 5, u16::MAX - 5, 5, 5);
    assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, u16::MAX - 2, u16::MAX - 3), Some((2, 1)));
    assert_eq!(terminal_mouse_position(area, terminal.screen(), true, false, u16::MAX, u16::MAX), None);
}

#[test]
fn mouse_position_matches_rendered_grid_and_scan_overlay() {
    let area = Rect::new(4, 3, 22, 10);
    let mut child = Terminal::new(5, 7);
    for row in 1..=5 {
        child.process(format!("\x1b[{row};1HXXXXXXX").as_bytes());
    }
    let events: crate::events::EventsConfig = serde_yaml::from_str("on_text:\n  input:\n    content: foobar\n").unwrap();
    let mut active_scan = ScanState::default();
    active_scan.update(&events.on_text, &[], child.screen(), &crate::events::EventRun::default(), &crate::events::DisappearRun::default());
    assert!(active_scan.active());
    let inactive_scan = ScanState::default();
    for desktop in [false, true] {
        for scan in [&inactive_scan, &active_scan] {
            let backend = TestBackend::new(30, 20);
            let mut renderer = ratatui::Terminal::with_options(backend, TerminalOptions { viewport: Viewport::Fixed(area) }).unwrap();
            renderer
                .draw(|frame| {
                    render(frame, child.screen(), &[], 0, &Mode::Normal, None, false, desktop, scan);
                    for row in area.top()..area.bottom() {
                        for column in area.left()..area.right() {
                            let drawn = frame.buffer_mut().cell((column, row)).unwrap().symbol() == "X";
                            let hit = terminal_mouse_position(area, child.screen(), desktop, scan.active(), column, row);
                            assert_eq!(hit.is_some(), drawn, "desktop={desktop} scan={} at ({column}, {row})", scan.active());
                        }
                    }
                })
                .unwrap();
        }
    }
}
