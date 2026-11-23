#![cfg(target_os = "linux")]

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const HELPER_DIR: &str = "DESKITTY_PASTE_PTY_HELPER_DIR";
const START: &[u8] = b"\x1b[200~";
const END: &[u8] = b"\x1b[201~";
const PAYLOAD: &str = "first line\nsnow: 雪🙂\r\n\t\0\x03\x1b[A\x7f\nlast";
const SENTINEL: u8 = b'!';
const TIMEOUT: Duration = Duration::from_secs(10);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..1000 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("deskitty-paste-pty-{}-{id}", std::process::id()));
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
        let result = unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) };
        assert_eq!(result, 0, "openpty: {}", io::Error::last_os_error());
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
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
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
                panic!("deskitty exited {status} while waiting for {description}; output: {:?}", String::from_utf8_lossy(&self.output));
            }
            assert!(Instant::now() < deadline, "timed out waiting for {description}; output: {:?}", String::from_utf8_lossy(&self.output));
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let deadline = Instant::now() + TIMEOUT;
        let mut sent = 0;
        while sent < bytes.len() {
            match self.master.write(&bytes[sent..]) {
                Ok(0) => panic!("outer PTY write returned zero after {sent} bytes"),
                Ok(n) => sent += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(2)),
                Err(e) => panic!("write outer PTY after {sent} bytes: {e}"),
            }
            self.drain();
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!("deskitty exited {status} after writing {sent} bytes; output: {:?}", String::from_utf8_lossy(&self.output));
            }
            assert!(Instant::now() < deadline, "timed out writing outer PTY after {sent}/{} bytes", bytes.len());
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
            thread::sleep(Duration::from_millis(10));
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

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn yaml_string(value: &Path) -> String {
    format!("'{}'", value.to_str().expect("UTF-8 path").replace('\'', "''"))
}

fn write_config(dir: &Path) -> PathBuf {
    let config = dir.join("config.yaml");
    let helper = std::env::current_exe().expect("integration test executable");
    fs::write(
        &config,
        format!(
            "actions: false\nshow_desktop: false\ntabs:\n  - name: helper\n    shortcut: h\n    command: [{}, '--exact', 'pty_helper', '--nocapture']\n",
            yaml_string(&helper)
        ),
    )
    .unwrap();
    config
}

fn large_paste() -> Vec<u8> {
    let mut bytes = START.to_vec();
    bytes.extend_from_slice("large line: 雪🙂\r\n\t\0\x03\n".repeat(12_000).as_bytes());
    bytes.extend_from_slice(END);
    bytes
}

#[test]
fn bracketed_paste_round_trip() {
    let temp = TempDir::new();
    let config = write_config(&temp.0);
    let mut outer = OuterPty::spawn(&config, &temp.0);
    outer.wait_for("outer bracketed paste enable", |output| contains(output, b"\x1b[?2004h"));

    for (stage, framed) in [("enabled", true), ("disabled", false)] {
        let ready = temp.0.join(format!("{stage}.ready"));
        outer.wait_for(&format!("helper {stage} ready"), |_| ready.is_file());

        let mut paste = START.to_vec();
        paste.extend_from_slice(PAYLOAD.as_bytes());
        paste.extend_from_slice(END);
        outer.send(&paste);

        // Wait for at least one forwarded byte before sending the separate key.
        // This prevents the outer input parser from combining it with the paste.
        let recorded = temp.0.join(format!("{stage}.bytes"));
        outer.wait_for(&format!("{stage} paste to arrive"), |_| fs::metadata(&recorded).is_ok_and(|m| m.len() > 0));
        outer.send(&[SENTINEL]);
        let done = temp.0.join(format!("{stage}.done"));
        outer.wait_for(&format!("{stage} paste sentinel"), |_| done.is_file());

        let mut expected = Vec::new();
        if framed {
            expected.extend_from_slice(START);
        }
        expected.extend_from_slice(PAYLOAD.as_bytes());
        if framed {
            expected.extend_from_slice(END);
        }
        assert_eq!(fs::read(recorded).unwrap(), expected, "{stage} paste bytes");
        if framed {
            fs::write(temp.0.join("next"), b"").unwrap();
        }
    }

    outer.drain();
    let before_shutdown = outer.output.len();
    fs::write(temp.0.join("stop"), b"").unwrap();
    outer.wait_for_exit();
    assert!(contains(&outer.output[before_shutdown..], b"\x1b[?2004l"), "cleanup did not disable outer bracketed paste");
}

#[test]
fn large_paste_survives_child_pty_backpressure() {
    let temp = TempDir::new();
    let config = write_config(&temp.0);
    fs::write(temp.0.join("large"), b"").unwrap();
    let mut outer = OuterPty::spawn(&config, &temp.0);
    outer.wait_for("outer bracketed paste enable", |output| contains(output, b"\x1b[?2004h"));
    outer.wait_for("helper enabled ready", |_| temp.0.join("enabled.ready").is_file());

    let expected = large_paste();
    assert!(expected.len() > 256 * 1024);
    outer.send(&expected);
    outer.wait_for("unread data in the child PTY", |_| temp.0.join("large.blocked").is_file());
    // This child output can only be rendered after the paste write returns and
    // the main loop polls the child again; it does not cause a PTY input write.
    outer.wait_for("backpressure marker rendered", |output| contains(output, b"PTY_BACKPRESSURE_OBSERVED"));
    let hold_until = Instant::now() + Duration::from_millis(300);
    outer.wait_for("child PTY backpressure interval", |_| Instant::now() >= hold_until);
    fs::write(temp.0.join("large.release"), b"").unwrap();

    // No further input is sent until the entire paste arrives: another key
    // could otherwise flush the pending queue and hide a missing poll retry.
    outer.wait_for("complete large paste", |_| temp.0.join("large.complete").is_file());
    assert_eq!(fs::read(temp.0.join("large.bytes")).unwrap(), expected, "large paste bytes");
    outer.send(&[SENTINEL]);
    outer.wait_for("large paste sentinel", |_| temp.0.join("large.done").is_file());
    fs::write(temp.0.join("stop"), b"").unwrap();
    outer.wait_for_exit();
}

// Invoked as a tab program by the real deskitty process. The env flag is set
// only on that subprocess, not in the test runner's global environment.
#[test]
fn pty_helper() {
    let Some(dir) = std::env::var_os(HELPER_DIR) else { return };
    let dir = PathBuf::from(dir);
    let parent = unsafe { libc::getppid() };
    let deadline = Instant::now() + Duration::from_secs(60);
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
            if n < 0 {
                let error = io::Error::last_os_error();
                assert!(error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::Interrupted, "helper read: {error}");
            } else {
                panic!("helper PTY closed");
            }
            thread::sleep(Duration::from_millis(5));
        }
    };

    for (stage, mode) in [("enabled", b'h'), ("disabled", b'l')] {
        // The cursor-position response is sent only after the mode has been
        // parsed, providing a handshake rather than an arbitrary delay.
        io::stdout().write_all(&[b'\x1b', b'[', b'?', b'2', b'0', b'0', b'4', mode, b'\x1b', b'[', b'6', b'n']).unwrap();
        io::stdout().flush().unwrap();
        let mut response = Vec::new();
        while !response.ends_with(b"R") {
            response.push(read_byte());
            assert!(response.len() <= 64, "unexpected terminal response: {response:?}");
        }
        assert!(response.starts_with(b"\x1b["), "unexpected terminal response: {response:?}");
        fs::write(dir.join(format!("{stage}.ready")), b"").unwrap();
        if stage == "enabled" && dir.join("large").is_file() {
            loop {
                check();
                let mut available: libc::c_int = 0;
                assert_eq!(unsafe { libc::ioctl(fd, libc::FIONREAD, &mut available) }, 0, "FIONREAD: {}", io::Error::last_os_error());
                if available >= 1024 {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            fs::write(dir.join("large.blocked"), b"").unwrap();
            io::stdout().write_all(b"\r\nPTY_BACKPRESSURE_OBSERVED\r\n").unwrap();
            io::stdout().flush().unwrap();
            while !dir.join("large.release").is_file() {
                check();
                thread::sleep(Duration::from_millis(5));
            }

            let expected_len = large_paste().len();
            let mut recorded = File::create(dir.join("large.bytes")).unwrap();
            let mut count = 0;
            let mut buffer = [0u8; 8192];
            while count < expected_len {
                check();
                let remaining = (expected_len - count).min(buffer.len());
                let n = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), remaining) };
                if n > 0 {
                    recorded.write_all(&buffer[..n as usize]).unwrap();
                    count += n as usize;
                } else if n == 0 {
                    panic!("helper PTY closed after {count}/{expected_len} bytes");
                } else {
                    let error = io::Error::last_os_error();
                    assert!(error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::Interrupted, "helper read: {error}");
                    thread::sleep(Duration::from_millis(5));
                }
            }
            drop(recorded);
            fs::write(dir.join("large.complete"), b"").unwrap();
            assert_eq!(read_byte(), SENTINEL, "extra data after large paste");
            fs::write(dir.join("large.done"), b"").unwrap();
            while !dir.join("stop").is_file() {
                check();
                thread::sleep(Duration::from_millis(5));
            }
            return;
        }
        let mut recorded = OpenOptions::new().create(true).truncate(true).write(true).open(dir.join(format!("{stage}.bytes"))).unwrap();
        loop {
            let byte = read_byte();
            if byte == SENTINEL {
                break;
            }
            recorded.write_all(&[byte]).unwrap();
        }
        drop(recorded);
        fs::write(dir.join(format!("{stage}.done")), b"").unwrap();
        let next = dir.join(if stage == "enabled" { "next" } else { "stop" });
        while !next.is_file() {
            check();
            thread::sleep(Duration::from_millis(5));
        }
    }
}
