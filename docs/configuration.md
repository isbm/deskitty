# Configuration

Deskitty reads a YAML configuration file. The default path is:

```text
~/.config/deskitty/default.conf
```

The `.conf` file still contains YAML. Use `-c` to load a different file; explicit
paths may use any extension, including `.yaml`:

```sh
deskitty -c path/to/config.yaml
```

### Invocation-name profiles

When launched under a different name, deskitty selects a profile using that
name. For example, a symlink `foobar -> /usr/bin/deskitty` loads:

```text
~/.config/deskitty/foobar.conf
```

Profile files contain the same YAML configuration despite the `.conf` extension.
Only the invocation's basename is used: `foobar`, `./foobar`, and
`/usr/local/bin/foobar` all select `foobar.conf`. The symlink target is not used
for profile selection. Launching as `deskitty` keeps the default `default.conf`.
An explicit `-c` overrides profile selection, so `foobar -c config.yaml` loads
`config.yaml` instead of `foobar.conf`.

If the automatically selected file does not exist, deskitty starts a single
`bash` tab; it does not fall back to another profile or `default.conf`. The legacy
`~/.config/deskitty/config.yaml` is never loaded automatically; use `-c` to load
it explicitly. A missing explicit `-c` file or malformed configuration is
reported as an error at startup.

## Full example

```yaml
actions: true
show_desktop: true
debug: false

tabs:
  - name: "Editor"
    shortcut: "e"
    command: ["editor"]
    default: true

  - name: "Shell"
    shortcut: "s"
    command: ["bash"]
    cwd: "~/work/my-project"
```

## Tabs

Each tab is one program running inside its own pseudo-terminal.

| Field | Required | Description |
| --- | --- | --- |
| `name` | yes | Label shown in the menu and status bar. |
| `shortcut` | yes | Single character used to jump to the tab from the menu or with `Ctrl+Alt`. |
| `command` | yes | Program and arguments as a YAML list. |
| `cwd` | no | Working directory for the program. |
| `default` | no | Starts this tab when deskitty launches. |

The first tab marked `default: true` becomes active. If no tab is marked,
the first tab is used.

`tabs` is an ordered list. Menu and status order follow the configuration
order.

### Switching tasks

Press `Ctrl+Alt` with a configured task's shortcut to switch directly to it.
For example, `Ctrl+Alt+E` switches to the `Editor` task in the example above.
`Ctrl+Alt+PageUp` and `Ctrl+Alt+PageDown` cycle through configured tasks in
order, wrapping at either end. Cycling to a stopped task relaunches it.
Deskitty intercepts matching global chords before they reach the active child
application.

Shortcut availability depends on the terminal, desktop, operating system, and
keyboard: some combinations may be intercepted or not distinguishable. In
legacy terminal input, `Ctrl+Alt+H`, `Ctrl+Alt+I`, and `Ctrl+Alt+M` may be
indistinguishable from `Alt+Backspace`, `Alt+Tab`, and `Alt+Enter`, respectively.
`Ctrl+Alt` with a nonletter shortcut may also be indistinguishable. Use the
`Ctrl+\` menu as the reliable fallback when global shortcuts are unavailable.

### Working directory

If `cwd` is omitted, the tab starts in the directory where deskitty was
launched.

`cwd` accepts:

- an absolute path,
- a path starting with `~` or `~/` (expanded from `$HOME`),
- a path relative to deskitty's launch directory.

The directory must exist. An invalid directory is reported when the tab is
spawned.

## Actions

Automatic event actions are enabled by default:

```yaml
actions: true
```

Set it to `false` to start with actions paused:

```yaml
actions: false
```

While actions are paused, match gates continue to update, so resuming does not
replay prompts that appeared during the pause. Keystrokes and sounds are not
sent or played.

The setting only controls the starting state. It can be toggled at runtime from
the command menu.

## Desktop frame

The colored frame and status bar are shown by default:

```yaml
show_desktop: true
```

Set it to `false` to run without the frame or status bar:

```yaml
show_desktop: false
```

In that mode the terminal grid uses the entire window, and the PTYs are
resized to the full terminal dimensions. `Ctrl+\` is handled by deskitty
itself, so the command menu still opens while the desktop is hidden.

The setting controls the starting state and is updated when it is toggled from
the command menu.

## Command menu

Press `Ctrl+\` to open the Tasks menu. It starts at the active task and contains,
in order:

1. Tabs, in configuration order.
2. `Stop actions` / `Resume actions`.
3. `Hide desktop` / `Show desktop`.
4. `Quit`.

A divider visually separates the tasks from the standard actions.

### Actions toggle

`Stop actions` pauses automatic event keystrokes and sounds. Normal typing is
unaffected. Match gates continue to update while paused, so resuming does not
replay prompts that appeared during the pause.

The toggle always starts in the state configured by `actions`.

### Desktop toggle

`Hide desktop` removes the frame and status bar and expands the terminal to the
full window. `Show desktop` restores them and resizes the terminal back to the
inset grid.

Both toggles take effect immediately and persist the updated `show_desktop`
setting for the next start.

## Debug mode

Set `debug: true` to show the trace console:

```yaml
debug: true
```

Debug mode only adds tracing. It does not change whether actions execute. To
trace without sending keystrokes or playing sounds, also set `actions: false`:

```yaml
actions: false
debug: true
```

See [Debug mode](debugging.md) for the console and workflow.

## Event rules

Text-triggered rules live under `events.on_text`. See
[Events and rules](events.md) for the full schema.
