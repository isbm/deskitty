# Deskitty

**A terminal workspace manager for TUI applications.**

Deskitty runs several interactive terminal programs inside a single window and
lets you switch between them. Each tab owns a full pseudo-terminal with
256-color and 24-bit RGB emulation. The active tab fills the grid; the status
bar shows the available tabs.

The configuration is a YAML file. Tabs, working directories, screen automation,
debug scanning, and the desktop frame are all controlled from it.

## Features

- Multiple tabs, each with its own PTY and terminal emulator.
- Full-screen terminal grid with resize support.
- Tab switching through a command menu or global shortcuts.
- Configurable working directory per tab.
- Text-triggered automation with background-colour matching.
- Disappearance triggers with a configurable timeout.
- Ordered rules with IDs, guards, and skip targets.
- Ordered keystroke lists with delays.
- Optional repeating actions while a match remains visible.
- Optional embedded action sounds.
- Startup switch to disable automatic actions.
- Debug trace console for matches, disappearance lifecycles, and fired actions.
- Optional borderless full-screen mode.

## Quick start

```sh
make dev
./target/debug/deskitty
```

Without a configuration file, deskitty starts a single `bash` tab.

To use a configuration file:

```sh
./target/debug/deskitty -c ~/.config/deskitty/default.conf
```

The default path is `~/.config/deskitty/default.conf`, so passing `-c` is only
needed for a different file. The `.conf` file still contains YAML; explicit
paths may use any extension. There is no automatic fallback to the legacy
`config.yaml`.

## Controls

| Key | Action |
| --- | --- |
| `Ctrl+\` | Open or close the Tasks menu |
| `Ctrl+Alt+` configured task shortcut | Switch directly to that task |
| `Ctrl+Alt+PageUp` / `Ctrl+Alt+PageDown` | Switch to the previous / next configured task |
| `Up` / `Down` | Move through menu items |
| `Enter` | Activate the selected item |
| Shortcut key | Activate a task or menu item directly |
| `Esc` | Close the menu |
| `q` | Quit from the Tasks menu |

Cycling follows configuration order, wraps at either end, and relaunches a
stopped target. The menu starts at the active task and visually separates the
tasks from standard actions with a divider. Deskitty intercepts matching global
chords before they reach the active child application; other keys typed while
the menu is closed go to that application.

Shortcut availability depends on the terminal, desktop, operating system, and
keyboard: some combinations may be intercepted or not distinguishable. In
legacy terminal input, `Ctrl+Alt+H`, `Ctrl+Alt+I`, and `Ctrl+Alt+M` may be
indistinguishable from `Alt+Backspace`, `Alt+Tab`, and `Alt+Enter`, respectively.
`Ctrl+Alt` with a nonletter shortcut may also be indistinguishable. Use the
`Ctrl+\` menu as the reliable fallback when global shortcuts are unavailable.

## Documentation

- [Configuration](configuration.md) — tabs, working directories, desktop, menu.
- [Events and rules](events.md) — matching, ordering, guards, disappearance
  timers, sounds, delays.
- [Keystrokes](keystrokes.md) — complete key reference and modifiers.
- [Debug mode](debugging.md) — trace console for matches, timers, and actions.
- [Building](building.md) — development, tests, and documentation site.
