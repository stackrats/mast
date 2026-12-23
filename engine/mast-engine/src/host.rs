//! Native Laravel applications. The loopback listener belongs to the project,
//! not to a particular build, so a reload or wake never moves the public URL.
use crate::{Engine, LifecycleVerb, OpHandle, Redactor, internal_err};
use mast_contract::{
    ErrorInfo, Framework, HostApp, HostBuild, HostPhase, OperationEventKind, OperationId,
    PatchEvent, ProcessState, ProjectId, ProjectStatus, ProjectSummary,
};
use mast_docker::{CommandOutcome, OutputLine};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

const WORKERS: &[(&str, &str, &str)] = &[
    ("queue", "Queue worker", "queue:work"),
    ("schedule", "Scheduler", "schedule:work"),
    ("reverb", "Reverb", "reverb:start"),
    ("vite", "Vite", "dev:vite"),
];
const LOOPBACK: &str = "127.0.0.1";

pub(crate) fn invalid(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::InvalidInput { message: message.into() }
}

/// The loopback ports a native start asks for first, from its `.env`: the
/// server's (`SERVER_PORT`, else 8000) and the Reverb socket's
/// (`REVERB_SERVER_PORT`, else 8080). Either falls back to a free port when
/// taken, so the start itself never fails on them.
pub(crate) fn preferred_ports(config: &std::collections::HashMap<String, String>) -> (u16, u16) {
    let port = |key: &str, default| config.get(key).and_then(|p| p.parse().ok()).unwrap_or(default);
    (port("SERVER_PORT", 8000), port("REVERB_SERVER_PORT", 8080))
}

pub(crate) fn argv(framework: Framework, command: &str) -> Vec<String> {
    let args = match (framework, command) {
        (_, "dev:vite") => vec!["npm", "run", "dev:vite"],
        (Framework::LaravelGo, "test") => vec!["go", "test", "./..."],
        (Framework::LaravelGo, "serve") => vec!["go", "run", "."],
        (Framework::LaravelGo, other) => vec!["go", "run", ".", other],
        (Framework::LaravelRust, "test" | "build") => vec!["cargo", command],
        (Framework::LaravelRust, other) => vec!["cargo", "run", "--", other],
        _ => unreachable!("host command for PHP"),
    };
    args.into_iter().map(String::from).collect()
}

pub(crate) fn sync_summary(summary: &mut ProjectSummary) {
    let Some(app) = summary.host_app.as_ref() else {
        return;
    };
    summary.status = match app.phase {
        HostPhase::Stopped | HostPhase::Sleeping => ProjectStatus::Stopped,
        HostPhase::Building | HostPhase::Starting => ProjectStatus::Starting,
        HostPhase::Running => ProjectStatus::Running,
        HostPhase::Failed => ProjectStatus::Failed,
    };
    summary.app_url = summary
        .local_domain
        .as_ref()
        .map(|d| format!("https://{d}"))
        .or_else(|| app.port.map(|p| format!("http://{LOOPBACK}:{p}")));
    summary.processes = WORKERS
        .iter()
        .map(|&(id, title, _)| {
            let running = summary.processes.iter().any(|p| p.id == id && p.running);
            ProcessState {
                id: id.into(),
                title: title.into(),
                running,
                instances: u32::from(running),
            }
        })
        .collect();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Upstream {
    Waiting,
    Ready(u16),
    Failed,
}

#[derive(Clone)]
pub(crate) struct HostRun {
    cancel: CancellationToken,
    done: CancellationToken,
    upstream: watch::Sender<Upstream>,
    reverb_port: u16,
    local_reverb: bool,
    activity: watch::Sender<Instant>,
}

#[derive(Clone)]
struct Session {
    engine: Engine,
    id: ProjectId,
    dir: PathBuf,
    framework: Framework,
    run: HostRun,
    port: u16,
    startup_output: mpsc::UnboundedSender<OutputLine>,
}

fn push(lines: &mut Vec<String>, line: String) {
    // Bound both memory and the size of replayed ProjectUpdated patches.
    lines.push(line.chars().take(1024).collect());
    if lines.len() > 60 {
        lines.remove(0);
    }
}

impl Engine {
    pub(crate) fn is_host(&self, id: &ProjectId) -> bool {
        self.inner
            .state
            .lock()
            .unwrap()
            .projects
            .get(&id.0)
            .is_some_and(|e| e.summary.host_app.is_some())
    }

    fn edit_host(&self, id: &ProjectId, edit: impl FnOnce(&mut HostApp, &mut [ProcessState])) {
        self.with_state(|st, events| {
            let Some(entry) = st.projects.get_mut(&id.0) else {
                return;
            };
            let s = &mut entry.summary;
            let Some(app) = &mut s.host_app else { return };
            let prior = s.status;
            edit(app, &mut s.processes);
            sync_summary(s);
            let changed = prior != s.status;
            events.push(PatchEvent::ProjectUpdated { project: s.clone() });
            if changed && !st.workspaces.is_empty() {
                events.push(PatchEvent::WorkspacesChanged {
                    workspaces: crate::workspace_summaries(st),
                });
            }
        });
    }

    pub(crate) fn configure_host(
        &self,
        id: &ProjectId,
        enabled: bool,
        idle_minutes: u16,
    ) -> Result<(), ErrorInfo> {
        self.with_state(|st, events| {
            let entry = st.projects.get(&id.0).ok_or_else(|| invalid("unknown project"))?;
            if !entry.summary.framework.is_some_and(Framework::uses_host)
                || (!enabled && entry.invocation.is_none())
            {
                return Err(invalid(
                    "choose a Laravel Rust or Go project with the requested runtime",
                ));
            }
            if entry.summary.host_app.as_ref().is_some_and(|a| a.port.is_some())
                || self.inner.busy_projects.lock().unwrap().contains(&id.0)
            {
                return Err(invalid("stop the app before changing its runtime"));
            }
            let mut record = entry.record.clone();
            record.host_enabled = Some(enabled);
            record.idle_minutes = Some(idle_minutes);
            let records: Vec<_> = st
                .projects
                .values()
                .map(|e| if e.record.id == id.0 { record.clone() } else { e.record.clone() })
                .collect();
            self.inner.deps.store.save_projects(&records).map_err(internal_err)?;
            let e = st.projects.get_mut(&id.0).unwrap();
            e.record = record;
            if enabled {
                e.summary.host_app.get_or_insert_with(Default::default).idle_minutes = idle_minutes;
                sync_summary(&mut e.summary);
            } else {
                e.summary.host_app = None;
                e.summary.processes.clear();
                e.summary.status = crate::derive_status(&e.summary.services);
            }
            events.push(PatchEvent::ProjectUpdated { project: e.summary.clone() });
            Ok(())
        })?;
        self.hint();
        Ok(())
    }

    pub(crate) fn dispatch_host(
        &self,
        id: ProjectId,
        verb: LifecycleVerb,
    ) -> Result<OperationId, ErrorInfo> {
        if !self.inner.busy_projects.lock().unwrap().insert(id.0.clone()) {
            return Err(ErrorInfo::Conflict {
                message: "another project operation is in progress".into(),
            });
        }
        let (op, h) = self.new_operation();
        *h.project.lock().unwrap() = Some(id.clone());
        self.inner.op_contexts.lock().unwrap().insert(
            op.0,
            crate::history::CommandContext {
                label: format!("{} host application", verb.label()),
                project: Some(id.clone()),
                operation: Some(op),
            },
        );
        let engine = self.clone();
        self.spawn_operation(op, h.clone(), async move {
            let result = engine.host_lifecycle(&h, op, &id, verb).await;
            engine.inner.busy_projects.lock().unwrap().remove(&id.0);
            engine.hint();
            result
        });
        Ok(op)
    }

    /// Stop whole process groups before the owning desktop or daemon exits.
    pub async fn shutdown_host_apps(&self) {
        let runs: Vec<_> = self.inner.host_runs.lock().unwrap().values().cloned().collect();
        for run in &runs {
            run.cancel.cancel();
        }
        for run in runs {
            run.done.cancelled().await;
        }
    }

    pub(crate) async fn stop_host(&self, id: &ProjectId) {
        let current = self.inner.host_runs.lock().unwrap().get(&id.0).cloned();
        if let Some(run) = current {
            run.cancel.cancel();
            run.done.cancelled().await;
        }
    }

    pub(crate) async fn host_lifecycle(
        &self,
        h: &Arc<OpHandle>,
        op: OperationId,
        id: &ProjectId,
        verb: LifecycleVerb,
    ) -> Result<(), ErrorInfo> {
        let (framework, dir, invocation, redactor, issue, phase) = {
            let st = self.inner.state.lock().unwrap();
            let e = st.projects.get(&id.0).ok_or_else(|| invalid("project removed"))?;
            (
                e.summary
                    .framework
                    .filter(|f| f.uses_host())
                    .ok_or_else(|| invalid("not a native Laravel project"))?,
                e.record.path.clone(),
                e.invocation.clone(),
                e.redactor.clone(),
                e.summary.resolution_error.clone(),
                e.summary.host_app.as_ref().ok_or_else(|| invalid("host mode is disabled"))?.phase,
            )
        };
        let config = mast_compose::parse_env_file(&dir.join(".env"));
        if verb != LifecycleVerb::Stop {
            crate::host_setup::ensure_checkout(&dir, &config)?;
        }
        if verb == LifecycleVerb::Up && phase == HostPhase::Running {
            return Ok(());
        }
        if verb == LifecycleVerb::Up && phase == HostPhase::Sleeping {
            let run = self.inner.host_runs.lock().unwrap().get(&id.0).cloned();
            if let Some(run) = run {
                run.activity.send_replace(Instant::now());
                let mut ready = run.upstream.subscribe();
                return tokio::select! {
                    _ = h.cancel.cancelled() => Err(invalid("cancelled")),
                    _ = run.done.cancelled() => Err(invalid("server stopped during wake")),
                    result = ready.wait_for(|p| *p != Upstream::Waiting) => {
                        match *result.map_err(internal_err)? {
                            Upstream::Ready(_) => Ok(()),
                            _ => Err(invalid("wake failed, check the latest build output")),
                        }
                    },
                };
            }
        }
        let resume_workers: Vec<_> = self
            .inner
            .process_runs
            .lock()
            .unwrap()
            .keys()
            .filter(|(project, _)| *project == id.0)
            .map(|(_, name)| name.clone())
            .collect();
        self.stop_host(id).await;
        if verb == LifecycleVerb::Stop {
            self.edit_host(id, |a, _| a.phase = HostPhase::Stopped);
        } else if let Some(error) = issue {
            return Err(invalid(error));
        }
        // In explicit hybrid mode Compose owns only the backing services.
        if let Some(inv) = invocation {
            crate::host_setup::ensure_checkout(&dir, &config)?;
            let sidecar_verb = if verb == LifecycleVerb::Stop { verb } else { LifecycleVerb::Up };
            let (mut args, env) = crate::lifecycle_argv(&inv, sidecar_verb, None);
            if sidecar_verb == LifecycleVerb::Up {
                args.push("--wait".into());
            }
            self.run_streamed_command_env(
                h,
                op,
                &args,
                Some(&dir),
                &env,
                &redactor,
                Duration::from_secs(900),
            )
            .await?;
        }
        if verb == LifecycleVerb::Stop {
            return Ok(());
        }
        let (preferred, reverb) = preferred_ports(&config);
        let listener = bind_preferred(preferred).await?;
        let local_reverb = config
            .get("REVERB_HOST")
            .is_none_or(|host| matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | ""));
        let reserved =
            self.inner.host_runs.lock().unwrap().values().any(|other| other.reverb_port == reverb);
        let reverb_port = bind_preferred(if reserved { 0 } else { reverb })
            .await?
            .local_addr()
            .map_err(internal_err)?
            .port();
        let port = listener.local_addr().map_err(internal_err)?.port();
        let run = HostRun {
            cancel: CancellationToken::new(),
            done: CancellationToken::new(),
            upstream: watch::channel(Upstream::Waiting).0,
            reverb_port,
            local_reverb,
            activity: watch::channel(Instant::now()).0,
        };
        self.inner.host_runs.lock().unwrap().insert(id.0.clone(), run.clone());
        self.edit_host(id, |a, _| {
            a.port = Some(port);
            a.phase = HostPhase::Building;
            push(&mut a.output, format!("Listening on http://{LOOPBACK}:{port}"));
        });
        self.hint();
        self.emit_op(
            h,
            op,
            OperationEventKind::Output {
                line: format!("Building {framework:?} for http://{LOOPBACK}:{port}"),
                stderr: false,
            },
        );
        let (startup_output, mut lines) = mpsc::unbounded_channel();
        let session = Session {
            startup_output,
            engine: self.clone(),
            id: id.clone(),
            framework,
            dir,
            run: run.clone(),
            port,
        };
        let (started, ready) = oneshot::channel();
        tokio::spawn(async move { session.supervise(listener, started).await });
        tokio::pin!(ready);
        loop {
            tokio::select! {
                biased;
                _ = h.cancel.cancelled() => {
                    self.stop_host(id).await;
                    return Err(invalid("start cancelled"));
                }
                Some(OutputLine {line,stderr}) = lines.recv() => {
                    self.emit_op(h,op,OperationEventKind::Output {line,stderr});
                }
                result = &mut ready => {
                    result.map_err(internal_err)??;
                    break;
                }
            }
        }
        for process in resume_workers {
            self.dispatch(mast_contract::Action::StartProcess { id: id.clone(), process })?;
        }
        Ok(())
    }
}

async fn bind_preferred(port: u16) -> Result<TcpListener, ErrorInfo> {
    match TcpListener::bind((LOOPBACK, port)).await {
        Ok(sock) => Ok(sock),
        Err(_) => TcpListener::bind((LOOPBACK, 0)).await.map_err(internal_err),
    }
}

impl HostRun {
    fn tool_env(&self, url: &str) -> Vec<(String, String)> {
        let mut env = crate::host_setup::tool_env();
        env.push(("APP_URL".into(), url.into()));
        if self.local_reverb {
            env.push(("REVERB_HOST".into(), LOOPBACK.into()));
            env.push(("REVERB_PORT".into(), self.reverb_port.to_string()));
            env.push(("REVERB_SCHEME".into(), "http".into()));
            let (host, port, scheme) = match url.strip_prefix("https://") {
                Some(domain) => (domain, 443, "https"),
                None => (LOOPBACK, self.reverb_port, "http"),
            };
            env.push(("VITE_REVERB_HOST".into(), host.into()));
            env.push(("VITE_REVERB_PORT".into(), port.to_string()));
            env.push(("VITE_REVERB_SCHEME".into(), scheme.into()));
        }
        env
    }
}

impl Session {
    fn edit(&self, edit: impl FnOnce(&mut HostApp)) {
        self.engine.edit_host(&self.id, |a, _| edit(a));
    }

    fn env(&self) -> Vec<(String, String)> {
        let url = self
            .engine
            .inner
            .state
            .lock()
            .unwrap()
            .projects
            .get(&self.id.0)
            .and_then(|e| e.summary.app_url.clone())
            .unwrap_or_else(|| format!("http://{LOOPBACK}:{}", self.port));
        self.run.tool_env(&url)
    }

    async fn supervise(
        &self,
        listener: TcpListener,
        started: oneshot::Sender<Result<(), ErrorInfo>>,
    ) {
        let gate = tokio::spawn(relay(listener, self.run.clone()));
        let mut started = Some(started);
        let result = self.cycles(&mut started).await;
        let failed = result.is_err() && !self.run.cancel.is_cancelled();
        self.run.cancel.cancel();
        let _ = gate.await;
        // A restart cannot race the old worker's final shutdown.
        let active: Vec<_> = self
            .engine
            .inner
            .process_runs
            .lock()
            .unwrap()
            .iter()
            .filter(|((id, _), _)| id == &self.id.0)
            .map(|(_, op)| *op)
            .collect();
        for op in active {
            self.engine.wait_worker(op).await;
        }
        self.edit(|a| {
            a.phase = if failed { HostPhase::Failed } else { HostPhase::Stopped };
            a.port = None;
            a.reverb_port = None;
            if let Err(e) = &result
                && failed
            {
                push(&mut a.output, e.to_string());
            }
        });
        self.engine.inner.host_runs.lock().unwrap().remove(&self.id.0);
        self.run.done.cancel();
        self.engine.hint();
        if let Some(tx) = started {
            let _ = tx.send(result);
        }
    }

    async fn child(
        &self,
        args: &[String],
        env: &[(String, String)],
        cancel: CancellationToken,
        building: bool,
    ) -> Result<(), ErrorInfo> {
        let (tx, mut rx) = mpsc::channel::<OutputLine>(128);
        let redactor = Redactor::from_env_file(&self.dir.join(".env"));
        let pump = self.clone();
        let filter = redactor.clone();
        let reader = tokio::spawn(async move {
            let mut batch = Vec::new();
            while rx.recv_many(&mut batch, 60).await > 0 {
                pump.edit(|a| {
                    let log = if building { &mut a.builds[0].output } else { &mut a.output };
                    for line in batch.drain(..) {
                        let text = filter.redact(&line.line);
                        if !pump.startup_output.is_closed() {
                            let _ = pump
                                .startup_output
                                .send(OutputLine { line: text.clone(), stderr: line.stderr });
                        }
                        push(log, text);
                    }
                });
                tokio::time::sleep(Duration::from_millis(75)).await;
            }
        });
        let outcome = mast_docker::run_streaming(
            args,
            Some(&self.dir),
            env,
            tx,
            cancel,
            Duration::from_secs(if building { 3600 } else { 7 * 86400 }),
            Duration::from_secs(5),
        )
        .await;
        let _ = reader.await;
        match outcome {
            Ok(CommandOutcome::Exited(0)) => Ok(()),
            Ok(CommandOutcome::Exited(code)) => {
                Err(invalid(format!("{} exited with {code}", args.join(" "))))
            }
            Ok(CommandOutcome::Cancelled) => Err(invalid("cancelled")),
            Err(e) => Err(invalid(redactor.redact(&e.to_string()))),
        }
    }

    async fn cycles(
        &self,
        started: &mut Option<oneshot::Sender<Result<(), ErrorInfo>>>,
    ) -> Result<(), ErrorInfo> {
        let patterns: Vec<_> = match self.framework {
            Framework::LaravelRust => vec![
                "src/**",
                "Cargo.toml",
                "Cargo.lock",
                "build.rs",
                "database/migrations/**",
                "database/schema/**",
                ".env",
            ],
            _ => vec![
                "*.go",
                "go.mod",
                "go.sum",
                "app/**",
                "bootstrap/**",
                "config/**",
                "commands/**",
                "database/**",
                "events/**",
                "handlers/**",
                "jobs/**",
                "listeners/**",
                "models/**",
                "routes/**",
                "services/**",
                "resources/views/**",
                ".env",
            ],
        }
        .into_iter()
        .map(String::from)
        .collect();
        let (changes, mut changed) = mpsc::unbounded_channel();
        let mut activity = self.run.activity.subscribe();
        let scratch = tempfile::tempdir().map_err(internal_err)?;
        let (build, serve) = if self.framework == Framework::LaravelGo {
            let binary = scratch
                .path()
                .join(format!("server{}", std::env::consts::EXE_SUFFIX))
                .to_string_lossy()
                .into_owned();
            (
                vec!["go".into(), "build".into(), "-o".into(), binary.clone(), ".".into()],
                vec![binary],
            )
        } else {
            (argv(self.framework, "build"), argv(self.framework, "serve"))
        };
        let stop = &self.run.cancel;
        let mut crashes = 0;
        let mut rebuild = true;
        loop {
            if stop.is_cancelled() {
                return Ok(());
            }
            let _watch =
                crate::supervise::watch(&self.dir, &patterns, changes.clone()).map_err(invalid)?;
            if rebuild {
                crate::host_setup::ensure_checkout(
                    &self.dir,
                    &mast_compose::parse_env_file(&self.dir.join(".env")),
                )?;
                while changed.try_recv().is_ok() {}
                self.run.upstream.send_replace(Upstream::Waiting);
                self.edit(|a| {
                    a.phase = HostPhase::Building;
                    a.builds.insert(
                        0,
                        HostBuild {
                            started_unix: SystemTime::now()
                                .duration_since(SystemTime::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs(),
                            success: None,
                            output: vec![build.join(" ")],
                        },
                    );
                    a.builds.truncate(3);
                });
                let outcome = self.child(&build, &self.env(), stop.child_token(), true).await;
                self.edit(|a| a.builds[0].success = Some(outcome.is_ok()));
                if let Err(err) = outcome {
                    if started.is_some() || stop.is_cancelled() {
                        return Err(err);
                    }
                    self.run.upstream.send_replace(Upstream::Failed);
                    self.edit(|a| {
                        a.phase = HostPhase::Failed;
                        push(&mut a.output, err.to_string());
                    });
                    tokio::select! {
                        _ = stop.cancelled() => return Ok(()),
                        _ = changed.recv() => continue,
                    }
                }
            }
            let addr = TcpListener::bind((LOOPBACK, 0)).await.map_err(internal_err)?;
            let backend = addr.local_addr().map_err(internal_err)?.port();
            let mut env = self.env();
            env.push(("SERVER_HOST".into(), LOOPBACK.into()));
            env.push(("SERVER_PORT".into(), backend.to_string()));
            self.edit(|a| a.phase = HostPhase::Starting);
            let child = stop.child_token();
            drop(addr);
            let server = self.child(&serve, &env, child.clone(), false);
            tokio::pin!(server);
            let start = Instant::now();
            let mut tick = tokio::time::interval(Duration::from_millis(150));
            let mut online = false;
            let mut sleep = false;
            let mut died = false;
            let idle = self
                .engine
                .inner
                .state
                .lock()
                .unwrap()
                .projects
                .get(&self.id.0)
                .and_then(|e| e.summary.host_app.as_ref())
                .map_or(0, |a| a.idle_minutes as u64 * 60);
            loop {
                tokio::select! {
                    result = &mut server => {
                        if stop.is_cancelled() {
                            return Ok(());
                        }
                        if !online {
                            result?;
                            return Err(invalid("server exited before listening"));
                        }
                        if let Err(err) = result {
                            self.edit(|a| push(&mut a.output, err.to_string()));
                        }
                        died = true;
                        break;
                    }
                    _ = stop.cancelled() => break,
                    Some(path) = changed.recv() => {
                        self.edit(|a| push(&mut a.output, format!("{path} changed, rebuilding")));
                        break;
                    }
                    _ = tick.tick() => {
                        if online {
                            if idle > 0 && activity.borrow().elapsed() >= Duration::from_secs(idle) {
                                sleep = true;
                                break;
                            }
                        } else if TcpStream::connect((LOOPBACK, backend)).await.is_ok() {
                            online = true;
                            self.run.activity.send_replace(Instant::now());
                            self.run.upstream.send_replace(Upstream::Ready(backend));
                            self.edit(|a| a.phase = HostPhase::Running);
                            if let Some(tx) = started.take() {
                                let _ = tx.send(Ok(()));
                            }
                        } else if start.elapsed() > self.engine.inner.config.ready_timeout {
                            child.cancel();
                            let _ = server.await;
                            return Err(invalid(format!(
                                "server did not bind SERVER_HOST={LOOPBACK} SERVER_PORT={backend}"
                            )));
                        }
                    }
                }
            }
            self.run.upstream.send_replace(Upstream::Waiting);
            if !died {
                child.cancel();
                let _ = server.await;
            }
            if stop.is_cancelled() {
                return Ok(());
            }
            rebuild = !died;
            if sleep {
                self.edit(|a| a.phase = HostPhase::Sleeping);
                // No rebuild on a quiet wake. Changes made while asleep are
                // remembered and compiled when the next request arrives.
                rebuild = false;
                while activity.borrow_and_update().elapsed() >= Duration::from_secs(idle) {
                    tokio::select! {
                        _ = stop.cancelled() => return Ok(()),
                        _ = activity.changed() => break,
                        _ = changed.recv() => rebuild = true,
                    }
                }
                rebuild |= changed.try_recv().is_ok();
            } else if died {
                let delay = crate::supervise::on_unexpected_exit(&mut crashes, start.elapsed())
                    .ok_or_else(|| {
                        invalid("server repeatedly exited, automatic restart stopped")
                    })?;
                self.edit(|a| a.phase = HostPhase::Starting);
                tokio::select! {
                    _ = stop.cancelled() => return Ok(()),
                    _ = tokio::time::sleep(delay) => {},
                    _ = changed.recv() => rebuild = true,
                }
            } else {
                crashes = 0;
            }
        }
    }
}

/// The first request wakes the supervisor. No request is replayed and
/// upgrades (including WebSockets) pass through without HTTP rewriting.
async fn relay(listener: TcpListener, run: HostRun) {
    use tokio::io::{AsyncWriteExt, copy_bidirectional};
    let mut requests = tokio::task::JoinSet::new();
    loop {
        let accepted = tokio::select! {
            _ = run.cancel.cancelled() => break,
            Some(_) = requests.join_next() => continue,
            client = listener.accept() => client,
        };
        let Ok((mut client, _)) = accepted else { break };
        if requests.len() >= 256 {
            continue;
        }
        let activity = run.activity.clone();
        let mut upstream = run.upstream.subscribe();
        requests.spawn(async move {
            let mut byte = [0];
            let peek = tokio::time::timeout(Duration::from_secs(10), client.peek(&mut byte));
            if !matches!(peek.await, Ok(Ok(1))) {
                return;
            }
            activity.send_replace(Instant::now());
            let state = tokio::time::timeout(Duration::from_secs(8), async {
                upstream.wait_for(|v| *v != Upstream::Waiting).await.ok().map(|v| *v)
            })
            .await
            .ok()
            .flatten();
            if let Some(Upstream::Ready(port)) = state
                && let Ok(mut target) = TcpStream::connect((LOOPBACK, port)).await
            {
                let transfer = copy_bidirectional(&mut client, &mut target);
                tokio::pin!(transfer);
                // A long response or upgraded connection keeps the app awake.
                while tokio::time::timeout(Duration::from_secs(30), &mut transfer).await.is_err() {
                    activity.send_replace(Instant::now());
                }
                activity.send_replace(Instant::now());
            } else {
                let _ = client
                    .write_all(
                        b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\n\
                      Retry-After: 2\r\nConnection: close\r\n\r\n\
                      Mast: waiting for the dev server. See the project's build output.",
                    )
                    .await;
            }
        });
    }
}

impl Engine {
    async fn wait_worker(&self, op: OperationId) {
        use futures::StreamExt;
        if let Ok(mut rx) = self.operation_events(op) {
            while let Some(event) = rx.next().await {
                if event.kind.is_terminal() {
                    break;
                }
            }
        }
    }
    pub(crate) async fn stop_host_worker(
        &self,
        id: &ProjectId,
        name: &str,
    ) -> Result<(), ErrorInfo> {
        let active =
            self.inner.process_runs.lock().unwrap().get(&(id.0.clone(), name.to_owned())).copied();
        if let Some(op) = active {
            self.cancel(op)?;
            self.wait_worker(op).await;
        }
        Ok(())
    }

    pub(crate) async fn host_worker(
        &self,
        h: &Arc<OpHandle>,
        op: OperationId,
        id: &ProjectId,
        name: &str,
    ) -> Result<(), ErrorInfo> {
        let (_, _, command) = WORKERS
            .iter()
            .find(|(worker, _, _)| *worker == name)
            .ok_or_else(|| invalid("unsupported host worker"))?;
        let _guard = crate::supervise::ProcessRun::register(self, id, name, op)?;
        let run = self
            .inner
            .host_runs
            .lock()
            .unwrap()
            .get(&id.0)
            .cloned()
            .ok_or_else(|| invalid("start the host app first"))?;
        let (framework, dir) = self.native_project(id)?;
        let mut args = argv(framework, command);
        if framework == Framework::LaravelRust && name == "reverb" {
            let dependency = mast_project::laravel_rust_dependency(&dir)
                .ok_or_else(|| invalid("Laravel Rust dependency is missing"))?;
            args.splice(2..2, ["--features".into(), format!("{dependency}/reverb")]);
            // The extra feature makes a different binary under the same name,
            // and Windows will not replace the one the server is running.
            if cfg!(windows) {
                args.splice(2..2, ["--target-dir".into(), "target/reverb".into()]);
            }
        }
        let mut upstream = run.upstream.subscribe();
        run.activity.send_replace(Instant::now());
        let mut failures = 0;
        loop {
            tokio::select! {
                _ = run.cancel.cancelled() => return Ok(()),
                _ = h.cancel.cancelled() => return Err(invalid("cancelled")),
                result = upstream.wait_for(|state| matches!(state, Upstream::Ready(_))) => {
                    result.map_err(internal_err)?;
                }
            }
            let url = self
                .inner
                .state
                .lock()
                .unwrap()
                .projects
                .get(&id.0)
                .and_then(|e| e.summary.app_url.clone())
                .ok_or_else(|| invalid("server stopped"))?;
            let mut env = run.tool_env(&url);
            let mut reverb = None;
            if name == "reverb" {
                let port = run.reverb_port;
                let sock = TcpListener::bind((LOOPBACK, port)).await.map_err(|e| {
                    invalid(format!(
                        "Reverb port {port}: {e}. Set REVERB_SERVER_PORT to a free port."
                    ))
                })?;
                reverb = Some(sock.local_addr().map_err(internal_err)?.port());
                env.push(("REVERB_SERVER_HOST".into(), LOOPBACK.into()));
                env.push(("REVERB_SERVER_PORT".into(), port.to_string()));
            }
            let mark = |running: bool| {
                self.edit_host(id, |a, workers| {
                    if name == "reverb" {
                        a.reverb_port = if running { reverb } else { None };
                    }
                    if let Some(p) = workers.iter_mut().find(|p| p.id == name) {
                        p.running = running;
                    }
                });
                if name == "reverb" {
                    self.hint();
                }
            };
            mark(true);
            let redactor = Redactor::from_env_file(&dir.join(".env"));
            let token = h.cancel.child_token();
            let child = self.stream_child(
                h,
                op,
                &args,
                Some(&dir),
                &env,
                &redactor,
                Duration::from_secs(7 * 86400),
                token.clone(),
            );
            tokio::pin!(child);
            let start = Instant::now();
            let exited = tokio::select! {
                outcome = &mut child => Some(outcome),
                _ = run.cancel.cancelled() => None,
                _ = upstream.changed() => None,
            };
            mark(false);
            if let Some(outcome) = exited {
                outcome?;
                if h.cancel.is_cancelled() {
                    return Err(invalid("cancelled"));
                }
                let delay = crate::supervise::on_unexpected_exit(&mut failures, start.elapsed())
                    .ok_or_else(|| {
                        invalid(format!("{name} repeatedly exited, check its output"))
                    })?;
                tokio::select! {
                    _ = run.cancel.cancelled() => return Ok(()),
                    _ = h.cancel.cancelled() => return Err(invalid("cancelled")),
                    _ = tokio::time::sleep(delay) => {}
                }
            } else {
                token.cancel();
                let _ = child.await;
            }
        }
    }
}
