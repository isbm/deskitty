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

const HELPER_DIR: &str = "DESKITTY_TASK_MENU_PTY_HELPER_DIR";
const TIMEOUT: Duration = Duration::from_secs(10);
const SENTINEL: u8 = b'!';

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..1000 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("deskitty-task-menu-pty-{}-{id}", std::process::id()));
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

    fn wait_for(&mut self, description: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.drain();
            if ready() {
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

fn yaml_string(path: &Path) -> String {
    format!("'{}'", path.to_str().expect("UTF-8 path").replace('\'', "''"))
}

fn read_number(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.parse().ok()
}

struct Task {
    dir: PathBuf,
    pid: u32,
    acks: u32,
    expected: Vec<u8>,
}

struct Harness {
    outer: OuterPty,
    tasks: Vec<Task>,
    temp: TempDir,
}

impl Harness {
    fn new() -> Self {
        let temp = TempDir::new();
        let helper = yaml_string(&std::env::current_exe().unwrap());
        let mut config = String::from("actions: false\nshow_desktop: false\ntabs:\n");
        let mut tasks = Vec::new();
        for (index, shortcut) in ['x', 'y', 'z'].into_iter().enumerate() {
            let dir = temp.0.join(shortcut.to_string());
            fs::create_dir(&dir).unwrap();
            config.push_str(&format!(
                "  - name: task_{shortcut}\n    shortcut: {shortcut}\n    default: {}\n    cwd: {}\n    command: [{helper}, '--exact', 'pty_helper', '--nocapture']\n",
                index == 1,
                yaml_string(&dir)
            ));
            tasks.push(Task { dir, pid: 0, acks: 0, expected: Vec::new() });
        }
        let config_path = temp.0.join("config.yaml");
        fs::write(&config_path, config).unwrap();
        let mut outer = OuterPty::spawn(&config_path, &temp.0);
        for task in &mut tasks {
            let ready = task.dir.join("ready");
            outer.wait_for(&format!("{} helper ready", task.dir.display()), || read_number(&ready).is_some());
            task.pid = read_number(&ready).unwrap();
        }
        Self { outer, tasks, temp }
    }

    fn probe(&mut self, input: &[u8], active: usize, forwarded: &[u8], description: &str) {
        let task = &mut self.tasks[active];
        task.expected.extend_from_slice(forwarded);
        task.acks += 1;
        let progress = task.dir.join(format!("{}.progress", task.pid));
        let log = task.dir.join(format!("{}.bytes", task.pid));
        let mut bytes = input.to_vec();
        bytes.push(SENTINEL);
        self.outer.send(&bytes);
        self.outer.wait_for(description, || read_number(&progress).is_some_and(|n| n >= task.acks));
        assert_eq!(fs::read(log).unwrap(), task.expected, "{description}: child input");
    }

    fn stop_task(&mut self, index: usize) {
        let task = &self.tasks[index];
        fs::write(task.dir.join("stop"), b"").unwrap();
        let pid = task.pid as libc::pid_t;
        self.outer.wait_for("deskitty to reap stopped task", || {
            (unsafe { libc::kill(pid, 0) }) == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        });
        assert_eq!(fs::read(task.dir.join(format!("{}.bytes", task.pid))).unwrap(), task.expected, "stopped task input");
    }

    fn relaunch(&mut self, input: &[u8], index: usize) {
        let task = &mut self.tasks[index];
        let old_pid = task.pid;
        let ready = task.dir.join("ready");
        self.outer.send(input);
        self.outer.wait_for("relaunch helper ready", || read_number(&ready).is_some_and(|pid| pid != old_pid));
        task.pid = read_number(&ready).unwrap();
        task.acks = 0;
        task.expected.clear();
        self.probe(b"", index, b"", "relaunched task selected");
    }

    fn finish(mut self) {
        // Revisit every child to establish a final input barrier before checking
        // its entire log, including any shortcut accidentally sent away from it.
        for (index, shortcut) in b"xyz".iter().copied().enumerate() {
            self.probe(&[0x1c, shortcut], index, b"", "final child input barrier");
        }
        for task in &self.tasks {
            assert_eq!(fs::read(task.dir.join(format!("{}.bytes", task.pid))).unwrap(), task.expected, "unexpected input in {}", task.dir.display());
        }
        fs::write(self.temp.0.join("stop_all"), b"").unwrap();
        self.outer.wait_for_exit();
    }
}

#[test]
fn menu_enter_keeps_the_current_task() {
    let mut h = Harness::new();
    h.probe(b"", 1, b"", "second task is default");
    h.probe(b"\x1c\r", 1, b"", "menu Enter keeps default task");
    h.probe(b"\x1cz", 2, b"", "menu selects third task");
    h.probe(b"\x1c\r", 2, b"", "reopened menu selects third task");
    h.probe(b"\x1cx", 0, b"", "menu selects first task");
    h.probe(b"\x1c\r", 0, b"", "reopened menu selects first task");
    h.finish();
}

#[test]
fn direct_shortcuts_and_unreserved_chords() {
    let mut h = Harness::new();
    h.probe(b"", 1, b"", "second task is default");
    h.probe(b"\x1b\x18", 0, b"", "ESC Ctrl-X selects first task");
    h.probe(b"\x1c\r", 0, b"", "menu follows direct switch");
    h.probe(b"\x1b[122;7u", 2, b"", "CSI-u Ctrl-Alt-Z selects third task");
    h.probe(b"\x1b\x1a", 2, b"", "direct shortcut for current task is consumed");
    h.probe(b"\x1b[120;7:3u", 2, b"", "shortcut release neither switches nor leaks to the child");
    h.probe(b"\x1b\x17", 2, b"\x1b\x17", "unreserved ESC Ctrl-W is forwarded");
    h.probe(b"\x1b[119;7u", 2, b"\x1b\x17", "unreserved CSI-u Ctrl-Alt-W is forwarded");
    h.probe(b"\x1b\x1c", 2, b"\x1b\x1c", "unreserved Ctrl-Alt-backslash is forwarded");
    h.probe(b"\x1b\t", 2, b"\x1b\t", "Alt-Tab input preserves its modifier");
    h.probe(b"\x1b\r", 2, b"\x1b\r", "Alt-Enter input preserves its modifier");
    h.probe(b"\x1b\x7f", 2, b"\x1b\x7f", "Alt-Backspace input preserves its modifier");
    h.probe(b"\x1bx", 2, b"\x1bx", "Alt-X without Ctrl is forwarded");
    h.probe(b"\x18", 2, b"\x18", "Ctrl-X without Alt is forwarded");
    h.probe(b"\x1b[121;7u", 1, b"", "CSI-u Ctrl-Alt-Y selects second task");
    h.probe(b"\x1c\r", 1, b"", "menu follows another direct switch");
    h.probe(b"\x1c\x1b\x18", 0, b"", "direct shortcut also works with the menu open");
    h.finish();
}

#[test]
fn page_shortcuts_cycle_and_wrap() {
    let mut h = Harness::new();
    h.probe(b"", 1, b"", "second task is default");
    h.probe(b"\x1b[6;7~", 2, b"", "next selects third task");
    h.probe(b"\x1b[6;7~", 0, b"", "next wraps to first task");
    h.probe(b"\x1b[5;7~", 2, b"", "previous wraps to third task");
    h.probe(b"\x1b[5;7~", 1, b"", "previous selects second task");
    h.probe(b"\x1b[5;7~", 0, b"", "previous selects first task");
    h.probe(b"\x1c\r", 0, b"", "menu follows cycling");
    h.probe(b"\x1c\x1b[6;7~", 1, b"", "next also works with the menu open");
    h.finish();
}

#[test]
fn shortcuts_relaunch_closed_tasks() {
    let mut h = Harness::new();
    h.probe(b"", 1, b"", "second task is default");
    h.stop_task(2);
    h.relaunch(b"\x1b[6;7~", 2);
    h.stop_task(0);
    h.relaunch(b"\x1b\x18", 0);
    h.probe(b"\x1c\r", 0, b"", "menu follows relaunched task");
    h.finish();
}

// The test executable is also the task program, only when spawned by deskitty.
#[test]
fn pty_helper() {
    let Some(root) = std::env::var_os(HELPER_DIR) else { return };
    let root = PathBuf::from(root);
    let dir = std::env::current_dir().unwrap();
    let parent = unsafe { libc::getppid() };
    assert_ne!(parent, 1, "deskitty exited before helper startup");
    assert_eq!(unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) }, 0, "prctl: {}", io::Error::last_os_error());
    assert_eq!(unsafe { libc::getppid() }, parent, "deskitty exited during helper startup");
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
    let read_byte = || -> Option<u8> {
        let mut byte = 0;
        let n = unsafe { libc::read(fd, (&mut byte as *mut u8).cast(), 1) };
        if n == 1 {
            Some(byte)
        } else if n == 0 {
            panic!("helper PTY closed");
        } else {
            let error = io::Error::last_os_error();
            assert!(error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::Interrupted, "helper read: {error}");
            None
        }
    };

    // A DSR response proves deskitty has started polling this child's PTY.
    io::stdout().write_all(b"\x1b[6n").unwrap();
    io::stdout().flush().unwrap();
    let mut response = Vec::new();
    while !response.ends_with(b"R") {
        check();
        if let Some(byte) = read_byte() {
            response.push(byte);
            assert!(response.len() <= 64, "unexpected cursor response: {response:?}");
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(response.starts_with(b"\x1b["), "unexpected cursor response: {response:?}");
    let pid = std::process::id();
    let mut log = File::create(dir.join(format!("{pid}.bytes"))).unwrap();
    fs::write(dir.join("ready"), pid.to_string()).unwrap();
    let mut acks = 0;
    loop {
        check();
        if root.join("stop_all").is_file() {
            return;
        }
        if dir.join("stop").is_file() {
            fs::remove_file(dir.join("stop")).unwrap();
            return;
        }
        match read_byte() {
            Some(SENTINEL) => {
                acks += 1;
                fs::write(dir.join(format!("{pid}.progress")), acks.to_string()).unwrap();
            }
            Some(byte) => log.write_all(&[byte]).unwrap(),
            None => thread::sleep(Duration::from_millis(5)),
        }
    }
}
