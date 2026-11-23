# Deskitty

**A terminal workspace manager for TUI applications.**

Deskitty runs several interactive terminal programs inside a single window and
lets you switch between them. Each tab owns a full pseudo-terminal with
256-color and 24-bit RGB emulation. The active tab fills the grid; a status bar
shows the available tabs.

Configuration is a YAML file. Tabs, working directories, screen automation,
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
- Optional embedded sounds per action.
- Startup switch to disable automatic actions.
- Debug trace console for matches, disappearance lifecycles, and fired actions.
- Optional borderless full-screen mode.

## Quick start

```sh
make dev
./target/debug/deskitty
```

Without a configuration file, deskitty starts a single `bash` tab. The default
config path is `~/.config/deskitty/default.conf`; use `-c` for a different file.
The `.conf` file still contains YAML. There is no automatic fallback to the
legacy `config.yaml`; explicit paths may use any extension.

```sh
./target/debug/deskitty -c path/to/config.yaml
```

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

Full documentation lives in [`docs/`](docs/) and is generated as a static
website with MkDocs:

```sh
python3 -m pip install -r requirements-docs.txt
make docs
```

The generated site is written to `site/`. Preview it locally with:

```sh
make docs-serve
```

- [Configuration](docs/configuration.md)
- [Events and rules](docs/events.md)
- [Keystrokes](docs/keystrokes.md)
- [Debug mode](docs/debugging.md) — trace console and selector workflow
- [Building](docs/building.md)

## Building

```sh
make dev       # debug build
make release   # optimized release build
make check     # format and clippy
make test      # cargo-nextest
make clean     # remove build artifacts
```

## Status

Deskitty is in an early stage. The current version proves the core
architecture: PTY spawning, full terminal emulation, Ratatui compositing,
multi-tab management, configurable events, and a popup command menu.
