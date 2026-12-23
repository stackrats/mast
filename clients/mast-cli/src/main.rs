//! `mast` — the CLI client (M8). Same `MastClient` surface as the desktop:
//! prefers the daemon socket (shared engine — full mutation rights while the
//! desktop runs, since the desktop serves it), else falls back to an
//! embedded engine (read-only if another instance owns the flock).

use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{CommandFactory, Parser, Subcommand};
use futures::StreamExt;
use mast_client::{ClientError, MastClient};
use mast_client_local::LocalClient;
use mast_contract::{
    Action, DiagSeverity, EngineSnapshot, ErrorInfo, HistoryDetail, HistoryEntry, HistoryOrigin,
    HistoryOutcome, OperationEventKind, ProjectId, ProjectStatus,
};
use mast_engine::{
    Engine, EngineConfig, EngineDeps, Ownership, RealConnector, RealLifecycleRunner,
};
use mast_project::MetadataStore;

mod agents;
mod mcp;
mod workflow;

/// Shown above `--help` and on a bare `mast`. Block glyphs, so it needs a
/// monospace terminal — which is the only place it is ever printed.
const BANNER: &str = concat!(
    " ██╗██╗        ███╗   ███╗  █████╗  ███████╗ ████████╗\n",
    " ██║█████╗     ████╗ ████║ ██╔══██╗ ██╔════╝ ╚══██╔══╝\n",
    " ██║████████╗  ██╔████╔██║ ███████║ ███████╗    ██║\n",
    " ██║█████╔═╝   ██║╚██╔╝██║ ██╔══██║ ╚════██║    ██║\n",
    " ██║██╔═╝      ██║ ╚═╝ ██║ ██║  ██║ ███████║    ██║\n",
    " ╚═╝╚═╝        ╚═╝     ╚═╝ ╚═╝  ╚═╝ ╚══════╝    ╚═╝\n",
);

#[derive(Parser)]
#[command(
    name = "mast",
    version,
    about = "Manage local Laravel Sail, Rust and Go projects",
    before_help = BANNER
)]
struct Cli {
    /// Absent for a bare `mast`, which prints the banner and the help.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the native test suite of a Laravel Rust or Go project.
    Test { project: String },
    /// Run a Laravel Rust or Go framework task in the project directory.
    Task {
        project: String,
        #[arg(value_parser=["setup","migrate","migration-status","seed","routes","test","postgres","mysql"])]
        task: String,
    },
    /// Projects, workspaces and their live container state.
    Status {
        /// Print the engine snapshot as one JSON document instead of the
        /// table — for scripts and desktop widgets.
        #[arg(long)]
        json: bool,
    },
    /// `up -d` a project (or one service with --service), or run one of its
    /// saved commands with --command.
    Start {
        project: String,
        #[arg(long, conflicts_with = "command")]
        service: Option<String>,
        /// A saved command to run instead, e.g. `dev`. It runs in the Mast
        /// app's (or daemon's) engine and keeps running after this exits.
        #[arg(long)]
        command: Option<String>,
        /// With --command: seconds to show its output before leaving it running.
        #[arg(long, default_value_t = 10, requires = "command")]
        wait: u64,
    },
    /// `stop` a project (or one service, or one running saved command).
    Stop {
        project: String,
        #[arg(long, conflicts_with = "command")]
        service: Option<String>,
        #[arg(long)]
        command: Option<String>,
    },
    /// `restart` a project (or one service, or one saved command).
    Restart {
        project: String,
        #[arg(long, conflicts_with = "command")]
        service: Option<String>,
        #[arg(long)]
        command: Option<String>,
        /// With --command: seconds to show its output before leaving it running.
        #[arg(long, default_value_t = 10, requires = "command")]
        wait: u64,
    },
    /// Start or stop a whole workspace: its projects in dependency order
    /// (reversed for stop), as the app's Start all does.
    Workspace {
        #[arg(value_enum)]
        verb: WorkspaceVerb,
        /// Workspace name.
        name: String,
    },
    /// Rebuild images, pull newer ones and recreate the containers — the
    /// recovery for a compose config that changed underneath the project
    /// (or, with --service, refresh just that container).
    Rebuild {
        project: String,
        #[arg(long)]
        service: Option<String>,
    },
    /// Run the diagnostic check set — everything, or one project's findings.
    Diagnose {
        /// Project name (or path suffix) to scope the report to.
        project: Option<String>,
    },
    /// What Mast has run and written recently, newest last.
    History {
        /// Include Mast's own upkeep (resolution, probes, inspection).
        #[arg(long)]
        background: bool,
        /// How many entries to show.
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// What coding agents are doing: their sessions, the processes on this
    /// machine and in app containers that Mast did not start, and the git
    /// worktrees they work in. Stopping and removing happen in the app.
    Agents {
        /// Project name (or path suffix) to scope the report to.
        project: Option<String>,
        /// Print each project's worktrees, sessions and runs as JSON.
        #[arg(long)]
        json: bool,
        /// Stop one process tree on this machine the report lists, by PID
        /// (needs the project).
        #[arg(long, value_name = "PID", requires = "project", conflicts_with_all = ["stop_container", "clean_up"])]
        stop: Option<u32>,
        /// Stop one process tree in the project's app container, by the PID
        /// the report gives it.
        #[arg(long, value_name = "PID", requires = "project", conflicts_with = "clean_up")]
        stop_container: Option<u32>,
        /// Stop and clear what nothing live is using — what the app's Clean
        /// up ticks by itself. Never removes a worktree.
        #[arg(long)]
        clean_up: bool,
        /// With --clean-up: list the steps without taking them.
        #[arg(long, requires = "clean_up")]
        dry_run: bool,
    },
    /// List a project's data snapshots (labeled docker volumes).
    Snapshots { project: String },
    /// Snapshot a service's data volumes — the thing to run BEFORE a risky
    /// migration. The container is stopped for a consistent copy and
    /// restarted after. Restores happen in the desktop app.
    Snapshot { project: String, service: String },
    /// MCP server over stdio — register `mast mcp` in a coding agent's MCP
    /// settings so it can see and drive your projects instead of shelling
    /// docker compose blind.
    Mcp,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum WorkspaceVerb {
    Start,
    Stop,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    // Nothing to do without a subcommand, and connecting first would make a
    // bare `mast` wait on a daemon just to print help.
    let Some(command) = cli.command else {
        let _ = Cli::command().print_help();
        println!();
        std::process::exit(0);
    };
    // Prefer a live daemon (shared engine — full mutation rights even while
    // the desktop runs); fall back to an embedded engine.
    // Whether this talks to the app's or the daemon's engine, which outlives
    // this process — what a saved command needs to keep running.
    let mut shared_engine = false;
    let mut local = None;
    let client: Arc<dyn MastClient> =
        match mast_client_ipc::IpcClient::connect(&mast_daemon::default_socket_path()).await {
            Ok(ipc) => {
                shared_engine = true;
                Arc::new(ipc)
            }
            // A version disagreement is the one connect failure that must NOT
            // fall back. The socket is there and answering; what is on the
            // other end is a Mast from a different install channel. Quietly
            // starting an embedded engine instead would come up read-only
            // behind the running app's ownership lock, and every command after
            // that would fail for a reason bearing no resemblance to the real
            // one. Say the real one, once, and stop.
            Err(ClientError::Engine(
                error @ (ErrorInfo::VersionMismatch { .. } | ErrorInfo::ProtocolMismatch { .. }),
            )) => {
                version_mismatch_exit(&error)
            }
            Err(_) => {
                let engine = embedded_engine(observes_only(&command));
                local = Some(engine.clone());
                Arc::new(LocalClient::new(engine))
            }
        };

    let code = match command {
        Command::Test { project } => {
            lifecycle(client.as_ref(), &project, None, "test", shared_engine).await
        }
        Command::Task { project, task } => {
            lifecycle(client.as_ref(), &project, None, &task, shared_engine).await
        }
        Command::Status { json } => status(client.as_ref(), json).await,
        Command::Start { project, command: Some(command), wait, .. } => {
            workflow::command(client.as_ref(), shared_engine, &project, &command, "start", wait).await
        }
        Command::Stop { project, command: Some(command), .. } => {
            workflow::command(client.as_ref(), shared_engine, &project, &command, "stop", 0).await
        }
        Command::Restart { project, command: Some(command), wait, .. } => {
            workflow::command(client.as_ref(), shared_engine, &project, &command, "restart", wait)
                .await
        }
        Command::Start { project, service, .. } => {
            lifecycle(client.as_ref(), &project, service, "start", shared_engine).await
        }
        Command::Stop { project, service, .. } => {
            lifecycle(client.as_ref(), &project, service, "stop", shared_engine).await
        }
        Command::Restart { project, service, .. } => {
            lifecycle(client.as_ref(), &project, service, "restart", shared_engine).await
        }
        Command::Workspace { verb, name } => {
            let verb = match verb {
                WorkspaceVerb::Start => "start",
                WorkspaceVerb::Stop => "stop",
            };
            workflow::workspace(client.as_ref(), verb, &name, shared_engine).await
        }
        Command::Rebuild { project, service } => {
            lifecycle(client.as_ref(), &project, service, "rebuild", shared_engine).await
        }
        Command::Diagnose { project } => diagnose(client.as_ref(), project).await,
        Command::History { background, limit } => {
            history(client.as_ref(), background, limit).await
        }
        Command::Agents { project: Some(project), stop: Some(pid), .. } => {
            workflow::stop_run(client.as_ref(), &project, pid, false).await
        }
        Command::Agents { project: Some(project), stop_container: Some(pid), .. } => {
            workflow::stop_run(client.as_ref(), &project, pid, true).await
        }
        Command::Agents { project, clean_up: true, dry_run, .. } => {
            workflow::clean_up(client.as_ref(), project.as_deref(), dry_run).await
        }
        Command::Agents { project, json, .. } => agents(client.as_ref(), project, json).await,
        Command::Snapshots { project } => snapshots(client.as_ref(), &project).await,
        Command::Snapshot { project, service } => {
            snapshot(client.as_ref(), &project, service).await
        }
        Command::Mcp => mcp::serve(client.as_ref()).await,
    };
    if let Some(engine) = local {
        engine.shutdown_host_apps().await;
    }
    std::process::exit(code);
}

/// The CLI and the desktop app install through different channels — one from
/// `mast.sh/install`, the other from a .deb/.dmg — so they drift apart the
/// moment one is updated without the other. That is the only thing this can
/// be, so name it and say which two things to line back up.
fn version_mismatch_exit(error: &ErrorInfo) -> ! {
    eprintln!("mast: {error}");
    eprintln!();
    eprintln!("The Mast engine already running on this machine came from a different");
    eprintln!("build than this CLI, and the two cannot share the daemon socket.");
    eprintln!("Update whichever is older so both sit on the same release:");
    eprintln!();
    eprintln!("  CLI      curl -fsSL https://mast.sh/install | sh");
    eprintln!("  desktop  https://github.com/stackrats/mast/releases/latest");
    eprintln!();
    eprintln!("Quit the Mast app first if you want this CLI to run on its own engine.");
    std::process::exit(2)
}

/// Whether a command only reads. Those never compete for the mutation lock:
/// a status poll from a bar widget that held it for two seconds could
/// otherwise leave a desktop app launched in that window read-only, and the
/// answer to "what is running" does not need the right to change it.
fn observes_only(command: &Command) -> bool {
    matches!(
        command,
        Command::Status { .. }
            | Command::Diagnose { .. }
            | Command::History { .. }
            | Command::Agents { stop: None, stop_container: None, clean_up: false, .. }
            | Command::Agents { clean_up: true, dry_run: true, .. }
            | Command::Snapshots { .. }
    )
}

fn embedded_engine(observe_only: bool) -> Engine {
    let engine = Engine::new(
        EngineConfig::default(),
        EngineDeps {
            connector: Arc::new(RealConnector),
            store: match MetadataStore::open(MetadataStore::default_dir()) {
                Ok(store) => store,
                Err(e) => {
                    eprintln!("cannot open mast metadata: {e}");
                    std::process::exit(2);
                }
            },
            process_env: std::env::vars().collect(),
            runner: Arc::new(RealLifecycleRunner),
            ownership: if observe_only {
                Ownership::Spectator
            } else {
                mast_engine::acquire_ownership(None)
            },
        },
    );
    engine.start();
    engine
}

/// Wait for the effect loops to produce a meaningful snapshot: docker status
/// resolved, every project's compose pass finished, and a settle window with
/// no new patches. Bounded, so a slow resolution degrades to a partial answer
/// rather than a hang.
pub(crate) async fn settled_snapshot(client: &dyn MastClient) -> EngineSnapshot {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut last_seq = 0;
    let mut stable_since = Instant::now();
    loop {
        let snap = match client.snapshot().await {
            Ok(snap) => snap,
            Err(e) => {
                eprintln!("cannot read engine state: {e}");
                std::process::exit(2);
            }
        };
        let docker_known = snap.docker.available || snap.docker.error.is_some();
        if snap.seq != last_seq {
            last_seq = snap.seq;
            stable_since = Instant::now();
        }
        if (docker_known
            && !awaiting_resolution(&snap)
            && stable_since.elapsed() > Duration::from_millis(400))
            || Instant::now() > deadline
        {
            break snap;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Whether some project has not been through the compose pass yet. Until it
/// has, its service list is empty because nobody has looked, not because it
/// has none — and a status printed in that window reads "0/0 services" for a
/// project that is fine. The pass ends by naming the compose project or by
/// recording why it could not; either settles the project. With docker down
/// there is no pass to wait for.
pub(crate) fn awaiting_resolution(snap: &EngineSnapshot) -> bool {
    snap.docker.available
        && snap.projects.iter().any(|p| {
            p.host_app.is_none() && p.compose_project_name.is_none() && p.resolution_error.is_none()
        })
}

/// The settled snapshot as one JSON document. It is the wire contract itself
/// (`EngineSnapshot`: camelCase keys, `protocolVersion` tagged) rather than a
/// shape invented for the CLI, so a script or a bar widget reads exactly what
/// the desktop reads and there is nothing separate to drift. Pretty-printed:
/// the document is small, and a person looks at it before a script does.
pub(crate) fn status_json(snap: &EngineSnapshot) -> String {
    serde_json::to_string_pretty(snap).expect("EngineSnapshot always serializes")
}

fn glyph(status: ProjectStatus) -> &'static str {
    match status {
        ProjectStatus::Running => "▶",
        ProjectStatus::Starting => "…",
        ProjectStatus::Degraded | ProjectStatus::Failed => "⚠",
        _ => "○",
    }
}

async fn status(client: &dyn MastClient, json: bool) -> i32 {
    let snap = settled_snapshot(client).await;
    if json {
        println!("{}", status_json(&snap));
        return 0;
    }
    match (&snap.docker.available, &snap.docker.error) {
        (true, _) => println!(
            "docker: connected ({})",
            snap.docker.context_name.as_deref().unwrap_or("default")
        ),
        (false, Some(e)) => println!("docker: unavailable — {e}"),
        (false, None) => println!("docker: connecting…"),
    }
    if snap.read_only {
        println!("read-only: another Mast instance owns mutation (the desktop app?)");
    }
    if snap.projects.is_empty() {
        println!("no projects imported — open the desktop app to add some");
        return 0;
    }

    let member_of: std::collections::HashMap<&str, &str> = snap
        .workspaces
        .iter()
        .flat_map(|w| w.members.iter().map(|m| (m.project.0.as_str(), w.name.as_str())))
        .collect();
    println!();
    for project in &snap.projects {
        if let (Some(framework), Some(app)) = (project.framework, &project.host_app) {
            println!(
                "{} {:<28} {:?}  {:?}  {}",
                glyph(project.status),
                project.name,
                app.phase,
                framework,
                project.app_url.as_deref().unwrap_or("")
            );
            for issue in &app.issues {
                println!("    {issue}");
            }
            continue;
        }
        let running = project
            .services
            .iter()
            .filter(|s| s.state == Some(mast_contract::ContainerState::Running))
            .count();
        let branch = match (&project.git_branch, project.git_dirty) {
            (Some(branch), Some(true)) => format!("  [{branch}*]"),
            (Some(branch), _) => format!("  [{branch}]"),
            _ => String::new(),
        };
        let workspace = member_of
            .get(project.id.0.as_str())
            .map(|w| format!("  ({w})"))
            .unwrap_or_default();
        println!(
            "{} {:<28} {:?}  {}/{} services{}{}",
            glyph(project.status),
            project.name,
            project.status,
            running,
            project.services.len(),
            branch,
            workspace,
        );
    }
    0
}

async fn agents(client: &dyn MastClient, project: Option<String>, json: bool) -> i32 {
    let snap = settled_snapshot(client).await;
    let projects: Vec<mast_contract::ProjectSummary> = match &project {
        Some(wanted) => match resolve_project(&snap, wanted) {
            Ok((id, _)) => snap.projects.iter().filter(|p| p.id == id).cloned().collect(),
            Err(message) => {
                eprintln!("{message}");
                return 2;
            }
        },
        None => snap.projects.clone(),
    };
    if json {
        let projects: Vec<serde_json::Value> = projects
            .iter()
            .map(|p| {
                serde_json::json!({
                    "id": p.id,
                    "name": p.name,
                    "path": p.path,
                    "worktrees": p.worktrees,
                    "agentSessions": p.agent_sessions,
                    "hostRuns": p.host_runs,
                    "containerRuns": p.container_runs,
                })
            })
            .collect();
        println!("{}", serde_json::json!({ "projects": projects }));
        return 0;
    }
    if projects.is_empty() {
        println!("no projects imported — open the desktop app to add some");
        return 0;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    println!("{}", agents::report(&projects, now));
    0
}

/// Quote one argument so pasting the printed line into a shell reproduces the
/// command exactly — the whole point of showing it.
pub(crate) fn shell_quote(arg: &str) -> String {
    let bare = !arg.is_empty()
        && arg.chars().all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if bare {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

async fn history(client: &dyn MastClient, background: bool, limit: usize) -> i32 {
    let entries = match client.history_recent().await {
        Ok(entries) => entries,
        Err(e) => {
            eprintln!("cannot read history: {e}");
            return 2;
        }
    };
    let shown: Vec<&HistoryEntry> = entries
        .iter()
        .filter(|entry| background || entry.origin == HistoryOrigin::User)
        .rev()
        .take(limit)
        .collect();
    if shown.is_empty() {
        // History lives in the engine that ran the commands. Without a daemon
        // this CLI just started its own engine, which has done nothing yet.
        println!("no history yet — history comes from the running engine, so start Mast (or the");
        println!("daemon) and it will fill as commands run");
        return 0;
    }
    for entry in shown.iter().rev() {
        let outcome = match &entry.outcome {
            HistoryOutcome::Running => "running".to_string(),
            HistoryOutcome::Exited { status: 0 } => "ok".to_string(),
            HistoryOutcome::Exited { status } => format!("exit {status}"),
            HistoryOutcome::Cancelled => "cancelled".to_string(),
            HistoryOutcome::Failed { error } => format!("failed: {error}"),
            HistoryOutcome::Detached => "launched".to_string(),
            HistoryOutcome::Applied => "applied".to_string(),
        };
        let took = entry
            .duration_ms
            .map(|ms| format!(" ({:.1}s)", ms as f64 / 1000.0))
            .unwrap_or_default();
        println!("{}  {outcome}{took}", entry.label);
        match &entry.detail {
            HistoryDetail::Command { argv, cwd, .. } => {
                if let Some(cwd) = cwd {
                    println!("  in {cwd}");
                }
                println!(
                    "  $ {}",
                    argv.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ")
                );
            }
            HistoryDetail::FileWrite { path, summary } => {
                println!("  wrote {path}");
                for line in summary {
                    println!("    {line}");
                }
            }
        }
    }
    0
}

pub(crate) fn resolve_project(
    snap: &EngineSnapshot,
    wanted: &str,
) -> Result<(ProjectId, String), String> {
    let matches: Vec<_> = snap
        .projects
        .iter()
        .filter(|p| p.name == wanted || p.path.ends_with(wanted))
        .collect();
    match matches.as_slice() {
        [one] => Ok((one.id.clone(), one.name.clone())),
        [] => Err(format!(
            "no project named \"{wanted}\" (known: {})",
            snap.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
        )),
        _ => Err(format!("\"{wanted}\" is ambiguous")),
    }
}

async fn lifecycle(
    client: &dyn MastClient,
    wanted: &str,
    service: Option<String>,
    verb: &str,
    shared: bool,
) -> i32 {
    let snap = settled_snapshot(client).await;
    let (id, name) = match resolve_project(&snap, wanted) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if !shared
        && service.is_none()
        && matches!(verb, "start" | "restart" | "rebuild")
        && snap.projects.iter().any(|p| p.id == id && p.host_app.is_some())
    {
        eprintln!("Start Mast desktop or mast-daemon to keep the host server running.");
        return 1;
    }
    use mast_contract::HostTask;
    let action = match (verb, service) {
        ("setup", None) => Action::RunHostTask { id, task: HostTask::Setup },
        ("postgres", None) => Action::RunHostTask { id, task: HostTask::Postgres },
        ("mysql", None) => Action::RunHostTask { id, task: HostTask::Mysql },
        ("test", None) => Action::RunHostTask { id, task: HostTask::Test },
        ("migrate", None) => Action::RunHostTask { id, task: HostTask::Migrate },
        ("migration-status", None) => Action::RunHostTask { id, task: HostTask::MigrationStatus },
        ("routes", None) => Action::RunHostTask { id, task: HostTask::Routes },
        ("seed", None) => Action::RunHostTask { id, task: HostTask::Seed },
        ("start", None) => Action::StartProject { id },
        ("stop", None) => Action::StopProject { id },
        ("restart", None) => Action::RestartProject { id },
        ("rebuild", None) => Action::RebuildProject { id },
        ("start", Some(service)) => Action::StartService { id, service },
        ("stop", Some(service)) => Action::StopService { id, service },
        ("restart", Some(service)) => Action::RestartService { id, service },
        ("rebuild", Some(service)) => Action::RebuildService { id, service },
        _ => unreachable!(),
    };
    let op = match client.dispatch(action).await {
        Ok(op) => op,
        Err(e) => {
            eprintln!("{name}: {e}");
            if snap.read_only {
                eprintln!("(the desktop app owns mutation — control it from there for now)");
            }
            return 1;
        }
    };
    let mut events = match client.operation_events(op).await {
        Ok(events) => events,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    while let Some(event) = events.next().await {
        match event.kind {
            OperationEventKind::Output { line, .. } => println!("{line}"),
            OperationEventKind::Completed => {
                println!("{name}: {verb} completed");
                return 0;
            }
            OperationEventKind::Cancelled => {
                println!("{name}: cancelled");
                return 1;
            }
            OperationEventKind::Failed { error } => {
                eprintln!("{name}: {error}");
                return 1;
            }
            _ => {}
        }
    }
    0
}

async fn snapshots(client: &dyn MastClient, wanted: &str) -> i32 {
    let snap = settled_snapshot(client).await;
    let (id, name) = match resolve_project(&snap, wanted) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let snapshots = match client.volume_snapshots(id).await {
        Ok(snapshots) => snapshots,
        Err(e) => {
            eprintln!("cannot list snapshots: {e}");
            return 2;
        }
    };
    if snapshots.is_empty() {
        println!("{name}: no data snapshots — take one with `mast snapshot {name} <service>`");
        return 0;
    }
    println!("{name} — newest first:");
    for snapshot in snapshots {
        let at = chrono_free_stamp(snapshot.at_unix_ms);
        println!(
            "  {}  {}  {}  ({})",
            at,
            snapshot.group,
            snapshot.service,
            snapshot.volumes.join(", ")
        );
    }
    println!("restores run in the desktop app, behind its confirm");
    0
}

/// A local timestamp without pulling a date crate: seconds since the epoch
/// are exact and sortable, which is what a terminal listing needs most.
fn chrono_free_stamp(at_unix_ms: u64) -> String {
    let secs = at_unix_ms / 1000;
    let ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().saturating_sub(secs))
        .unwrap_or(0);
    match ago {
        s if s < 90 => format!("{s}s ago"),
        s if s < 90 * 60 => format!("{}m ago", s / 60),
        s if s < 48 * 3600 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

async fn snapshot(client: &dyn MastClient, wanted: &str, service: String) -> i32 {
    let snap = settled_snapshot(client).await;
    let (id, name) = match resolve_project(&snap, wanted) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let op = match client.dispatch(Action::SnapshotServiceData { id, service: service.clone() }).await
    {
        Ok(op) => op,
        Err(e) => {
            eprintln!("{name}/{service}: {e}");
            if snap.read_only {
                eprintln!("(the desktop app owns mutation — control it from there for now)");
            }
            return 1;
        }
    };
    let mut events = match client.operation_events(op).await {
        Ok(events) => events,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    while let Some(event) = events.next().await {
        match event.kind {
            OperationEventKind::Output { line, .. } => println!("{line}"),
            OperationEventKind::Completed => {
                println!("{name}/{service}: snapshot saved");
                return 0;
            }
            OperationEventKind::Cancelled => {
                println!("{name}/{service}: cancelled");
                return 1;
            }
            OperationEventKind::Failed { error } => {
                eprintln!("{name}/{service}: {error}");
                return 1;
            }
            _ => {}
        }
    }
    0
}

async fn diagnose(client: &dyn MastClient, wanted: Option<String>) -> i32 {
    let snap = settled_snapshot(client).await;
    let scope = match wanted {
        Some(wanted) => match resolve_project(&snap, &wanted) {
            Ok((id, _)) => Some(id),
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        },
        None => None,
    };
    let report = match client.run_diagnostics(scope).await {
        Ok(report) => report,
        Err(e) => {
            eprintln!("diagnostics failed: {e}");
            return 2;
        }
    };
    if report.findings.is_empty() {
        println!("{} checks — everything looks healthy", report.checks_run);
        return 0;
    }
    let mut errors = 0;
    for finding in &report.findings {
        let tag = match finding.severity {
            DiagSeverity::Error => {
                errors += 1;
                "ERROR"
            }
            DiagSeverity::Warning => "WARN ",
            DiagSeverity::Info => "info ",
        };
        println!("{tag} {}", finding.title);
        println!("      {}", finding.detail);
        if let Some(repair) = &finding.repair {
            println!("      repair available in the desktop app: {}", repair.title);
        }
    }
    if errors > 0 { 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mast_contract::{ProjectStatus, ProjectSummary};

    #[test]
    fn reading_verbs_never_compete_for_the_lock() {
        assert!(observes_only(&Command::Status { json: true }));
        assert!(observes_only(&Command::Diagnose { project: None }));
        assert!(observes_only(&Command::History { background: false, limit: 5 }));
        assert!(observes_only(&Command::Snapshots { project: "a".into() }));
        assert!(!observes_only(&Command::Start {
            project: "a".into(),
            service: None,
            command: None,
            wait: 10
        }));
        assert!(!observes_only(&Command::Stop { project: "a".into(), service: None, command: None }));
        let agents = |stop, clean_up, dry_run| Command::Agents {
            project: Some("a".into()),
            json: false,
            stop,
            stop_container: None,
            clean_up,
            dry_run,
        };
        assert!(observes_only(&agents(None, false, false)), "the report only reads");
        assert!(observes_only(&agents(None, true, true)), "a dry run only reads");
        assert!(!observes_only(&agents(Some(42), false, false)), "stopping acts");
        assert!(!observes_only(&agents(None, true, false)), "cleaning up acts");
        assert!(!observes_only(&Command::Workspace { verb: WorkspaceVerb::Start, name: "w".into() }));
        assert!(!observes_only(&Command::Snapshot { project: "a".into(), service: "db".into() }));
        assert!(!observes_only(&Command::Mcp));
    }

    #[test]
    fn a_status_waits_for_the_compose_pass_only_while_docker_is_up() {
        let mut snap = snapshot_with(vec![project("storefront", "/srv/storefront")]);
        snap.docker.available = true;
        // Nobody has looked yet: an empty service list must not be printed
        // as "no services".
        assert!(awaiting_resolution(&snap));
        // The pass either names the compose project ...
        snap.projects[0].compose_project_name = Some("storefront".into());
        assert!(!awaiting_resolution(&snap));
        // ... or says why it could not; both settle the project.
        snap.projects[0].compose_project_name = None;
        snap.projects[0].resolution_error = Some("no compose file found".into());
        assert!(!awaiting_resolution(&snap));
        // With docker down there is no pass to wait for.
        snap.projects[0].resolution_error = None;
        snap.docker.available = false;
        assert!(!awaiting_resolution(&snap));
        // And nothing registered means nothing to wait for either.
        let mut empty = snapshot_with(Vec::new());
        empty.docker.available = true;
        assert!(!awaiting_resolution(&empty));
    }

    #[test]
    fn status_json_is_the_wire_snapshot() {
        let mut storefront = project("storefront", "/srv/storefront");
        storefront.status = ProjectStatus::Running;
        let snap = snapshot_with(vec![storefront]);
        let text = status_json(&snap);
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        // camelCase and tagged, as the desktop sees it — not a CLI-only shape.
        assert_eq!(parsed["protocolVersion"], mast_contract::PROTOCOL_VERSION);
        assert_eq!(parsed["readOnly"], false);
        assert_eq!(parsed["docker"]["available"], false);
        assert_eq!(parsed["projects"][0]["name"], "storefront");
        assert_eq!(parsed["projects"][0]["status"], "running");
        // And it round-trips through the contract type, so a consumer that
        // wants the typed view can have it.
        let back: EngineSnapshot = serde_json::from_str(&text).unwrap();
        assert_eq!(back, snap);
    }

    fn snapshot_with(projects: Vec<ProjectSummary>) -> EngineSnapshot {
        EngineSnapshot {
            protocol_version: mast_contract::PROTOCOL_VERSION,
            seq: 0,
            read_only: false,
            docker: Default::default(),
            integrations: mast_contract::IntegrationSettings::default(),
            watched_directories: Vec::new(),
            discovered: Vec::new(),
            projects,
            workspaces: Vec::new(),
        }
    }

    fn project(name: &str, path: &str) -> ProjectSummary {
        ProjectSummary {
            id: ProjectId(format!("id-{name}")),
            name: name.into(),
            path: path.into(),
            status: ProjectStatus::Stopped,
            compose_project_name: None,
            is_sail: true,
            framework: None,
            host_app: None,
            services: Vec::new(),
            resolution_error: None,
            warnings: Vec::new(),
            container_runs: Vec::new(),
            advisories: Vec::new(),
            worktrees: Vec::new(),
            agent_sessions: Vec::new(),
            host_runs: Vec::new(),
            running_commands: Vec::new(),
            rank: 0,
            commands: Vec::new(),
            processes: Vec::new(),
            git_branch: None,
            git_dirty: None,
            app_url: None,
            php: None,
            share_url: None,
            share_dashboard_url: None,
            local_domain: None,
            command_domains: Vec::new(),
            command_ports: Vec::new(),
        }
    }

    #[test]
    fn resolves_by_exact_name_or_path_suffix() {
        let snap = snapshot_with(vec![
            project("api", "/home/dev/code/api"),
            project("web", "/home/dev/code/web"),
        ]);
        assert_eq!(resolve_project(&snap, "api").unwrap().1, "api");
        assert_eq!(resolve_project(&snap, "code/web").unwrap().1, "web");
    }

    #[test]
    fn unknown_names_list_the_candidates() {
        let snap = snapshot_with(vec![project("api", "/x/api")]);
        let err = resolve_project(&snap, "nope").unwrap_err();
        assert!(err.contains("no project named"), "{err}");
        assert!(err.contains("api"), "{err}");
    }

    #[test]
    fn ambiguous_matches_are_refused() {
        // Same directory basename under two parents: path-suffix matches both.
        let snap = snapshot_with(vec![project("a", "/x/app"), project("b", "/y/app")]);
        let err = resolve_project(&snap, "app").unwrap_err();
        assert!(err.contains("ambiguous"), "{err}");
    }
}
