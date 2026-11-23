#![cfg(target_os = "linux")]

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const HELPER_DIR: &str = "DESKITTY_MOUSE_PTY_HELPER_DIR";
const TIMEOUT: Duration = Duration::from_secs(10);
const SENTINEL: u8 = b'z';
const CAPTURE_ON: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1015h\x1b[?1006h";
const CAPTURE_OFF: &[u8] = b"\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const PASTE: &[u8] = b"line one\nline two\t\x03";

// Each stage ends with a cursor-position request. Its reply proves that the
// preceding mode changes have been consumed by the inner terminal parser.
const STAGES: &[(&str, &[u8])] = &[
    ("initial", b"\x1b[?2004h"),
    ("normal", b"\x1b[?1000;1006h"),
    ("drag", b"\x1b[?1002h"),
    ("motion", b"\x1b[?1003h"),
    ("x10", b"\x1b[?9h"),
    ("legacy", b"\x1b[?1000h\x1b[?1006l"),
    ("off", b"\x1b[?1000l"),
    ("reset_on", b"\x1b[?1002h"),
    ("reset", b"\x1bc"),
    ("cleanup_on", b"\x1b[?1000;1006h"),
];

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..1000 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("deskitty-mouse-pty-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create {}: {e}", path.display()),
            }
        }
        panic!("could not create unique test directory");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct OuterPty {
    master: File,
    child: Child,
    output: Vec<u8>,
}

impl OuterPty {
    fn spawn(config: &Path, dir: &Path) -> Self {
        let mut master = -1;
        let mut slave = -1;
        let size = libc::winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 };
        assert_eq!(
            unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) },
            0,
            "openpty: {}",
            io::Error::last_os_error()
        );
        let master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
            assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }, 0, "fcntl: {}", io::Error::last_os_error());
        }
        set_nonblocking(master.as_raw_fd());

        let mut command = Command::new(env!("CARGO_BIN_EXE_deskitty"));
        command
            .arg("--config")
            .arg(config)
            .env(HELPER_DIR, dir)
            .env("HOME", dir)
            .env("TMPDIR", dir)
            .env("PATH", dir)
            .env("TERM", "xterm-256color")
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave));
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().expect("spawn deskitty");
        Self { master, child, output: Vec::new() }
    }

    fn drain(&mut self) {
        let mut buf = [0; 8192];
        loop {
            match self.master.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => self.output.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.raw_os_error() == Some(libc::EIO) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => panic!("read outer PTY: {e}"),
            }
        }
    }

    fn wait_for(&mut self, description: &str, mut ready: impl FnMut(&[u8]) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.drain();
            if ready(&self.output) {
                return;
            }
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!("deskitty exited {status} waiting for {description}; output: {:?}", String::from_utf8_lossy(&self.output));
            }
            assert!(Instant::now() < deadline, "timed out waiting for {description}; output: {:?}", String::from_utf8_lossy(&self.output));
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let deadline = Instant::now() + TIMEOUT;
        let mut sent = 0;
        while sent < bytes.len() {
            match self.master.write(&bytes[sent..]) {
                Ok(0) => panic!("outer PTY write returned zero"),
                Ok(n) => sent += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(2)),
                Err(e) => panic!("write outer PTY: {e}"),
            }
            self.drain();
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!("deskitty exited {status} during input; output: {:?}", String::from_utf8_lossy(&self.output));
            }
            assert!(Instant::now() < deadline, "timed out writing outer PTY");
        }
    }

    fn wait_for_exit(&mut self) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.drain();
            if let Some(status) = self.child.try_wait().unwrap() {
                self.drain();
                assert!(status.success(), "deskitty exited {status}; output: {:?}", String::from_utf8_lossy(&self.output));
                return;
            }
            assert!(Instant::now() < deadline, "deskitty did not exit; output: {:?}", String::from_utf8_lossy(&self.output));
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for OuterPty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn set_nonblocking(fd: libc::c_int) {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    assert!(flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0, "fcntl: {}", io::Error::last_os_error());
}

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

fn write_config(dir: &Path, desktop: bool) -> PathBuf {
    let path = dir.join("config.yaml");
    let helper = std::env::current_exe().unwrap();
    let helper = helper.to_str().unwrap().replace('\'', "''");
    fs::write(
        &path,
        format!("actions: false\nshow_desktop: {desktop}\ntabs:\n  - name: helper\n    shortcut: h\n    command: ['{helper}', '--exact', 'pty_helper', '--nocapture']\n"),
    )
    .unwrap();
    path
}

fn sgr(cb: u8, x: u16, y: u16, release: bool) -> Vec<u8> {
    format!("\x1b[<{cb};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes()
}

fn legacy(cb: u8, x: u8, y: u8) -> Vec<u8> {
    vec![0x1b, b'[', b'M', cb + 32, x + 32, y + 32]
}

fn exercise(desktop: bool) {
    let temp = TempDir::new();
    let config = write_config(&temp.0, desktop);
    let mut outer = OuterPty::spawn(&config, &temp.0);
    outer.wait_for("outer bracketed paste enable", |out| contains(out, b"\x1b[?2004h"));

    let (x, y) = if desktop { (9, 5) } else { (10, 6) };
    for &(stage, _) in STAGES {
        outer.drain();
        let before = outer.output.len();
        fs::write(temp.0.join(format!("{stage}.go")), b"").unwrap();
        outer.wait_for(&format!("{stage} ready"), |_| temp.0.join(format!("{stage}.ready")).is_file());
        let capture = match stage {
            "normal" | "reset_on" | "cleanup_on" => Some(CAPTURE_ON),
            "off" | "reset" => Some(CAPTURE_OFF),
            _ => None,
        };
        if let Some(sequence) = capture {
            outer.wait_for(&format!("{stage} outer capture transition"), |out| contains(&out[before..], sequence));
        }

        let mut events = Vec::new();
        let mut expected = Vec::new();
        let mut event = |cb, release, forward: Option<(u8, bool)>| {
            events.extend(sgr(cb, 10, 6, release));
            if let Some((out_cb, out_release)) = forward {
                if stage == "legacy" || stage == "reset_on" {
                    expected.extend(legacy(out_cb, x as u8, y as u8));
                } else {
                    expected.extend(sgr(out_cb, x, y, out_release));
                }
            }
        };
        match stage {
            "normal" => {
                event(0, false, Some((0, false)));
                event(32, false, None);
                event(0, true, Some((0, true)));
                event(22, false, Some((22, false)));
                event(22, true, Some((22, true)));
                event(64, false, Some((64, false)));
                event(65, false, Some((65, false)));
                event(35, false, None);
            }
            "drag" => {
                event(1, false, Some((1, false)));
                event(33, false, Some((33, false)));
                event(35, false, None);
                event(1, true, Some((1, true)));
                event(65, false, Some((65, false)));
            }
            "motion" => {
                event(35, false, Some((35, false)));
                event(2, false, Some((2, false)));
                event(34, false, Some((34, false)));
                event(2, true, Some((2, true)));
            }
            "x10" => {
                event(20, false, Some((0, false)));
                event(32, false, None);
                event(0, true, None);
                event(35, false, None);
                event(64, false, None);
            }
            "legacy" => {
                event(2, false, Some((2, false)));
                event(34, false, None);
                event(2, true, Some((3, false)));
                event(64, false, Some((64, false)));
                event(35, false, None);
            }
            "reset_on" | "cleanup_on" => {
                event(0, false, Some((0, false)));
                event(0, true, Some((if stage == "reset_on" { 3 } else { 0 }, true)));
            }
            _ => {
                event(0, false, None);
                event(0, true, None);
                event(64, false, None);
            }
        }
        if stage == "motion" && desktop {
            // The frame and status line are outside the child's grid.
            for (col, row) in [(1, 1), (2, 1), (1, 2), (80, 2), (2, 23), (2, 24)] {
                events.extend(sgr(0, col, row, false));
            }
            events.extend(sgr(0, 2, 2, false));
            expected.extend(sgr(0, 1, 1, false));
            events.extend(sgr(0, 2, 2, true));
            expected.extend(sgr(0, 1, 1, true));
            events.extend(sgr(0, 79, 22, false));
            expected.extend(sgr(0, 78, 21, false));
            events.extend(sgr(0, 79, 22, true));
            expected.extend(sgr(0, 78, 21, true));
        }
        if stage == "normal" {
            // An unmatched left release must not be guessed as the right
            // button's release, even when only that button is held.
            events.extend(sgr(2, 10, 6, false));
            events.extend(sgr(0, 10, 6, true));
            events.extend(sgr(2, 10, 6, true));
            expected.extend(sgr(2, x, y, false));
            expected.extend(sgr(2, x, y, true));
        }
        outer.send(&events);

        if matches!(stage, "initial" | "normal" | "off" | "reset") {
            let mut paste = PASTE_START.to_vec();
            paste.extend_from_slice(PASTE);
            paste.extend_from_slice(PASTE_END);
            outer.send(&paste);
            if stage != "reset" {
                expected.extend_from_slice(PASTE_START);
            }
            expected.extend_from_slice(PASTE);
            if stage != "reset" {
                expected.extend_from_slice(PASTE_END);
            }
            let bytes = temp.0.join(format!("{stage}.bytes"));
            outer.wait_for(&format!("{stage} paste arrival"), |_| fs::metadata(&bytes).is_ok_and(|m| m.len() >= expected.len() as u64));
        }
        outer.send(&[SENTINEL]);
        outer.wait_for(&format!("{stage} sentinel"), |_| temp.0.join(format!("{stage}.done")).is_file());
        assert_eq!(fs::read(temp.0.join(format!("{stage}.bytes"))).unwrap(), expected, "{stage}, desktop={desktop}");
        if stage == "initial" {
            assert!(!contains(&outer.output, CAPTURE_ON), "capture enabled with mouse mode off");
        }
        assert!(!contains(&outer.output, b"\x1b[?2004l"), "outer bracketed paste disabled before shutdown");
    }

    outer.drain();
    let before = outer.output.len();
    fs::write(temp.0.join("stop"), b"").unwrap();
    outer.wait_for_exit();
    assert!(contains(&outer.output[before..], CAPTURE_OFF), "cleanup did not disable mouse capture");
    assert!(contains(&outer.output[before..], b"\x1b[?2004l"), "cleanup did not disable bracketed paste");
}

#[test]
fn mouse_forwarding_without_desktop() {
    exercise(false);
}

#[test]
fn mouse_forwarding_with_desktop() {
    exercise(true);
}

#[test]
fn capture_follows_active_tab() {
    let temp = TempDir::new();
    let a = temp.0.join("a");
    let b = temp.0.join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(temp.0.join("multitab"), b"").unwrap();
    let quote = |path: &Path| format!("'{}'", path.to_str().unwrap().replace('\'', "''"));
    let helper = quote(&std::env::current_exe().unwrap());
    let config = temp.0.join("config.yaml");
    fs::write(
        &config,
        format!(
            "actions: false\nshow_desktop: false\ntabs:\n  - name: first\n    shortcut: a\n    cwd: {}\n    command: [{helper}, '--exact', 'pty_helper', '--nocapture']\n  - name: second\n    shortcut: b\n    cwd: {}\n    command: [{helper}, '--exact', 'pty_helper', '--nocapture']\n",
            quote(&a),
            quote(&b)
        ),
    )
    .unwrap();
    let mut outer = OuterPty::spawn(&config, &temp.0);
    fs::write(a.join("initial.go"), b"").unwrap();
    fs::write(b.join("initial.go"), b"").unwrap();
    outer.wait_for("both children ready", |_| a.join("initial.ready").is_file() && b.join("initial.ready").is_file());
    outer.send(&[SENTINEL]);
    outer.wait_for("first child initial sentinel", |_| a.join("initial.done").is_file());
    assert_eq!(fs::read(a.join("initial.bytes")).unwrap(), b"");

    // Select B and wait for an ordinary key to arrive, not just for the menu
    // output: that establishes which tab is active before changing A's mode.
    outer.send(b"\x1cbk");
    outer.wait_for("second child selected", |_| fs::metadata(b.join("initial.bytes")).is_ok_and(|m| m.len() == 1));
    outer.drain();
    let before = outer.output.len();
    fs::write(a.join("normal.go"), b"").unwrap();
    outer.wait_for("inactive child enables mouse", |_| a.join("normal.ready").is_file());
    outer.send(&sgr(0, 10, 6, false));
    outer.send(&sgr(0, 10, 6, true));
    outer.send(&[SENTINEL]);
    outer.wait_for("second child sentinel", |_| b.join("initial.done").is_file());
    assert_eq!(fs::read(b.join("initial.bytes")).unwrap(), b"k", "mouse was forwarded to a tab with tracking off");
    assert!(!contains(&outer.output[before..], CAPTURE_ON), "inactive tab enabled outer capture");
    fs::write(b.join("normal.mode"), b"").unwrap();
    fs::write(b.join("normal.go"), b"").unwrap();
    outer.wait_for("second child ready for another input", |_| b.join("normal.ready").is_file());

    outer.drain();
    let before = outer.output.len();
    outer.send(b"\x1ca");
    outer.wait_for("capture enabled for selected first child", |out| contains(&out[before..], CAPTURE_ON));
    let mut input = sgr(0, 10, 6, false);
    input.extend(sgr(0, 10, 6, true));
    outer.send(&input);
    outer.send(&[SENTINEL]);
    outer.wait_for("first child mouse sentinel", |_| a.join("normal.done").is_file());
    assert_eq!(fs::read(a.join("normal.bytes")).unwrap(), input);

    outer.drain();
    let before = outer.output.len();
    outer.send(b"\x1cb");
    outer.send(&[SENTINEL]);
    outer.wait_for("second child reselected", |_| b.join("normal.done").is_file());
    assert_eq!(fs::read(b.join("normal.bytes")).unwrap(), b"");
    assert!(contains(&outer.output[before..], CAPTURE_OFF), "switching to a mouse-off tab did not disable capture");
    assert!(!contains(&outer.output[before..], CAPTURE_ON), "capture remained enabled on the mouse-off tab");

    outer.drain();
    let before = outer.output.len();
    outer.send(b"\x1ca");
    outer.wait_for("capture restored for first child", |out| contains(&out[before..], CAPTURE_ON));

    // A global task shortcut can switch tabs while a child-owned button is
    // held. Release it in the old child before disabling its mouse capture.
    fs::write(a.join("drag.go"), b"").unwrap();
    outer.wait_for("first child drag mode", |_| a.join("drag.ready").is_file());
    let down = sgr(0, 10, 6, false);
    let up = sgr(0, 10, 6, true);
    outer.send(&down);
    outer.wait_for("first child mouse down", |_| fs::metadata(a.join("drag.bytes")).is_ok_and(|m| m.len() >= down.len() as u64));
    outer.drain();
    let before = outer.output.len();
    outer.send(b"\x1b\x02"); // Ctrl+Alt+B, without opening the menu.
    outer.wait_for("global switch disables capture", |out| contains(&out[before..], CAPTURE_OFF));
    outer.wait_for("first child synthetic mouse release", |_| {
        fs::metadata(a.join("drag.bytes")).is_ok_and(|m| m.len() >= (down.len() + up.len()) as u64)
    });
    fs::write(b.join("drag.mode"), b"").unwrap();
    fs::write(b.join("drag.go"), b"").unwrap();
    outer.wait_for("second child ready after global switch", |_| b.join("drag.ready").is_file());
    outer.send(&[SENTINEL]);
    outer.wait_for("second child global-switch sentinel", |_| b.join("drag.done").is_file());
    assert_eq!(fs::read(b.join("drag.bytes")).unwrap(), b"", "global shortcut leaked to the new tab");

    outer.drain();
    let before = outer.output.len();
    outer.send(b"\x1b\x01"); // Ctrl+Alt+A.
    outer.wait_for("capture restored after global switch", |out| contains(&out[before..], CAPTURE_ON));
    outer.send(&[SENTINEL]);
    outer.wait_for("first child drag sentinel", |_| a.join("drag.done").is_file());
    let mut expected = down;
    expected.extend(up);
    assert_eq!(fs::read(a.join("drag.bytes")).unwrap(), expected);

    outer.drain();
    let before = outer.output.len();
    fs::write(a.join("stop"), b"").unwrap();
    fs::write(b.join("stop"), b"").unwrap();
    outer.wait_for_exit();
    assert!(contains(&outer.output[before..], CAPTURE_OFF), "cleanup did not disable mouse capture");
}

// This test executable is also the tab program. Only deskitty's child inherits
// HELPER_DIR; the ordinary test runner returns immediately.
#[test]
fn pty_helper() {
    let Some(dir) = std::env::var_os(HELPER_DIR) else { return };
    let mut dir = PathBuf::from(dir);
    if dir.join("multitab").is_file() {
        dir = std::env::current_dir().unwrap();
    }
    let parent = unsafe { libc::getppid() };
    let deadline = Instant::now() + Duration::from_secs(120);
    let fd = libc::STDIN_FILENO;
    let mut termios = unsafe { std::mem::zeroed::<libc::termios>() };
    assert_eq!(unsafe { libc::tcgetattr(fd, &mut termios) }, 0, "tcgetattr: {}", io::Error::last_os_error());
    unsafe { libc::cfmakeraw(&mut termios) };
    assert_eq!(unsafe { libc::tcsetattr(fd, libc::TCSANOW, &termios) }, 0, "tcsetattr: {}", io::Error::last_os_error());
    set_nonblocking(fd);

    let check = || {
        assert!(Instant::now() < deadline, "helper timed out");
        assert_eq!(unsafe { libc::getppid() }, parent, "deskitty exited unexpectedly");
    };
    let read_byte = || -> u8 {
        loop {
            check();
            let mut byte = 0;
            let n = unsafe { libc::read(fd, (&mut byte as *mut u8).cast(), 1) };
            if n == 1 {
                return byte;
            }
            if n == 0 {
                panic!("helper PTY closed");
            }
            let error = io::Error::last_os_error();
            assert!(error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::Interrupted, "helper read: {error}");
            thread::sleep(Duration::from_millis(5));
        }
    };

    for &(stage, mode) in STAGES {
        while !dir.join(format!("{stage}.go")).is_file() {
            if dir.join("stop").is_file() {
                return;
            }
            check();
            thread::sleep(Duration::from_millis(5));
        }
        let mut stdout = io::stdout().lock();
        let override_mode = fs::read(dir.join(format!("{stage}.mode"))).ok();
        stdout.write_all(override_mode.as_deref().unwrap_or(mode)).unwrap();
        stdout.write_all(b"\x1b[6n").unwrap();
        stdout.flush().unwrap();
        drop(stdout);
        let mut response = Vec::new();
        while !response.ends_with(b"R") {
            response.push(read_byte());
            assert!(response.len() <= 64, "unexpected cursor response: {response:?}");
        }
        assert!(response.starts_with(b"\x1b["), "unexpected cursor response: {response:?}");
        let mut recorded = File::create(dir.join(format!("{stage}.bytes"))).unwrap();
        fs::write(dir.join(format!("{stage}.ready")), b"").unwrap();
        loop {
            let byte = read_byte();
            if byte == SENTINEL {
                break;
            }
            recorded.write_all(&[byte]).unwrap();
        }
        drop(recorded);
        fs::write(dir.join(format!("{stage}.done")), b"").unwrap();
    }
    while !dir.join("stop").is_file() {
        check();
        thread::sleep(Duration::from_millis(5));
    }
}
