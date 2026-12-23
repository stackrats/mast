//! Safe subprocess execution (plan §4): argv arrays only (no shell strings),
//! explicit environment overlay, timeouts, bounded captured output, and — for
//! lifecycle operations — process-group spawn with streamed output and
//! cancellation (SIGTERM to the group, SIGKILL after a grace period).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::observer::{
    CommandFinish, CommandStart, TAIL_LINES, clip, finish_all, start_all, tail_of,
};

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("failed to spawn {argv0}: {source}")]
    Spawn {
        argv0: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{argv0} timed out after {seconds}s")]
    Timeout { argv0: String, seconds: u64 },
    /// Distinct from [`Self::Timeout`] on purpose: "still running after an
    /// hour" and "has said nothing for ten minutes" are different diagnoses,
    /// and only the second one means the command is actually stuck.
    #[error("{argv0} produced no output for {seconds}s")]
    Stalled { argv0: String, seconds: u64 },
    #[error("i/o error running {argv0}: {source}")]
    Io {
        argv0: String,
        #[source]
        source: std::io::Error,
    },
}

/// The argv0 actually handed to the OS. `Command::new("docker")` resolves
/// through `PATH` — which a packaged GUI app does not inherit from the user's
/// shell. A Finder/Dock launch carries launchd's bare
/// `/usr/bin:/bin:/usr/sbin:/sbin` (no `/usr/local/bin`, where Docker Desktop
/// links its CLI), and a Windows session started before Docker Desktop's
/// install misses its `PATH` edit. So a bare `docker` that `PATH` cannot see
/// is re-pointed at the first well-known install location that exists.
/// Probed on every spawn (a few stats, dwarfed by the spawn itself): install
/// Docker while Mast runs and the connect retry loop finds it, no restart.
fn effective_argv0(argv0: &str) -> String {
    #[cfg(windows)]
    if let Some(script) = batch_script_in_path(argv0) {
        return script;
    }
    if argv0 != "docker" || found_in_path(argv0) {
        return argv0.to_string();
    }
    docker_fallbacks()
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| argv0.to_string())
}

/// The batch script a bare name stands for on Windows. npm, pnpm, yarn and
/// composer are installed there as `npm.cmd` or `composer.bat`, which a
/// terminal finds through `PATHEXT`; spawning a process by name tries `.exe`
/// alone and reports the tool as missing. Only the extension is added, so the
/// script is still looked up in the `PATH` the child is given.
#[cfg(windows)]
fn batch_script_in_path(binary: &str) -> Option<String> {
    if binary.contains(['/', '\\', '.']) || found_in_path(binary) {
        return None;
    }
    let paths = std::env::var_os("PATH")?;
    ["cmd", "bat"].iter().map(|ext| format!("{binary}.{ext}")).find(|script| {
        std::env::split_paths(&paths)
            .any(|dir| !dir.as_os_str().is_empty() && dir.join(script).is_file())
    })
}

fn found_in_path(binary: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&paths).any(|dir| {
        if dir.as_os_str().is_empty() {
            return false;
        }
        let candidate = dir.join(binary);
        if cfg!(windows) { candidate.with_extension("exe").is_file() } else { candidate.is_file() }
    })
}

/// Everywhere a docker CLI lands that launchd's `PATH` cannot see: Docker
/// Desktop's `/usr/local/bin` symlink (and the bundle's own copy, which
/// survives a broken symlink), Homebrew/MacPorts for colima and friends, and
/// the per-user bins OrbStack and Rancher Desktop create.
#[cfg(target_os = "macos")]
fn docker_fallbacks() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = [
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/opt/local/bin",
        "/Applications/Docker.app/Contents/Resources/bin",
    ]
    .iter()
    .map(|dir| Path::new(dir).join("docker"))
    .collect();
    if let Some(home) = std::env::var_os("HOME") {
        let home = Path::new(&home);
        candidates.push(home.join(".orbstack/bin/docker"));
        candidates.push(home.join(".rd/bin/docker"));
    }
    candidates
}

/// Docker Desktop's machine-wide CLI directory — reachable even when this
/// login session predates the install's `PATH` edit.
#[cfg(windows)]
fn docker_fallbacks() -> Vec<PathBuf> {
    let program_files = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    vec![program_files.join(r"Docker\Docker\resources\bin\docker.exe")]
}

/// A Linux desktop session inherits a sane `PATH`; these cover the package
/// locations anyway so the AppImage behaves no worse than the terminal.
#[cfg(all(unix, not(target_os = "macos")))]
fn docker_fallbacks() -> Vec<PathBuf> {
    ["/usr/bin", "/usr/local/bin", "/snap/bin"]
        .iter()
        .map(|dir| Path::new(dir).join("docker"))
        .collect()
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status == 0
    }
}

/// Run `argv` with the inherited environment plus `env_overlay`, capturing
/// stdout/stderr up to `max_bytes` each. Never interprets a shell string.
pub async fn run_command(
    argv: &[String],
    cwd: Option<&Path>,
    env_overlay: &[(String, String)],
    timeout: Duration,
    max_bytes: usize,
) -> Result<CommandOutput, CommandError> {
    let watchers =
        start_all(&CommandStart { argv, cwd, env_overlay, streaming: false, detached: false });
    let result = run_command_inner(argv, cwd, env_overlay, timeout, max_bytes).await;
    match &result {
        Ok(out) => {
            finish_all(watchers, CommandFinish::Exited(out.status), &tail_of(&combined(out)))
        }
        Err(e) => finish_all(watchers, CommandFinish::Failed(e.to_string()), &[]),
    }
    result
}

/// stdout then stderr, blank streams skipped — what the user would have seen
/// in a terminal, near enough for a history tail.
fn combined(out: &CommandOutput) -> String {
    let mut text = String::new();
    for part in [out.stdout.as_str(), out.stderr.as_str()] {
        if part.trim().is_empty() {
            continue;
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(part);
    }
    text
}

async fn run_command_inner(
    argv: &[String],
    cwd: Option<&Path>,
    env_overlay: &[(String, String)],
    timeout: Duration,
    max_bytes: usize,
) -> Result<CommandOutput, CommandError> {
    let argv0 = effective_argv0(argv.first().map(String::as_str).unwrap_or_default());
    let mut cmd = tokio::process::Command::new(&argv0);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // A GUI-subsystem parent on Windows gets a fresh console window for
    // every console-subsystem child — one flash per docker/git call.
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in env_overlay {
        cmd.env(k, v);
    }

    let child = cmd.spawn().map_err(|source| CommandError::Spawn { argv0: argv0.clone(), source })?;
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| CommandError::Timeout { argv0: argv0.clone(), seconds: timeout.as_secs() })?
        .map_err(|source| CommandError::Io { argv0: argv0.clone(), source })?;

    let truncated = output.stdout.len() > max_bytes || output.stderr.len() > max_bytes;
    let clip = |bytes: &[u8]| String::from_utf8_lossy(&bytes[..bytes.len().min(max_bytes)]).into_owned();
    Ok(CommandOutput {
        status: output.status.code().unwrap_or(-1),
        stdout: clip(&output.stdout),
        stderr: clip(&output.stderr),
        truncated,
    })
}

/// Launch an external application (terminal, editor, file manager) detached:
/// own process group, no captured output, outlives Mast. Argv-only.
/// `console` keeps the Windows console window — wanted exactly once, for
/// launching a terminal; every other launch (explorer, `code.cmd` through
/// cmd.exe) would otherwise flash one.
pub fn spawn_detached(argv: &[String], cwd: Option<&Path>, console: bool) -> Result<(), CommandError> {
    let watchers = start_all(&CommandStart {
        argv,
        cwd,
        env_overlay: &[],
        streaming: false,
        detached: true,
    });
    let result = spawn_detached_inner(argv, cwd, console);
    match &result {
        Ok(()) => finish_all(watchers, CommandFinish::Detached, &[]),
        Err(e) => finish_all(watchers, CommandFinish::Failed(e.to_string()), &[]),
    }
    result
}

fn spawn_detached_inner(argv: &[String], cwd: Option<&Path>, console: bool) -> Result<(), CommandError> {
    let argv0 = argv.first().cloned().unwrap_or_default();
    let mut cmd = std::process::Command::new(&argv0);
    cmd.args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        let _ = console;
    }
    #[cfg(windows)]
    if !console {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.spawn().map(|_| ()).map_err(|source| CommandError::Spawn { argv0, source })
}

// ---------- streaming lifecycle commands ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOutcome {
    Exited(i32),
    Cancelled,
}

/// One line of live subprocess output; `stderr` distinguishes the stream.
#[derive(Debug, Clone)]
pub struct OutputLine {
    pub line: String,
    pub stderr: bool,
}

/// No console window for captured-output children (docker, git, compose):
/// a GUI-subsystem parent otherwise flashes one per spawn.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(unix)]
const SIG_TERM: i32 = libc::SIGTERM;
#[cfg(unix)]
const SIG_KILL: i32 = libc::SIGKILL;

#[cfg(unix)]
fn kill_group(pid: i32, signal: i32) {
    // Negative pid targets the whole process group (compose spawns children).
    unsafe {
        libc::kill(-pid, signal);
    }
}

/// Keep the child owned by the caller throughout shutdown: a detached waiter
/// would prevent kill_on_drop from terminating it when a deadline expires.
async fn wait_for_killed_child(child: &mut tokio::process::Child) -> std::io::Result<()> {
    tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "process did not exit after termination",
            )
        })?
        .map(|_| ())
}

/// Whether any process is still in the group — `kill` with signal 0 checks
/// without signalling.
#[cfg(unix)]
fn group_alive(pid: i32) -> bool {
    unsafe { libc::kill(-pid, 0) == 0 }
}

#[cfg(unix)]
async fn terminate_streaming_child(
    child: &mut tokio::process::Child,
    pid: u32,
    grace: Option<Duration>,
) -> std::io::Result<()> {
    if let Some(grace) = grace {
        let deadline = tokio::time::Instant::now() + grace;
        kill_group(pid as i32, SIG_TERM);
        if let Ok(status) = tokio::time::timeout(grace, child.wait()).await {
            status?;
            // The direct child is gone; whatever else it started in the group
            // gets the rest of the grace to follow, then SIGKILL. A descendant
            // that outlives the TERM — one that ignores it, or one caught
            // mid-fork when it arrived — keeps the output pipes open, and a
            // stop would otherwise wait on it for as long as it runs.
            while group_alive(pid as i32) && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if group_alive(pid as i32) {
                kill_group(pid as i32, SIG_KILL);
            }
            return Ok(());
        }
    }
    kill_group(pid as i32, SIG_KILL);
    wait_for_killed_child(child).await
}

#[cfg(windows)]
fn windows_system_binary(relative: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join(relative)
}

#[cfg(windows)]
async fn terminate_streaming_child(
    child: &mut tokio::process::Child,
    pid: u32,
    _grace: Option<Duration>,
) -> std::io::Result<()> {
    // Windows has no SIGTERM equivalent for CREATE_NO_WINDOW children. Kill
    // the owned process tree before closing its handle; this also stops shell
    // grandchildren that would survive Child::kill alone.
    let mut taskkill = tokio::process::Command::new(windows_system_binary("taskkill.exe"));
    taskkill
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(5), taskkill.status()).await;
    match result {
        Ok(Ok(status)) if status.success() => wait_for_killed_child(child).await,
        _ => {
            // A natural exit racing cancellation is already complete. Otherwise
            // still stop the direct child, but report that descendant cleanup
            // could not be confirmed so callers cannot mistake it for success.
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            child.start_kill()?;
            wait_for_killed_child(child).await?;
            Err(std::io::Error::other(
                "failed to terminate the command's Windows process tree",
            ))
        }
    }
}

/// How long a streamed command is allowed to take. A wall clock alone cannot
/// answer the question that matters — a cold image build legitimately runs for
/// half an hour, and any number large enough to let it finish is far too large
/// to notice a command that wedged in the first minute. Streamed output is the
/// progress signal both readings need: `idle` kills silence, `overall` is the
/// backstop for something that chatters forever without converging.
#[derive(Debug, Clone, Copy)]
pub struct StreamBudget {
    /// Killed once it has produced no output for this long. `None` for
    /// processes that are *supposed* to sit quiet — a dev server between
    /// requests is healthy, not stuck.
    pub idle: Option<Duration>,
    /// Killed at this age however well it is progressing.
    pub overall: Duration,
}

impl StreamBudget {
    /// A command expected to finish, which narrates while it works: output
    /// keeps it alive, silence for `idle` ends it, `overall` bounds the lot.
    pub fn progressing(idle: Duration, overall: Duration) -> Self {
        Self { idle: Some(idle), overall }
    }

    /// A process expected to run until something stops it, and to be silent
    /// for long stretches meanwhile.
    pub fn long_running(overall: Duration) -> Self {
        Self { idle: None, overall }
    }
}

/// A bare duration is the old behavior — a wall clock and no interest in
/// whether the command is making progress. Kept so call sites that have no
/// opinion yet read as plainly as they did before.
impl From<Duration> for StreamBudget {
    fn from(overall: Duration) -> Self {
        Self::long_running(overall)
    }
}

/// Run `argv` in its own process group, streaming stdout/stderr lines into
/// `lines`. Cancellation SIGTERMs the group, escalating to SIGKILL after
/// `grace`. Windows terminates the owned process tree with taskkill. Lines
/// longer than 8 KiB are truncated.
pub async fn run_streaming(
    argv: &[String],
    cwd: Option<&Path>,
    env_overlay: &[(String, String)],
    lines: mpsc::Sender<OutputLine>,
    cancel: CancellationToken,
    budget: impl Into<StreamBudget>,
    grace: Duration,
) -> Result<CommandOutcome, CommandError> {
    let budget = budget.into();
    let watchers =
        start_all(&CommandStart { argv, cwd, env_overlay, streaming: true, detached: false });
    // Only collected when someone is listening; a long-running dev server
    // must not accumulate its whole output here.
    let tail: Option<Tail> =
        (!watchers.is_empty()).then(|| Arc::new(Mutex::new(VecDeque::new())));
    let result =
        run_streaming_inner(argv, cwd, env_overlay, lines, cancel, budget, grace, tail.clone())
            .await;
    if !watchers.is_empty() {
        let tail: Vec<String> =
            tail.map(|t| t.lock().unwrap().iter().cloned().collect()).unwrap_or_default();
        let finish = match &result {
            Ok(CommandOutcome::Exited(code)) => CommandFinish::Exited(*code),
            Ok(CommandOutcome::Cancelled) => CommandFinish::Cancelled,
            Err(e) => CommandFinish::Failed(e.to_string()),
        };
        finish_all(watchers, finish, &tail);
    }
    result
}

/// Bounded ring of recent output lines, shared by both reader tasks.
type Tail = Arc<Mutex<VecDeque<String>>>;

#[allow(clippy::too_many_arguments)]
async fn run_streaming_inner(
    argv: &[String],
    cwd: Option<&Path>,
    env_overlay: &[(String, String)],
    lines: mpsc::Sender<OutputLine>,
    cancel: CancellationToken,
    budget: StreamBudget,
    grace: Duration,
    tail: Option<Tail>,
) -> Result<CommandOutcome, CommandError> {
    const MAX_LINE: usize = 8 * 1024;
    let argv0 = effective_argv0(argv.first().map(String::as_str).unwrap_or_default());
    let mut cmd = tokio::process::Command::new(&argv0);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in env_overlay {
        cmd.env(k, v);
    }

    let mut child =
        cmd.spawn().map_err(|source| CommandError::Spawn { argv0: argv0.clone(), source })?;
    let pid = child.id().expect("newly spawned process has an id");

    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    // Last time either stream said anything. Both readers stamp it and the
    // waiter below reads it, so the idle budget measures the process's own
    // progress rather than the wall clock.
    let spoke = Arc::new(Mutex::new(tokio::time::Instant::now()));
    for (reader, is_stderr) in [(Box::new(stdout) as Box<dyn tokio::io::AsyncRead + Send + Unpin>, false)]
        .into_iter()
        .chain([(Box::new(stderr) as Box<dyn tokio::io::AsyncRead + Send + Unpin>, true)])
    {
        let lines = lines.clone();
        let tail = tail.clone();
        let spoke = spoke.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(reader).lines();
            while let Ok(Some(mut line)) = reader.next_line().await {
                *spoke.lock().unwrap() = tokio::time::Instant::now();
                line.truncate(MAX_LINE);
                if let Some(tail) = &tail {
                    let mut tail = tail.lock().unwrap();
                    tail.push_back(clip(&line));
                    while tail.len() > TAIL_LINES {
                        tail.pop_front();
                    }
                }
                if lines.send(OutputLine { line, stderr: is_stderr }).await.is_err() {
                    break;
                }
            }
        });
    }
    drop(lines);

    let expires = tokio::time::Instant::now() + budget.overall;
    loop {
        // Recomputed every pass: output that arrived while we were parked
        // pushes the idle deadline out, so a command that keeps talking is
        // only ever stopped by `overall`.
        let deadline = match budget.idle {
            Some(idle) => expires.min(*spoke.lock().unwrap() + idle),
            None => expires,
        };
        tokio::select! {
            status = child.wait() => {
                let status = status
                    .map_err(|source| CommandError::Io { argv0: argv0.clone(), source })?;
                return Ok(CommandOutcome::Exited(status.code().unwrap_or(-1)));
            }
            _ = cancel.cancelled() => {
                terminate_streaming_child(&mut child, pid, Some(grace))
                    .await
                    .map_err(|source| CommandError::Io { argv0: argv0.clone(), source })?;
                return Ok(CommandOutcome::Cancelled);
            }
            _ = tokio::time::sleep_until(deadline) => {
                let now = tokio::time::Instant::now();
                if now < expires
                    && let Some(idle) = budget.idle
                    && now < *spoke.lock().unwrap() + idle
                {
                    // It spoke while we were waiting — this deadline is stale.
                    continue;
                }
                terminate_streaming_child(&mut child, pid, None)
                    .await
                    .map_err(|source| CommandError::Io { argv0: argv0.clone(), source })?;
                return Err(if now < expires {
                    CommandError::Stalled {
                        argv0,
                        seconds: budget.idle.unwrap_or_default().as_secs(),
                    }
                } else {
                    CommandError::Timeout { argv0, seconds: budget.overall.as_secs() }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole point of the idle budget: a command that keeps talking runs
    /// past a wall clock that would have killed it. This one talks for twice
    /// its own idle allowance, a tick at a time.
    ///
    /// Both intervals matter, and they pull opposite ways. The run must
    /// outlast `idle` or it proves nothing — but a single gap that overruns
    /// `idle` reads as silence and kills it, and a loaded runner can park the
    /// reader task mid-gap through no fault of the process. So keep the run
    /// well over the allowance and every gap well under it: 100ms a tick
    /// against 1s is 10x of slack. It flaked on macOS at 100ms against 250ms.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn steady_output_outlives_the_idle_allowance() {
        let (tx, mut rx) = mpsc::channel(64);
        let argv: Vec<String> =
            ["bash", "-c", "for i in {1..20}; do echo tick; sleep 0.1; done"]
                .map(String::from)
                .to_vec();
        let outcome = run_streaming(
            &argv,
            None,
            &[],
            tx,
            CancellationToken::new(),
            StreamBudget::progressing(Duration::from_secs(1), Duration::from_secs(30)),
            Duration::from_secs(1),
        )
        .await
        .expect("a command that keeps printing must not be killed");
        assert!(matches!(outcome, CommandOutcome::Exited(0)), "{outcome:?}");
        let mut ticks = 0;
        while rx.recv().await.is_some() {
            ticks += 1;
        }
        assert_eq!(ticks, 20);
    }

    /// And the converse — silence past the allowance is what "stuck" means.
    /// Reported as `Stalled`, not `Timeout`: the command still had most of
    /// its overall budget left, so the clock is not the story.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn silence_past_the_allowance_is_a_stall() {
        let (tx, _rx) = mpsc::channel(64);
        let argv: Vec<String> =
            ["bash", "-c", "echo starting; sleep 30"].map(String::from).to_vec();
        let err = run_streaming(
            &argv,
            None,
            &[],
            tx,
            CancellationToken::new(),
            StreamBudget::progressing(Duration::from_millis(300), Duration::from_secs(30)),
            Duration::from_secs(1),
        )
        .await
        .expect_err("silence past the idle allowance must end the command");
        assert!(matches!(err, CommandError::Stalled { .. }), "{err:?}");
    }

    /// A process with no idle budget is never judged on silence — a dev
    /// server between requests is healthy, and only `overall` may end it.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_quiet_long_running_process_is_only_bound_by_the_backstop() {
        let (tx, _rx) = mpsc::channel(64);
        let argv: Vec<String> = ["bash", "-c", "sleep 30"].map(String::from).to_vec();
        let err = run_streaming(
            &argv,
            None,
            &[],
            tx,
            CancellationToken::new(),
            StreamBudget::long_running(Duration::from_millis(300)),
            Duration::from_secs(1),
        )
        .await
        .expect_err("the backstop still applies");
        assert!(matches!(err, CommandError::Timeout { .. }), "{err:?}");
    }

    /// unix-only: drives `bash` (on Windows runners `bash` is WSL's
    /// launcher) and asserts unix process semantics.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn streaming_captures_both_streams_in_order() {
        let (tx, mut rx) = mpsc::channel(64);
        let argv: Vec<String> =
            ["bash", "-c", "echo one; echo two >&2; echo three"].map(String::from).to_vec();
        let outcome = run_streaming(
            &argv,
            None,
            &[],
            tx,
            CancellationToken::new(),
            Duration::from_secs(10),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(outcome, CommandOutcome::Exited(0));
        let mut stdout_lines = Vec::new();
        let mut stderr_lines = Vec::new();
        while let Some(line) = rx.recv().await {
            if line.stderr {
                stderr_lines.push(line.line);
            } else {
                stdout_lines.push(line.line);
            }
        }
        assert_eq!(stdout_lines, vec!["one", "three"]);
        assert_eq!(stderr_lines, vec!["two"]);
    }

    /// unix-only: drives `bash` (on Windows runners `bash` is WSL's
    /// launcher) and asserts unix process semantics.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn cancellation_kills_the_whole_process_group() {
        let (tx, mut rx) = mpsc::channel(64);
        // Child spawns a grandchild; killing only the direct child would leak
        // the sleeper. `pgleak` marks the grandchild so we can probe for it.
        let argv: Vec<String> =
            ["bash", "-c", "echo ready; sleep 300 & MAST_PGLEAK=1 sleep 300; wait"]
                .map(String::from)
                .to_vec();
        let cancel = CancellationToken::new();
        let handle = {
            let cancel = cancel.clone();
            tokio::spawn(async move {
                run_streaming(
                    &argv,
                    None,
                    &[],
                    tx,
                    cancel,
                    Duration::from_secs(60),
                    Duration::from_secs(2),
                )
                .await
            })
        };
        // Wait until it's actually running.
        let first = rx.recv().await.unwrap();
        assert_eq!(first.line, "ready");
        let started = std::time::Instant::now();
        cancel.cancel();
        let outcome = handle.await.unwrap().unwrap();
        assert_eq!(outcome, CommandOutcome::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(5), "cancel was not prompt");
    }

    /// A descendant can outlive the group's SIGTERM — by ignoring it, as
    /// here, or by being mid-fork when it lands, as a loaded macOS runner
    /// showed — and it holds the output pipes. Once the direct child is gone,
    /// the rest of the group must still be stopped within the grace.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn cancellation_stops_a_descendant_that_outlives_the_term() {
        let (tx, mut rx) = mpsc::channel(64);
        // An ignored signal stays ignored across exec.
        let argv: Vec<String> = ["sh", "-c", "(trap '' TERM; exec sleep 300) & echo $!; wait"]
            .map(String::from)
            .to_vec();
        let cancel = CancellationToken::new();
        let handle = {
            let cancel = cancel.clone();
            tokio::spawn(async move {
                run_streaming(
                    &argv,
                    None,
                    &[],
                    tx,
                    cancel,
                    Duration::from_secs(60),
                    Duration::from_secs(1),
                )
                .await
            })
        };
        let sleeper: i32 = rx.recv().await.unwrap().line.trim().parse().unwrap();
        let started = std::time::Instant::now();
        cancel.cancel();
        assert_eq!(handle.await.unwrap().unwrap(), CommandOutcome::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(5), "cancel was not prompt");
        // Gone, not merely signalled: give init a moment to reap it.
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while unsafe { libc::kill(sleeper, 0) } == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the descendant that ignored SIGTERM outlived the cancel"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// npm is a batch script on Windows, so spawning it by name finds nothing
    /// unless the script's extension is added. Skipped where Node.js is not
    /// installed; CI's Windows runner has it.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_bare_name_runs_the_batch_script_it_stands_for() {
        let Some(script) = batch_script_in_path("npm") else { return };
        assert_eq!(script, "npm.cmd");
        let argv = ["npm", "--version"].map(String::from);
        let out = run_command(&argv, None, &[], Duration::from_secs(60), 64 * 1024).await.unwrap();
        assert!(out.success(), "{out:?}");
        assert!(out.stdout.trim().starts_with(|c: char| c.is_ascii_digit()), "{out:?}");
        // Setup, Vite and saved commands stream instead.
        let (tx, mut rx) = mpsc::channel(64);
        let outcome = run_streaming(
            &argv,
            None,
            &[],
            tx,
            CancellationToken::new(),
            Duration::from_secs(60),
            Duration::from_secs(1),
        )
        .await;
        assert!(matches!(outcome, Ok(CommandOutcome::Exited(0))), "{outcome:?}");
        assert_eq!(rx.recv().await.map(|l| l.line), Some(out.stdout.trim().to_string()));
        // An .exe is left to the ordinary lookup, and so is a missing tool.
        assert_eq!(batch_script_in_path("git"), None);
        assert_eq!(batch_script_in_path("mast-no-such-tool"), None);
    }

    #[cfg(windows)]
    struct WindowsTestTree(Vec<u32>);

    #[cfg(windows)]
    impl Drop for WindowsTestTree {
        fn drop(&mut self) {
            use std::os::windows::process::CommandExt;

            // Also clean up when an assertion fails in the regression itself.
            for pid in &self.0 {
                let _ = std::process::Command::new(windows_system_binary("taskkill.exe"))
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
            }
        }
    }

    #[cfg(windows)]
    async fn assert_windows_tree_shutdown(cancel_running: bool) {
        // Both processes are native Windows processes. Waiting for their IDs
        // proves cancellation reaches a running tree rather than only winning
        // a race before the command has started.
        let script = concat!(
            "$child = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') ",
            "-ArgumentList '-NoLogo','-NoProfile','-NonInteractive','-Command',",
            "'Start-Sleep -Seconds 300' -WindowStyle Hidden -PassThru; ",
            "Write-Output ('MAST_TREE_READY {0} {1}' -f $PID,$child.Id); ",
            "Start-Sleep -Seconds 300"
        );
        let argv = vec![
            windows_system_binary(r"WindowsPowerShell\v1.0\powershell.exe")
                .to_string_lossy()
                .into_owned(),
            "-NoLogo".into(),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
            script.into(),
        ];
        let (tx, mut rx) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let _cancel_on_drop = cancel.clone().drop_guard();
        // The budget starts at spawn, and two cold PowerShell starts on a
        // loaded runner can take longer than the timeout variant's budget —
        // then the kill under test lands before the tree ever reports ready.
        // Give startup room; the shutdown wait below has to outlast the budget.
        let budget = Duration::from_secs(if cancel_running { 60 } else { 30 });
        let handle = {
            let cancel = cancel.clone();
            tokio::spawn(async move {
                run_streaming(
                    &argv,
                    None,
                    &[],
                    tx,
                    cancel,
                    budget,
                    Duration::from_millis(100),
                )
                .await
            })
        };
        let mut processes = tokio::time::timeout(Duration::from_secs(60), async {
            while let Some(line) = rx.recv().await {
                if let Some(ids) = line.line.strip_prefix("MAST_TREE_READY ") {
                    return WindowsTestTree(
                        ids.split_whitespace()
                            .map(|id| id.parse().unwrap())
                            .collect(),
                    );
                }
            }
            panic!("the Windows process tree never became ready");
        })
        .await
        .expect("Windows process startup is bounded");
        assert_eq!(processes.0.len(), 2);
        if cancel_running {
            cancel.cancel();
        }
        let result = tokio::time::timeout(Duration::from_secs(60), handle)
            .await
            .expect("shutdown must finish instead of waiting forever")
            .unwrap();
        if cancel_running {
            assert_eq!(result.unwrap(), CommandOutcome::Cancelled);
        } else {
            assert!(
                matches!(result, Err(CommandError::Timeout { .. })),
                "{result:?}"
            );
        }
        for pid in &processes.0 {
            let pid_field = format!("\"{pid}\"");
            let output = run_command(
                &[
                    windows_system_binary("tasklist.exe")
                        .to_string_lossy()
                        .into_owned(),
                    "/FI".into(),
                    format!("PID eq {pid}"),
                    "/FO".into(),
                    "CSV".into(),
                    "/NH".into(),
                ],
                None,
                &[],
                Duration::from_secs(10),
                16 * 1024,
            )
            .await
            .unwrap();
            assert!(output.success(), "tasklist failed: {output:?}");
            assert!(
                !output
                    .stdout
                    .split(',')
                    .any(|field| field.trim() == pid_field),
                "process {pid} survived shutdown: {}",
                output.stdout
            );
        }
        processes.0.clear();
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn cancellation_kills_the_windows_process_tree() {
        assert_windows_tree_shutdown(true).await;
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn timeout_kills_the_windows_process_tree() {
        assert_windows_tree_shutdown(false).await;
    }

    #[test]
    fn only_a_bare_docker_argv0_is_rewritten() {
        // Other programs and explicit paths are the caller's decision.
        assert_eq!(effective_argv0("bash"), "bash");
        assert_eq!(effective_argv0("/no/such/docker"), "/no/such/docker");
    }

    /// Environment-dependent by nature: on a box with docker on PATH the name
    /// stays bare; anywhere else the fallback must only ever substitute a
    /// path that exists (or give the name back for the honest spawn error).
    #[test]
    fn docker_resolves_to_bare_name_or_existing_path() {
        let resolved = effective_argv0("docker");
        assert!(resolved == "docker" || Path::new(&resolved).is_file(), "{resolved}");
    }

    /// unix-only: drives `bash` (on Windows runners `bash` is WSL's
    /// launcher) and asserts unix process semantics.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn nonzero_exit_is_reported() {
        let (tx, _rx) = mpsc::channel(8);
        let argv: Vec<String> = ["bash", "-c", "exit 7"].map(String::from).to_vec();
        let outcome = run_streaming(
            &argv,
            None,
            &[],
            tx,
            CancellationToken::new(),
            Duration::from_secs(10),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(outcome, CommandOutcome::Exited(7));
    }
}
