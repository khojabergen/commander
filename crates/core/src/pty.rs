//! Local terminal sessions: a shell on a pseudo terminal of this computer, started in a folder.
//!
//! A [`Shell`] reports through the same [`Event`]s as an SSH session, so its owner relays both
//! alike. A pty is read and written by blocking calls, so each shell runs on threads of its own:
//! one waits for the shell to exit, one reads its output, and one writes the input and, once the
//! shell is gone, closes the pty, which is what ends the output on Windows.

use crate::ssh::Event;
use crate::{Error, Result};
use portable_pty::{ChildKiller, CommandBuilder, PtyPair, PtySize, native_pty_system};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use tokio::sync::mpsc;

const EXITED: &str = "Process exited";
const READ_BUFFER: usize = 16 * 1024;

enum Input {
    Data(Vec<u8>),
    Resize(u32, u32),
    /// The shell ended, for this reason.
    Exited(String),
}

/// A running local shell. Dropping it kills the shell.
pub struct Shell {
    input: mpsc::UnboundedSender<Input>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// Cleared once the shell has exited, as its process id may then belong to another process.
    running: Arc<AtomicBool>,
}

impl Shell {
    /// Starts the shell in `folder` on a pty of `cols` by `rows` and types `command` followed by
    /// Enter when it is not empty, so the shell stays once the command ends. Events arrive on the
    /// returned receiver: [`Event::Connected`], the output, then [`Event::Closed`] once the shell
    /// has exited and all its output was passed on.
    pub fn start(
        folder: &str,
        command: &str,
        cols: u32,
        rows: u32,
    ) -> Result<(Self, mpsc::Receiver<Event>)> {
        if !Path::new(folder).is_dir() {
            return Err(Error::Invalid("this folder no longer exists"));
        }
        let PtyPair { master, slave } = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(io::Error::other)?;
        let mut reader = master.try_clone_reader().map_err(io::Error::other)?;
        let mut writer = master.take_writer().map_err(io::Error::other)?;
        let mut shell = shell();
        shell.cwd(folder);
        let mut child = slave.spawn_command(shell).map_err(io::Error::other)?;
        // On Unix the output ends only once every copy of the slave is closed, ours included.
        drop(slave);
        let killer = child.clone_killer();

        let (input, mut queue) = mpsc::unbounded_channel();
        let (events, events_rx) = mpsc::channel(256);
        let exited = input.clone();
        let running = Arc::new(AtomicBool::new(true));
        let waiting = Arc::clone(&running);
        thread::spawn(move || {
            let reason = match child.wait() {
                Ok(status) if !status.success() => {
                    format!("{EXITED} with code {}", status.exit_code())
                }
                _ => EXITED.into(),
            };
            waiting.store(false, Ordering::Relaxed);
            let _ = exited.send(Input::Exited(reason));
        });
        thread::spawn(move || {
            let _ = events.blocking_send(Event::Connected);
            let output = events.clone();
            // Drains the output even with nobody listening, as closing a full pty can block.
            let reading = thread::spawn(move || {
                let mut buf = vec![0; READ_BUFFER];
                while let Ok(read @ 1..) = reader.read(&mut buf) {
                    let _ = output.blocking_send(Event::Data(buf[..read].to_vec()));
                }
            });
            let reason = loop {
                match queue.blocking_recv() {
                    Some(Input::Data(data)) => {
                        let _ = writer.write_all(&data).and_then(|()| writer.flush());
                    }
                    Some(Input::Resize(cols, rows)) => {
                        let _ = master.resize(size(cols, rows));
                    }
                    Some(Input::Exited(reason)) => break reason,
                    None => break EXITED.into(),
                }
            };
            drop((writer, master));
            let _ = reading.join();
            let _ = events.blocking_send(Event::Closed(reason));
        });
        if !command.is_empty() {
            let _ = input.send(Input::Data(format!("{command}\r").into_bytes()));
        }
        Ok((
            Self {
                input,
                killer,
                running,
            },
            events_rx,
        ))
    }

    /// Sends keyboard input to the shell.
    pub fn write(&self, data: Vec<u8>) {
        let _ = self.input.send(Input::Data(data));
    }

    /// Changes the terminal size.
    pub fn resize(&self, cols: u32, rows: u32) {
        let _ = self.input.send(Input::Resize(cols, rows));
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        if self.running.load(Ordering::Relaxed) {
            let _ = self.killer.kill();
        }
    }
}

fn size(cols: u32, rows: u32) -> PtySize {
    let cells = |n: u32| u16::try_from(n).unwrap_or(u16::MAX);
    PtySize {
        cols: cells(cols),
        rows: cells(rows),
        ..PtySize::default()
    }
}

/// PowerShell 7 when it is on `PATH`, else Windows PowerShell.
#[cfg(windows)]
fn shell() -> CommandBuilder {
    let pwsh = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("pwsh.exe").is_file()));
    CommandBuilder::new(if pwsh { "pwsh.exe" } else { "powershell.exe" })
}

/// The user's login shell: `$SHELL`, else the one in the user database, else `/bin/sh`. An app
/// started from the Dock has no locale, so the shell gets a UTF-8 one unless one is set.
#[cfg(not(windows))]
fn shell() -> CommandBuilder {
    let mut shell = CommandBuilder::new_default_prog();
    shell.env("TERM", "xterm-256color");
    if ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
    {
        shell.env("LANG", "en_US.UTF-8");
    }
    shell
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn types_the_start_command_and_closes_when_the_shell_exits() {
        let folder = tempfile::tempdir().unwrap();
        let print = match cfg!(windows) {
            true => r#"echo "pty-$(40 + 2)""#,
            false => r"printf 'pty-%s\n' 42",
        };
        let (shell, mut events) =
            Shell::start(folder.path().to_str().unwrap(), print, 80, 24).unwrap();

        let mut output = Vec::new();
        let mut marked = false;
        let reason = loop {
            let event = tokio::time::timeout(Duration::from_secs(30), events.recv())
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "the shell went quiet: {:?}",
                        String::from_utf8_lossy(&output)
                    )
                });
            match event.expect("the events ended without Closed") {
                Event::Data(data) => {
                    // ConPTY asks where the cursor is and waits for the terminal's answer.
                    if data.windows(4).any(|seq| seq == b"\x1b[6n") {
                        shell.write(b"\x1b[1;1R".to_vec());
                    }
                    output.extend_from_slice(&data);
                    if !marked && String::from_utf8_lossy(&output).contains("pty-42") {
                        marked = true;
                        shell.write(b"exit\r".to_vec());
                    }
                }
                Event::Closed(reason) => break reason,
                _ => {}
            }
        };
        assert!(marked, "the start command ran");
        assert_eq!(reason, EXITED);
        assert!(events.recv().await.is_none(), "Closed is the last event");
    }
}
