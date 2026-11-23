use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::Path;

/// A pseudo-terminal with an attached child process.
///
/// Reads and writes are non-blocking; unwritten input is queued for retry.
pub struct Pty {
    master: Box<dyn portable_pty::MasterPty + Send>,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    pending_output: PendingOutput,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

#[derive(Default)]
struct PendingOutput {
    bytes: VecDeque<u8>,
}

impl PendingOutput {
    fn write<W: Write + ?Sized>(&mut self, writer: &mut W, data: &[u8]) -> io::Result<()> {
        self.bytes.extend(data);
        self.flush(writer)
    }

    fn flush<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        while !self.bytes.is_empty() {
            let result = writer.write(self.bytes.as_slices().0);
            match result {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "failed to write pending PTY input")),
                Ok(n) => {
                    self.bytes.drain(..n);
                }
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

impl Pty {
    /// Spawn a child process connected to a new PTY of the given size.
    ///
    /// `command[0]` is the program; `command[1..]` are arguments. The child
    /// starts in `cwd`, which must be an existing directory.
    /// The master fd is set to `O_NONBLOCK` so reads never block.
    pub fn spawn(rows: u16, cols: u16, command: &[String], cwd: &Path) -> anyhow::Result<Self> {
        anyhow::ensure!(cwd.is_dir(), "working directory does not exist or is not a directory: {}", cwd.display());

        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;

        let mut cmd = CommandBuilder::new(&command[0]);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "deskitty");
        if command.len() > 1 {
            cmd.args(&command[1..]);
        }

        let child = pair.slave.spawn_command(cmd)?;

        let actual_size = pair.master.get_size()?;
        if actual_size.rows != rows || actual_size.cols != cols {
            pair.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
        }

        let raw_fd = pair.master.as_raw_fd();
        if let Some(fd) = raw_fd {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL, 0) };
            unsafe {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }

        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        Ok(Self { master: pair.master, reader, writer, pending_output: PendingOutput::default(), child })
    }

    /// Non-blocking read from the child process output.
    ///
    /// Returns `None` when no data is available or the child has closed its output.
    pub fn try_read(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        match self.reader.read(buf) {
            Ok(0) => Ok(None),
            Ok(n) => Ok(Some(n)),
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Queue data for the child process stdin and attempt a non-blocking write.
    ///
    /// Returns successfully if any unwritten bytes are queued for a later flush.
    /// Unwritten bytes remain queued on errors too; callers must not resubmit them.
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.pending_output.write(&mut *self.writer, data)
    }

    /// Retry queued input without blocking, retaining any bytes not yet written.
    pub fn flush(&mut self) -> io::Result<()> {
        self.pending_output.flush(&mut *self.writer)
    }

    /// Resize the PTY window, sending `SIGWINCH` to the child.
    pub fn resize(&self, rows: u16, cols: u16) -> anyhow::Result<()> {
        self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
        Ok(())
    }

    /// Non-blocking poll for child process exit.
    ///
    /// Returns `None` if the child is still running.
    pub fn try_wait(&mut self) -> io::Result<Option<portable_pty::ExitStatus>> {
        self.child.try_wait()
    }

    /// Force-kill the child process.
    #[allow(dead_code)]
    pub fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }

    /// The child process PID, if available.
    pub fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    enum Step {
        Write(usize),
        Error(io::ErrorKind),
    }

    struct ScriptedWriter {
        steps: VecDeque<Step>,
        written: Vec<u8>,
    }

    impl ScriptedWriter {
        fn new(steps: impl IntoIterator<Item = Step>) -> Self {
            Self { steps: steps.into_iter().collect(), written: Vec::new() }
        }
    }

    impl Write for ScriptedWriter {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            match self.steps.pop_front().expect("unexpected write") {
                Step::Write(limit) => {
                    let n = data.len().min(limit);
                    self.written.extend_from_slice(&data[..n]);
                    Ok(n)
                }
                Step::Error(kind) => Err(io::Error::from(kind)),
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("unexpected writer flush")
        }
    }

    #[test]
    fn partial_writes_and_later_input_remain_ordered() {
        let mut pending = PendingOutput::default();
        let mut writer = ScriptedWriter::new([
            Step::Write(3),
            Step::Error(io::ErrorKind::WouldBlock),
            Step::Error(io::ErrorKind::WouldBlock),
            Step::Write(2),
            Step::Write(usize::MAX),
            Step::Write(usize::MAX),
        ]);

        pending.write(&mut writer, b"paste").unwrap();
        pending.write(&mut writer, b"key").unwrap();
        assert_eq!(writer.written, b"pas");
        assert_eq!(pending.bytes.iter().copied().collect::<Vec<_>>(), b"tekey");

        pending.flush(&mut writer).unwrap();
        assert_eq!(writer.written, b"pastekey");
        assert!(pending.bytes.is_empty());
    }

    #[test]
    fn interrupted_writes_retry_without_losing_bytes() {
        let mut pending = PendingOutput::default();
        let mut writer = ScriptedWriter::new([
            Step::Error(io::ErrorKind::Interrupted),
            Step::Write(2),
            Step::Error(io::ErrorKind::Interrupted),
            Step::Error(io::ErrorKind::WouldBlock),
            Step::Write(usize::MAX),
        ]);

        pending.write(&mut writer, b"hello").unwrap();
        assert_eq!(writer.written, b"he");
        assert_eq!(pending.bytes.iter().copied().collect::<Vec<_>>(), b"llo");
        pending.flush(&mut writer).unwrap();
        assert_eq!(writer.written, b"hello");
        assert!(pending.bytes.is_empty());
    }

    #[test]
    fn flush_handles_wrapped_queue() {
        let mut pending = PendingOutput { bytes: VecDeque::with_capacity(8) };
        let capacity = pending.bytes.capacity();
        let first = vec![b'a'; capacity];
        let second = vec![b'b'; capacity - 2];
        let mut writer = ScriptedWriter::new([
            Step::Write(capacity - 2),
            Step::Error(io::ErrorKind::WouldBlock),
            Step::Error(io::ErrorKind::WouldBlock),
            Step::Write(usize::MAX),
            Step::Write(usize::MAX),
        ]);

        pending.write(&mut writer, &first).unwrap();
        pending.write(&mut writer, &second).unwrap();
        assert!(!pending.bytes.as_slices().1.is_empty());
        pending.flush(&mut writer).unwrap();
        assert_eq!(writer.written, [first, second].concat());
        assert!(pending.bytes.is_empty());
    }

    #[test]
    fn zero_write_is_an_error_and_keeps_remaining_bytes() {
        let mut pending = PendingOutput::default();
        let mut writer = ScriptedWriter::new([Step::Write(2), Step::Write(0), Step::Write(usize::MAX)]);

        assert_eq!(pending.write(&mut writer, b"hello").unwrap_err().kind(), io::ErrorKind::WriteZero);
        assert_eq!(pending.bytes.iter().copied().collect::<Vec<_>>(), b"llo");
        pending.flush(&mut writer).unwrap();
        assert_eq!(writer.written, b"hello");
        assert!(pending.bytes.is_empty());
    }

    #[test]
    fn genuine_error_is_propagated_and_keeps_remaining_bytes() {
        let mut pending = PendingOutput::default();
        let mut writer = ScriptedWriter::new([Step::Write(1), Step::Error(io::ErrorKind::BrokenPipe), Step::Write(usize::MAX)]);

        assert_eq!(pending.write(&mut writer, b"hello").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(pending.bytes.iter().copied().collect::<Vec<_>>(), b"ello");
        pending.flush(&mut writer).unwrap();
        assert_eq!(writer.written, b"hello");
        assert!(pending.bytes.is_empty());
    }

    #[test]
    fn empty_queue_does_not_call_writer() {
        let mut pending = PendingOutput::default();
        let mut writer = ScriptedWriter::new([]);
        pending.write(&mut writer, b"").unwrap();
        pending.flush(&mut writer).unwrap();
    }
}
