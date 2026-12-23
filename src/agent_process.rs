//! One explicit request per process: prompt on stdin, answer on stdout.

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Deserialize;
use std::{
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const OUTPUT_LIMIT: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub command: Vec<String>,
    pub timeout: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            command: [
                "omp",
                "-p",
                "--no-tools",
                "--no-session",
                "--no-context-files",
                "--no-rules",
                "--no-skills",
                "--no-extensions",
                "--no-title",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            timeout: 120,
        }
    }
}

impl Config {
    /// The always-visible footer must not expose scripts or credentials.
    pub fn label(&self) -> String {
        let program = Path::new(&self.command[0])
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.command[0]);
        let args = &self.command[1..];
        let has = |flag| args.iter().any(|arg| arg == flag);
        let mode = match program {
            "omp" if has("-p") || has("--print") => " -p",
            "codex" if args.first().is_some_and(|arg| arg == "exec") => " exec",
            _ => "",
        };
        let mut label = format!("{program}{mode}");
        if matches!(program, "omp" | "codex" | "claude") {
            let model = args
                .iter()
                .enumerate()
                .find_map(|(i, arg)| match arg.as_str() {
                    "--model" => args.get(i + 1).map(String::as_str),
                    "-m" if program == "codex" => args.get(i + 1).map(String::as_str),
                    _ => arg.strip_prefix("--model="),
                });
            label.push_str(" · model: ");
            label.push_str(model.unwrap_or("CLI default"));
        }
        label.retain(|c| !c.is_control());
        label
    }

    pub fn info(&self) -> String {
        let mut info = self.label();
        if self.command.iter().any(|arg| arg == "--no-tools") {
            info.push_str(" · no tools");
        }
        if self.command.iter().any(|arg| arg == "--no-session") {
            info.push_str(" · no session");
        }
        format!("{info} · timeout: {}s", self.timeout)
    }

    /// A display-only snapshot for an explicit `:agent status`, never the stdin prompt.
    fn command_line(&self) -> String {
        let mut line = String::new();
        let mut hide_next = false;
        for arg in &self.command {
            if !line.is_empty() {
                line.push(' ');
            }
            if hide_next {
                line.push_str("[redacted]");
                hide_next = false;
                continue;
            }
            let (flag, value) = arg
                .split_once('=')
                .map_or((arg.as_str(), None), |(key, value)| (key, Some(value)));
            if matches!(
                flag,
                "--api-key"
                    | "--token"
                    | "--access-token"
                    | "--auth-token"
                    | "--password"
                    | "--secret"
            ) {
                line.push_str(flag);
                if value.is_some() {
                    line.push_str("=[redacted]");
                } else {
                    hide_next = true;
                }
            } else {
                line.push_str(&crate::comments::shell_quote(arg));
            }
        }
        line
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.command.first().is_some_and(|s| !s.trim().is_empty()),
            "[agent] command must start with an executable"
        );
        ensure!(
            !self.command.iter().any(|arg| arg.contains('\0')),
            "[agent] command cannot contain NUL"
        );
        ensure!(
            self.timeout > 0
                && Instant::now()
                    .checked_add(Duration::from_secs(self.timeout))
                    .is_some(),
            "[agent] timeout must be a positive, representable number of seconds"
        );
        Ok(())
    }
}

pub struct Job {
    pub command_line: String,
    cancel: Sender<()>,
    worker: Option<JoinHandle<Result<String>>>,
}

impl Job {
    pub fn start(config: &Config, cwd: &Path, prompt: String) -> Result<Self> {
        ensure!(config.enabled, "agent disabled; set [agent] enabled = true");
        config.validate()?;
        let mut command = Command::new(&config.command[0]);
        command
            .args(&config.command[1..])
            .current_dir(cwd)
            .env("NO_COLOR", "1")
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let timeout = Duration::from_secs(config.timeout);
        let (cancel, canceled) = mpsc::channel();
        let worker = thread::Builder::new()
            .spawn(move || run(command, &prompt, timeout, canceled))
            .context("start agent worker")?;
        Ok(Self {
            command_line: config.command_line(),
            cancel,
            worker: Some(worker),
        })
    }

    pub fn poll(&mut self) -> Option<Result<String>> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        self.worker.take().map(|worker| {
            worker
                .join()
                .unwrap_or_else(|_| Err(anyhow!("agent worker panicked")))
        })
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = self.cancel.send(());
            // Quit may exit the entire program immediately after this drop.
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
struct Reply {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    write_error: Option<io::Error>,
}

fn run(
    mut command: Command,
    prompt: &str,
    timeout: Duration,
    cancel: Receiver<()>,
) -> Result<String> {
    let mut child = command
        .spawn()
        .map_err(|error| anyhow!("start agent {:?}: {error}", command.get_program()))?;
    let mut reply = Reply::default();
    let status = match transfer(&mut child, prompt.as_bytes(), timeout, &cancel, &mut reply) {
        Ok(status) => status,
        Err(error) => {
            terminate(&mut child);
            return Err(error);
        }
    };
    let answer = terminal_text(reply.stdout);
    if !status.success() || answer.trim().is_empty() {
        let stderr = terminal_text(reply.stderr);
        let reason = if status.success() {
            "agent returned no answer".to_owned()
        } else {
            format!("agent failed ({status})")
        };
        if stderr.trim().is_empty() {
            bail!(reason);
        }
        bail!("{reason}: {}", stderr.trim());
    }
    if let Some(error) = reply.write_error {
        bail!("write agent prompt: {error}");
    }
    Ok(answer)
}

fn terminate(child: &mut Child) {
    // Only the worker waits on this child. Verify ownership without reaping:
    // the leader pins the group ID even if only descendants still hold pipes.
    // In particular, never signal a stale ID after an ECHILD error.
    let mut info = std::mem::MaybeUninit::uninit();
    loop {
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                child.id() as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
            let _ = child.wait();
            return;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return;
        }
    }
}

fn terminal_text(bytes: Vec<u8>) -> String {
    let mut text = String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
    text.retain(|c| matches!(c, '\n' | '\t') || !c.is_control());
    text
}

fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    // These are fresh, exclusively owned parent ends of anonymous pipes.
    if unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn drain(pipe: &mut Option<impl Read>, bytes: &mut Vec<u8>, stream: &str) -> Result<bool> {
    let Some(reader) = pipe else {
        return Ok(false);
    };
    let mut chunk = [0; 8192];
    match reader.read(&mut chunk) {
        Ok(0) => *pipe = None,
        Ok(n) => {
            ensure!(
                bytes.len() + n <= OUTPUT_LIMIT,
                "agent {stream} exceeds 1 MiB"
            );
            bytes.extend_from_slice(&chunk[..n]);
        }
        Err(error) if retry(&error) => return Ok(false),
        Err(error) => bail!("read agent {stream}: {error}"),
    }
    Ok(true)
}

// Give each pipe one nonblocking operation per turn. A full input pipe or a
// continuously writing child must not starve another stream or cancellation.
fn transfer(
    child: &mut Child,
    mut prompt: &[u8],
    timeout: Duration,
    cancel: &Receiver<()>,
    reply: &mut Reply,
) -> Result<ExitStatus> {
    nonblocking(child.stdin.as_ref().unwrap())?;
    nonblocking(child.stdout.as_ref().unwrap())?;
    nonblocking(child.stderr.as_ref().unwrap())?;
    let started = Instant::now();
    let mut delay = Duration::ZERO;
    loop {
        if cancel.recv_timeout(delay) != Err(RecvTimeoutError::Timeout) {
            bail!("agent canceled");
        }
        if started.elapsed() >= timeout {
            bail!("agent timed out after {}s", timeout.as_secs());
        }
        let mut progress = false;
        if let Some(stdin) = &mut child.stdin {
            match stdin.write(prompt) {
                Ok(n) => {
                    prompt = &prompt[n..];
                    progress = true;
                }
                Err(error) if retry(&error) => (),
                // Keep reading: a failing command may explain itself on stderr.
                Err(error) => reply.write_error = Some(error),
            }
            if prompt.is_empty() || reply.write_error.is_some() {
                child.stdin = None;
            }
        }
        progress |= drain(&mut child.stdout, &mut reply.stdout, "stdout")?;
        progress |= drain(&mut child.stderr, &mut reply.stderr, "stderr")?;
        if child.stdin.is_none()
            && child.stdout.is_none()
            && child.stderr.is_none()
            && let Some(status) = child.try_wait()?
        {
            return Ok(status);
        }
        delay = if progress {
            Duration::ZERO
        } else {
            Duration::from_millis(10)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::OpenOptionsExt};

    fn config(argv: &[&str]) -> Config {
        Config {
            enabled: true,
            command: argv.iter().map(|s| s.to_string()).collect(),
            timeout: 3,
        }
    }

    fn finish(mut job: Job) -> Result<String> {
        let started = Instant::now();
        loop {
            if let Some(result) = job.poll() {
                return result;
            }
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn disabled_and_invalid_commands_are_rejected_before_launch() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&["touch", "called"]);
        cfg.enabled = false;
        assert!(Job::start(&cfg, dir.path(), String::new()).is_err());
        assert!(!dir.path().join("called").exists());
        for argv in [vec![], vec!["  "], vec!["cat", "\0"]] {
            assert!(config(&argv).validate().is_err());
        }
        cfg.timeout = 0;
        assert!(cfg.validate().is_err());
        cfg.timeout = u64::MAX;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn argv_is_literal_and_stdin_reaches_eof_in_the_requested_directory() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("prefix"), "reply: ").unwrap();
        let cfg = config(&[
            "sh",
            "-c",
            "cat prefix; printf '%s' \"$1\"; cat",
            "sh",
            "$(echo unexpected) ",
        ]);
        let prompt = "\tпример\r\n\x1banswer\x07\u{85}\n";
        let job = Job::start(&cfg, dir.path(), prompt.into()).unwrap();
        assert_eq!(
            finish(job).unwrap(),
            "reply: $(echo unexpected) \tпример\nanswer\n"
        );
    }

    #[test]
    fn drains_both_streams_even_before_the_command_starts_reading() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config(&[
            "sh",
            "-c",
            "head -c 262144 /dev/zero >&2; head -c 262144 /dev/zero; cat",
        ]);
        let prompt = "data".repeat(65536);
        let job = Job::start(&cfg, dir.path(), prompt.clone()).unwrap();
        assert_eq!(finish(job).unwrap(), prompt);
    }

    #[test]
    fn reports_launch_errors_failure_diagnostics_empty_and_oversized_answers() {
        let dir = tempfile::tempdir().unwrap();
        for (argv, reason) in [
            (vec!["./missing"], "./missing"),
            (
                vec!["sh", "-c", "printf 'bad\\033input' >&2; exit 7"],
                "badinput",
            ),
            (vec!["printf", "  \n"], "no answer"),
            (vec!["yes", "x"], "exceeds"),
        ] {
            let job = Job::start(&config(&argv), dir.path(), String::new()).unwrap();
            let error = finish(job).unwrap_err().to_string();
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn timeout_interrupts_a_blocked_prompt_and_reaps_the_process() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&["sh", "-c", "echo $$ > pid; exec sleep 10"]);
        cfg.timeout = 1;
        let job = Job::start(&cfg, dir.path(), "x".repeat(1024 * 1024)).unwrap();
        assert!(finish(job).unwrap_err().to_string().contains("timed out"));
        let pid = fs::read_to_string(dir.path().join("pid")).unwrap();
        let pid = pid.trim().parse().unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    }

    #[test]
    fn drop_kills_descendants_even_after_the_leader_exits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("held");
        assert!(
            Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        let mut fifo = fs::File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .unwrap();
        let cfg = config(&["sh", "-c", "(printf x >&3; exec sleep 10) 3>held & exit 0"]);
        let job = Job::start(&cfg, dir.path(), String::new()).unwrap();
        let started = Instant::now();
        let mut byte = [0];
        let mut await_read = |expected| {
            while !matches!(fifo.read(&mut byte), Ok(n) if n == expected) {
                assert!(started.elapsed() < Duration::from_secs(2));
                thread::sleep(Duration::from_millis(5));
            }
        };
        await_read(1);
        drop(job);
        await_read(0);
    }
}
