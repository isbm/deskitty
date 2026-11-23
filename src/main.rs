mod audio;
mod clidef;
mod compositor;
mod config;
mod events;
mod mouse;
mod palette;
mod proc;
mod pty;
mod scan;
mod sounds;
mod sysinfo;
mod terminal;
mod workspace;

#[cfg(test)]
mod compositor_ut;
#[cfg(test)]
mod config_ut;
#[cfg(test)]
mod events_ut;
#[cfg(test)]
mod scan_ut;
#[cfg(test)]
mod sounds_ut;
#[cfg(test)]
mod terminal_ut;

use compositor::{MenuOptions, MenuState, Mode, Notice};
use crossterm::ExecutableCommand;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
    MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Rect, Size};
use std::io;
use std::time::{Duration, Instant};

fn main() {
    if let Err(err) = run() {
        eprintln!("deskitty: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut cli = clidef::cli(env!("CARGO_PKG_VERSION"));
    let matches = cli.clone().get_matches();

    if matches.get_flag("help") {
        cli.print_help().map_err(|err| err.to_string())?;
        println!();
        return Ok(());
    }

    let cfg_path = matches.get_one::<String>("config").map(|s| s.as_str());
    let invocation = std::env::args_os().next();
    let config_path = config::active_config_path(cfg_path, invocation.as_deref());
    let cfg = config::load(cfg_path, invocation.as_deref()).map_err(|err| format!("{err:#}"))?;

    let mut stdout = io::stdout();
    stdout.execute(crossterm::terminal::EnterAlternateScreen).map_err(|e| e.to_string())?;
    crossterm::terminal::enable_raw_mode().map_err(|e| e.to_string())?;

    let backend = CrosstermBackend::new(stdout);
    let mut term = ratatui::Terminal::new(backend).map_err(|e| e.to_string())?;

    let size = term.size().map_err(|e| e.to_string())?;
    let mut actions_stopped = !cfg.actions;
    let mut show_desktop = cfg.show_desktop;
    let (mut grid_rows, mut grid_cols) = grid_dimensions(size.width, size.height, show_desktop);

    let mut ws = workspace::Workspace::spawn_all(&cfg.tabs, grid_rows, grid_cols).map_err(|e| e.to_string())?;
    let mut scan = scan::ScanState::default();
    let mut sounds = audio::SoundPlayer::new();
    let mut mode = match sounds.reason() {
        Some(reason) if cfg.actions && cfg.events.uses_sounds() => Mode::Notice(Notice::new(
            "Sounds disabled",
            vec![
                format!("Sounds are disabled: {reason}."),
                "Install paplay, pw-play, aplay, or ffplay".to_string(),
                "to enable action sounds.".to_string(),
            ],
        )),
        _ => Mode::Normal,
    };
    let mut dirty = true;
    let mut prev_bg_active = false;
    let mut mouse_state = MouseState::default();
    let tick = Duration::from_millis(16);

    let result: Result<(), String> = (|| {
        io::stdout().execute(EnableBracketedPaste).map_err(|e| e.to_string())?;
        'main: loop {
            if ws.poll_all().map_err(|e| e.to_string())? {
                dirty = true;
            }

            let exited = ws.exited_tabs().map_err(|e| e.to_string())?;
            if !exited.is_empty() {
                for &idx in &exited {
                    ws.close_tab(idx);
                }
                if ws.all_dead() {
                    break 'main Ok(());
                }
                if ws.is_dead(ws.active_idx()) {
                    for i in 0..ws.labels().len() {
                        if !ws.is_dead(i) {
                            ws.switch_to(i);
                            break;
                        }
                    }
                }
                mode = Mode::Normal;
                dirty = true;
            }

            let action_mode = if actions_stopped { workspace::ActionMode::Paused } else { workspace::ActionMode::Active };
            let (run, disappear_run) = if matches!(&mode, Mode::Normal) {
                let run = ws.apply_events(&cfg.events.on_text, action_mode).map_err(|e| e.to_string())?;
                let disappear_run = ws.apply_disappear_events(&cfg.events.on_disappear, action_mode).map_err(|e| e.to_string())?;
                (run, disappear_run)
            } else {
                (events::EventRun::default(), events::DisappearRun::default())
            };
            if cfg.debug && scan.update(&cfg.events.on_text, &cfg.events.on_disappear, ws.active_tab().terminal.screen(), &run, &disappear_run) {
                dirty = true;
            }
            if action_mode == workspace::ActionMode::Active {
                for outcome in &run.outcomes {
                    if let events::EventOutcome::Fired { event } = outcome
                        && let Some(action) = &cfg.events.on_text[*event].action
                        && let Some(sound) = &action.sound
                    {
                        sounds.play(sound);
                    }
                }
                for event in disappear_run.fired() {
                    if let Some(action) = &cfg.events.on_disappear[event].action
                        && let Some(sound) = &action.sound
                    {
                        sounds.play(sound);
                    }
                }
            }
            ws.tick_actions(Instant::now(), action_mode != workspace::ActionMode::Active).map_err(|e| e.to_string())?;
            sync_mouse_capture(&mut ws, matches!(&mode, Mode::Normal), &mut mouse_state).map_err(|e| e.to_string())?;

            if crossterm::event::poll(tick).map_err(|e| e.to_string())? {
                match crossterm::event::read().map_err(|e| e.to_string())? {
                    Event::Key(key) if key.kind == KeyEventKind::Release => {}
                    Event::Key(key)
                        if matches!(&mode, Mode::Normal | Mode::Command(_))
                            && has_task_modifiers(&key)
                            && task_shortcut_target(&key, &ws.labels(), ws.active_idx()).is_some() =>
                    {
                        let idx = task_shortcut_target(&key, &ws.labels(), ws.active_idx()).expect("shortcut target was checked");
                        activate_task(&mut ws, idx, grid_rows, grid_cols, &mut mouse_state).map_err(|e| e.to_string())?;
                        mode = Mode::Normal;
                        dirty = true;
                    }
                    Event::Key(key) => match &mut mode {
                        Mode::Normal => {
                            if key.code == KeyCode::Char('4') && key.modifiers == KeyModifiers::CONTROL {
                                let options = MenuOptions { actions_stopped, show_desktop };
                                let menu = MenuState::new(&ws.labels(), options, ws.active_idx());
                                mode = Mode::Command(menu);
                                dirty = true;
                            } else if let Some(bytes) = compositor::key_to_bytes(&key, ws.active_tab().terminal.application_cursor_keys())
                                && let Some(ref mut pty) = ws.active_tab_mut().pty
                            {
                                pty.write(&bytes).map_err(|e| e.to_string())?;
                                dirty = true;
                            }
                        }
                        Mode::Command(menu) => match key.code {
                            KeyCode::Esc => {
                                mode = Mode::Normal;
                                dirty = true;
                            }
                            KeyCode::Char('4') if key.modifiers == KeyModifiers::CONTROL => {
                                mode = Mode::Normal;
                                dirty = true;
                            }
                            KeyCode::Up => {
                                menu.prev();
                                dirty = true;
                            }
                            KeyCode::Down => {
                                menu.next();
                                dirty = true;
                            }
                            KeyCode::Enter => match &menu.items[menu.selected] {
                                compositor::MenuItem::Tab { idx, .. } => {
                                    activate_task(&mut ws, *idx, grid_rows, grid_cols, &mut mouse_state).map_err(|e| e.to_string())?;
                                    mode = Mode::Normal;
                                    dirty = true;
                                }
                                compositor::MenuItem::ToggleActions { .. } => {
                                    actions_stopped = !actions_stopped;
                                    if actions_stopped {
                                        ws.clear_pending_actions();
                                    }
                                    mode = Mode::Normal;
                                    dirty = true;
                                }
                                compositor::MenuItem::ToggleDesktop { .. } => {
                                    let size = term.size().map_err(|e| e.to_string())?;
                                    show_desktop = toggle_desktop(&mut ws, &config_path, size, show_desktop, &mut grid_rows, &mut grid_cols)?;
                                    mode = Mode::Normal;
                                    dirty = true;
                                }
                                compositor::MenuItem::Quit => {
                                    break 'main Ok(());
                                }
                            },
                            KeyCode::Char(c) if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT => {
                                if let Some(idx) = menu.find_by_shortcut(c) {
                                    match &menu.items[idx] {
                                        compositor::MenuItem::Tab { idx: tab_idx, .. } => {
                                            activate_task(&mut ws, *tab_idx, grid_rows, grid_cols, &mut mouse_state).map_err(|e| e.to_string())?;
                                            mode = Mode::Normal;
                                            dirty = true;
                                        }
                                        compositor::MenuItem::ToggleActions { .. } => {
                                            actions_stopped = !actions_stopped;
                                            if actions_stopped {
                                                ws.clear_pending_actions();
                                            }
                                            mode = Mode::Normal;
                                            dirty = true;
                                        }
                                        compositor::MenuItem::ToggleDesktop { .. } => {
                                            let size = term.size().map_err(|e| e.to_string())?;
                                            show_desktop = toggle_desktop(&mut ws, &config_path, size, show_desktop, &mut grid_rows, &mut grid_cols)?;
                                            mode = Mode::Normal;
                                            dirty = true;
                                        }
                                        compositor::MenuItem::Quit => {
                                            break 'main Ok(());
                                        }
                                    }
                                }
                            }
                            _ => {}
                        },
                        Mode::Notice(_) => match key.code {
                            KeyCode::Enter | KeyCode::Esc | KeyCode::Char(' ') => {
                                mode = Mode::Normal;
                                dirty = true;
                            }
                            _ => {}
                        },
                    },
                    Event::Paste(text) if matches!(&mode, Mode::Normal) => {
                        let tab = ws.active_tab_mut();
                        let bytes = tab.terminal.paste_bytes(&text);
                        if let Some(ref mut pty) = tab.pty {
                            pty.write(&bytes).map_err(|e| e.to_string())?;
                            dirty = true;
                        }
                    }
                    Event::Mouse(event) if matches!(&mode, Mode::Normal) && mouse_state.tab == Some(ws.active_idx()) => {
                        let size = term.size().map_err(|e| e.to_string())?;
                        let area = Rect::new(0, 0, size.width, size.height);
                        let tab = ws.active_tab_mut();
                        let screen = tab.terminal.screen();
                        let position = compositor::terminal_mouse_position(area, screen, show_desktop, scan.active(), event.column, event.row);
                        if let Some(bytes) = mouse_state.route(&event, position, screen)
                            && let Some(ref mut pty) = tab.pty
                        {
                            pty.write(&bytes).map_err(|e| e.to_string())?;
                        }
                    }
                    Event::Resize(cols, rows) => {
                        let (new_rows, new_cols) = grid_dimensions(cols, rows, show_desktop);
                        grid_rows = new_rows;
                        grid_cols = new_cols;
                        ws.resize_all(grid_rows, grid_cols).map_err(|e| e.to_string())?;
                        term.resize(Rect::new(0, 0, cols, rows)).map_err(|e| e.to_string())?;
                        dirty = true;
                    }
                    _ => {}
                }
            }

            let bg_active = ws.background_active(ws.active_idx());
            if bg_active != prev_bg_active {
                prev_bg_active = bg_active;
                dirty = true;
            }

            if dirty {
                let info = sysinfo::gather();
                term.draw(|f| {
                    compositor::render(
                        f,
                        ws.active_tab().terminal.screen(),
                        &ws.labels(),
                        ws.active_idx(),
                        &mode,
                        info.as_ref(),
                        bg_active,
                        show_desktop,
                        &scan,
                    );
                })
                .map_err(|e| e.to_string())?;
                dirty = false;
            }
        }
    })();

    let mouse_cleanup = if mouse_state.enabled { io::stdout().execute(DisableMouseCapture).map(|_| ()).map_err(|e| e.to_string()) } else { Ok(()) };
    let paste_cleanup = io::stdout().execute(DisableBracketedPaste).map(|_| ()).map_err(|e| e.to_string());
    let raw_cleanup = crossterm::terminal::disable_raw_mode().map_err(|e| e.to_string());
    let screen_cleanup = io::stdout().execute(crossterm::terminal::LeaveAlternateScreen).map(|_| ()).map_err(|e| e.to_string());

    drop(ws);

    result.and(mouse_cleanup).and(paste_cleanup).and(raw_cleanup).and(screen_cleanup)
}

/// Tracks presses that began in the child grid, so their releases cannot be
/// lost if the pointer leaves the grid or a modal window opens.
#[derive(Default)]
struct MouseState {
    enabled: bool,
    tab: Option<usize>,
    pressed: [Option<(u16, u16)>; 3],
}

impl MouseState {
    fn route(&mut self, event: &MouseEvent, position: Option<(u16, u16)>, screen: &vt100::Screen) -> Option<Vec<u8>> {
        match event.kind {
            MouseEventKind::Down(button) => {
                let index = mouse_button_index(button);
                let position = position?;
                let bytes = mouse::encode_mouse(event, screen, position.0, position.1)?;
                if screen.mouse_protocol_mode() != vt100::MouseProtocolMode::Press {
                    self.pressed[index] = Some(position);
                }
                Some(bytes)
            }
            MouseEventKind::Drag(button) => {
                let index = mouse_button_index(button);
                self.pressed[index]?;
                let position = position?;
                self.pressed[index] = Some(position);
                mouse::encode_mouse(event, screen, position.0, position.1)
            }
            MouseEventKind::Up(button) => {
                let last = self.pressed[mouse_button_index(button)].take()?;
                let position = clamp_mouse_position(position.unwrap_or(last), screen)?;
                mouse::encode_mouse(event, screen, position.0, position.1)
            }
            _ => {
                let position = position?;
                mouse::encode_mouse(event, screen, position.0, position.1)
            }
        }
    }
}

fn mouse_button_index(button: MouseButton) -> usize {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

fn has_task_modifiers(key: &KeyEvent) -> bool {
    let modifiers = KeyModifiers::CONTROL | KeyModifiers::ALT;
    key.modifiers == modifiers || (matches!(key.code, KeyCode::Char(_)) && key.modifiers == (modifiers | KeyModifiers::SHIFT))
}

/// Resolve reserved task chords without consuming unrelated application keys.
fn task_shortcut_target(key: &KeyEvent, labels: &[(char, String)], active_idx: usize) -> Option<usize> {
    if !has_task_modifiers(key) || labels.is_empty() {
        return None;
    }
    let active = active_idx.min(labels.len() - 1);
    match key.code {
        KeyCode::PageUp => Some(if active == 0 { labels.len() - 1 } else { active - 1 }),
        KeyCode::PageDown => Some(if active + 1 == labels.len() { 0 } else { active + 1 }),
        KeyCode::Char(c) => {
            let shifted = key.modifiers.contains(KeyModifiers::SHIFT);
            let c = if shifted { c.to_ascii_uppercase() } else { c };
            labels
                .iter()
                .position(|(shortcut, _)| *shortcut == c)
                .or_else(|| if shifted { None } else { labels.iter().position(|(shortcut, _)| shortcut.eq_ignore_ascii_case(&c)) })
        }
        _ => None,
    }
}

/// Release any captured mouse buttons before switching, then reopen closed tabs.
fn activate_task(ws: &mut workspace::Workspace, idx: usize, rows: u16, cols: u16, mouse_state: &mut MouseState) -> anyhow::Result<()> {
    if idx != ws.active_idx() {
        sync_mouse_capture(ws, false, mouse_state)?;
    }
    if ws.is_dead(idx) {
        ws.relaunch(idx, rows, cols)?;
    }
    ws.switch_to(idx);
    Ok(())
}

fn clamp_mouse_position((column, row): (u16, u16), screen: &vt100::Screen) -> Option<(u16, u16)> {
    let (rows, columns) = screen.size();
    if rows == 0 || columns == 0 {
        return None;
    }
    // Releases must remain representable even if a drag crosses the coordinate
    // limit of a legacy mouse encoding.
    let limit = match screen.mouse_protocol_encoding() {
        vt100::MouseProtocolEncoding::Default => 222,
        vt100::MouseProtocolEncoding::Utf8 => 2014,
        vt100::MouseProtocolEncoding::Sgr => u16::MAX,
    };
    Some((column.min(columns - 1).min(limit), row.min(rows - 1).min(limit)))
}

fn sync_mouse_capture(ws: &mut workspace::Workspace, allow_capture: bool, state: &mut MouseState) -> io::Result<()> {
    let tab = ws.active_tab();
    let desired = if allow_capture && tab.pty.is_some() && tab.terminal.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None {
        Some(ws.active_idx())
    } else {
        None
    };
    if desired == state.tab {
        return Ok(());
    }

    if state.tab == Some(ws.active_idx()) {
        let tab = ws.active_tab_mut();
        for (index, position) in state.pressed.iter_mut().enumerate() {
            let Some(position) = position.take() else { continue };
            let Some((column, row)) = clamp_mouse_position(position, tab.terminal.screen()) else { continue };
            let button = [MouseButton::Left, MouseButton::Middle, MouseButton::Right][index];
            let release = MouseEvent { kind: MouseEventKind::Up(button), column, row, modifiers: KeyModifiers::NONE };
            if let Some(bytes) = mouse::encode_mouse(&release, tab.terminal.screen(), column, row)
                && let Some(ref mut pty) = tab.pty
            {
                pty.write(&bytes)?;
            }
        }
    }
    state.pressed = [None; 3];

    if desired.is_some() != state.enabled {
        if desired.is_some() {
            // Set first so cleanup also disables capture if writing the command fails.
            state.enabled = true;
            io::stdout().execute(EnableMouseCapture)?;
        } else {
            io::stdout().execute(DisableMouseCapture)?;
            state.enabled = false;
        }
    }
    state.tab = desired;
    Ok(())
}

fn toggle_desktop(
    ws: &mut workspace::Workspace, config_path: &std::path::Path, size: Size, show_desktop: bool, grid_rows: &mut u16, grid_cols: &mut u16,
) -> Result<bool, String> {
    let visible = !show_desktop;
    let (rows, cols) = grid_dimensions(size.width, size.height, visible);
    ws.resize_all(rows, cols).map_err(|error| error.to_string())?;
    config::set_show_desktop(config_path, visible).map_err(|error| format!("{error:#}"))?;
    *grid_rows = rows;
    *grid_cols = cols;
    Ok(visible)
}

fn grid_dimensions(width: u16, height: u16, show_desktop: bool) -> (u16, u16) {
    if show_desktop { (height.saturating_sub(3), width.saturating_sub(2)) } else { (height, width) }
}

#[cfg(test)]
mod task_shortcut_tests {
    use super::*;

    fn labels() -> Vec<(char, String)> {
        vec![('a', "Alpha".into()), ('b', "Beta".into()), ('C', "Charlie".into())]
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn direct_task_shortcuts_match_configured_characters() {
        let modifiers = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let labels = labels();
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('a'), modifiers), &labels, 1), Some(0));
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('b'), modifiers), &labels, 0), Some(1));
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('c'), modifiers), &labels, 0), Some(2));
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('c'), modifiers | KeyModifiers::SHIFT), &labels, 0), Some(2));
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('a'), modifiers | KeyModifiers::SHIFT), &labels, 0), None);
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('x'), modifiers), &labels, 0), None);
    }

    #[test]
    fn exact_case_wins_for_case_distinct_shortcuts() {
        let labels = vec![('a', "lower".into()), ('A', "upper".into())];
        let modifiers = KeyModifiers::CONTROL | KeyModifiers::ALT;
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('a'), modifiers), &labels, 0), Some(0));
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('a'), modifiers | KeyModifiers::SHIFT), &labels, 0), Some(1));
    }

    #[test]
    fn page_keys_cycle_and_wrap_without_extra_modifiers() {
        let modifiers = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let labels = labels();
        assert_eq!(task_shortcut_target(&key(KeyCode::PageDown, modifiers), &labels, 0), Some(1));
        assert_eq!(task_shortcut_target(&key(KeyCode::PageDown, modifiers), &labels, 2), Some(0));
        assert_eq!(task_shortcut_target(&key(KeyCode::PageUp, modifiers), &labels, 0), Some(2));
        assert_eq!(task_shortcut_target(&key(KeyCode::PageUp, modifiers), &labels, 2), Some(1));
        assert_eq!(task_shortcut_target(&key(KeyCode::PageUp, modifiers | KeyModifiers::SHIFT), &labels, 1), None);
        assert_eq!(task_shortcut_target(&key(KeyCode::PageDown, modifiers), &[], 0), None);
    }

    #[test]
    fn unrelated_and_more_modified_keys_are_not_reserved() {
        let labels = labels();
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('a'), KeyModifiers::CONTROL), &labels, 0), None);
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('a'), KeyModifiers::ALT), &labels, 0), None);
        assert_eq!(task_shortcut_target(&key(KeyCode::Char('a'), KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER), &labels, 0), None);
        assert_eq!(task_shortcut_target(&key(KeyCode::Left, KeyModifiers::CONTROL | KeyModifiers::ALT), &labels, 0), None);
    }
}

#[cfg(test)]
mod mouse_routing_tests {
    use super::*;

    fn event(kind: MouseEventKind) -> MouseEvent {
        MouseEvent { kind, column: 0, row: 0, modifiers: KeyModifiers::NONE }
    }

    #[test]
    fn drag_release_outside_uses_last_child_position() {
        let mut terminal = terminal::Terminal::new(10, 20);
        terminal.process(b"\x1b[?1002;1006h");
        let mut state = MouseState::default();
        let screen = terminal.screen();

        assert_eq!(state.route(&event(MouseEventKind::Down(MouseButton::Left)), Some((1, 2)), screen), Some(b"\x1b[<0;2;3M".to_vec()));
        assert_eq!(state.route(&event(MouseEventKind::Drag(MouseButton::Left)), Some((4, 5)), screen), Some(b"\x1b[<32;5;6M".to_vec()));
        assert_eq!(state.route(&event(MouseEventKind::Drag(MouseButton::Left)), None, screen), None);
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Left)), None, screen), Some(b"\x1b[<0;5;6m".to_vec()));
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Left)), Some((4, 5)), screen), None);
    }

    #[test]
    fn press_outside_does_not_start_a_child_drag() {
        let mut terminal = terminal::Terminal::new(10, 20);
        terminal.process(b"\x1b[?1002;1006h");
        let mut state = MouseState::default();
        let screen = terminal.screen();

        assert_eq!(state.route(&event(MouseEventKind::Down(MouseButton::Middle)), None, screen), None);
        assert_eq!(state.route(&event(MouseEventKind::Drag(MouseButton::Middle)), Some((2, 3)), screen), None);
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Middle)), Some((2, 3)), screen), None);
    }

    #[test]
    fn unmatched_left_events_do_not_release_a_held_right_button() {
        let mut terminal = terminal::Terminal::new(10, 20);
        terminal.process(b"\x1b[?1002;1006h");
        let mut state = MouseState::default();
        let screen = terminal.screen();

        assert_eq!(state.route(&event(MouseEventKind::Down(MouseButton::Right)), Some((1, 2)), screen), Some(b"\x1b[<2;2;3M".to_vec()));
        assert_eq!(state.route(&event(MouseEventKind::Drag(MouseButton::Left)), Some((2, 3)), screen), None);
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Left)), Some((2, 3)), screen), None);
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Right)), Some((2, 3)), screen), Some(b"\x1b[<2;3;4m".to_vec()));
    }

    #[test]
    fn outside_left_click_does_not_release_another_held_button() {
        let mut terminal = terminal::Terminal::new(10, 20);
        terminal.process(b"\x1b[?1002;1006h");
        let mut state = MouseState::default();
        let screen = terminal.screen();

        assert!(state.route(&event(MouseEventKind::Down(MouseButton::Middle)), Some((1, 2)), screen).is_some());
        assert_eq!(state.route(&event(MouseEventKind::Down(MouseButton::Left)), None, screen), None);
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Left)), None, screen), None);
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Middle)), None, screen), Some(b"\x1b[<1;2;3m".to_vec()));
    }

    #[test]
    fn unidentified_release_with_multiple_held_buttons_is_not_guessed() {
        let mut terminal = terminal::Terminal::new(10, 20);
        terminal.process(b"\x1b[?1000;1006h");
        let mut state = MouseState::default();
        let screen = terminal.screen();

        assert!(state.route(&event(MouseEventKind::Down(MouseButton::Middle)), Some((1, 2)), screen).is_some());
        assert!(state.route(&event(MouseEventKind::Down(MouseButton::Right)), Some((1, 2)), screen).is_some());
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Left)), Some((1, 2)), screen), None);
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Right)), Some((1, 2)), screen), Some(b"\x1b[<2;2;3m".to_vec()));
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Middle)), Some((1, 2)), screen), Some(b"\x1b[<1;2;3m".to_vec()));
    }

    #[test]
    fn release_after_resize_is_clamped_to_child_screen() {
        let mut terminal = terminal::Terminal::new(10, 20);
        terminal.process(b"\x1b[?1000;1006h");
        let mut state = MouseState::default();
        state.route(&event(MouseEventKind::Down(MouseButton::Right)), Some((19, 9)), terminal.screen()).unwrap();
        terminal.resize(5, 8);

        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Right)), None, terminal.screen()), Some(b"\x1b[<2;8;5m".to_vec()));
    }

    #[test]
    fn release_outside_legacy_coordinate_range_is_clamped() {
        let mut terminal = terminal::Terminal::new(240, 240);
        terminal.process(b"\x1b[?1000h");
        let mut state = MouseState::default();
        state.route(&event(MouseEventKind::Down(MouseButton::Left)), Some((0, 0)), terminal.screen()).unwrap();

        assert_eq!(
            state.route(&event(MouseEventKind::Up(MouseButton::Left)), Some((239, 239)), terminal.screen()),
            Some(b"\x1b[M#\xff\xff".to_vec())
        );
    }

    #[test]
    fn x10_press_mode_does_not_track_releases() {
        let mut terminal = terminal::Terminal::new(10, 20);
        terminal.process(b"\x1b[?9;1006h");
        let mut state = MouseState::default();

        assert_eq!(state.route(&event(MouseEventKind::Down(MouseButton::Left)), Some((1, 2)), terminal.screen()), Some(b"\x1b[<0;2;3M".to_vec()));
        assert_eq!(state.route(&event(MouseEventKind::Up(MouseButton::Left)), Some((1, 2)), terminal.screen()), None);
    }
}
