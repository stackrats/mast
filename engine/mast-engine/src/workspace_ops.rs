//! Workspace orchestration (M6): shared-network wiring, membership
//! mutation, ordered start/stop over the dependency graph with the
//! readiness ladder between layers.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt};
use tokio::sync::mpsc;

use mast_compose::ComposeInvocation;
use mast_contract::{
    CaptureReason, ErrorInfo, FileEditPreview, OperationEventKind, OperationId, PatchEvent,
    ProjectId, ProjectStatus, ServiceHealth, WorkspaceId,
};
use mast_docker::CommandOutcome;
use mast_project::WorkspaceRecord;

use crate::lifecycle::LifecycleVerb;
use crate::ops::{OpHandle, with_output_label};
use crate::{Engine, internal_err, workspace, workspace_summaries};

/// How many members of one workspace step start at once. A step's members
/// never depend on each other, so nothing orders them; but each start is a
/// `docker compose up` or a native build, and a dozen side by side would
/// fight over CPU, disk and the registry rather than finish sooner.
const MAX_CONCURRENT_STARTS: usize = 3;

impl Engine {
    pub(crate) fn network_attach_context(
        &self,
        workspace: &WorkspaceId,
        project: &ProjectId,
    ) -> Result<(String, ComposeInvocation, PathBuf), ErrorInfo> {
        let st = self.inner.state.lock().unwrap();
        let record = st
            .workspaces
            .iter()
            .find(|w| w.id == workspace.0)
            .ok_or(ErrorInfo::NotFound { what: format!("workspace {}", workspace.0) })?;
        if !record.members.iter().any(|m| m.project_id == project.0) {
            return Err(ErrorInfo::InvalidInput {
                message: "project is not a member of this workspace".into(),
            });
        }
        let network = mast_compose::workspace_network_name(&record.name);
        let entry = st
            .projects
            .get(&project.0)
            .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
        let invocation = entry.invocation.clone().ok_or_else(|| ErrorInfo::InvalidInput {
            message: "project not resolved yet".into(),
        })?;
        let file = invocation
            .files
            .first()
            .map(|f| f.path.clone())
            .ok_or(ErrorInfo::Internal { message: "invocation has no files".into() })?;
        Ok((network, invocation, file))
    }

    /// Preview attaching a member's services to the workspace network:
    /// whole-file before/after through the same planner the apply path uses.
    pub async fn network_attach_preview(
        &self,
        workspace: &WorkspaceId,
        project: &ProjectId,
    ) -> Result<FileEditPreview, ErrorInfo> {
        let (network, _invocation, file) = self.network_attach_context(workspace, project)?;
        tokio::task::spawn_blocking(move || {
            let before = std::fs::read_to_string(&file)
                .map_err(internal_err)?;
            let plan = mast_compose::plan_network_attach(&before, &network)
                .map_err(|message| ErrorInfo::InvalidInput { message })?;
            let mut summary: Vec<String> = plan
                .attached_services
                .iter()
                .map(|s| format!("attach service {s} to {network}"))
                .collect();
            for done in &plan.already_attached {
                summary.push(format!("{done} is already attached"));
            }
            for (svc, reason) in &plan.skipped {
                summary.push(format!("skipping {svc}: {reason}"));
            }
            let no_op = plan.edits.is_empty();
            let after = if no_op {
                before.clone()
            } else {
                mast_yaml_edit::apply_all(&before, &plan.edits)
                    .map_err(|e| ErrorInfo::InvalidInput { message: e.to_string() })?
            };
            Ok(FileEditPreview {
                file: file.to_string_lossy().into_owned(),
                before,
                after,
                summary,
                no_op,
            })
        })
        .await
        .map_err(internal_err)?
    }

    pub(crate) fn mutate_workspaces(
        &self,
        mutate: impl FnOnce(&mut Vec<WorkspaceRecord>),
    ) -> Result<(), ErrorInfo> {
        let records = self.with_state(|st, events| {
            mutate(&mut st.workspaces);
            events.push(PatchEvent::WorkspacesChanged { workspaces: workspace_summaries(st) });
            st.workspaces.clone()
        });
        self.inner
            .deps
            .store
            .save_workspaces(&records)
            .map_err(internal_err)
    }

    /// Ordered workspace lifecycle. Up walks the dependency graph's layers
    /// ("steps"): a step's members start side by side, at most
    /// [`MAX_CONCURRENT_STARTS`] at once, and the next step waits until the
    /// ones that came up are Ready. A failed member skips only the members
    /// that depend on it; the rest still start. Stop goes one member at a
    /// time in reverse order and ends at the first failure. Holds every
    /// member's operation lock for the duration.
    pub(crate) async fn run_workspace(
        &self,
        handle: &Arc<OpHandle>,
        op_id: OperationId,
        ws_id: &WorkspaceId,
        verb: LifecycleVerb,
    ) -> Result<(), ErrorInfo> {
        let (record, graph) = {
            let st = self.inner.state.lock().unwrap();
            let record = st
                .workspaces
                .iter()
                .find(|w| w.id == ws_id.0)
                .cloned()
                .ok_or(ErrorInfo::NotFound { what: format!("workspace {}", ws_id.0) })?;
            let graph: Vec<(String, Vec<String>)> = record
                .members
                .iter()
                .map(|m| (m.project_id.clone(), m.depends_on.clone()))
                .collect();
            (record, graph)
        };
        let mut layers = workspace::topo_layers(&graph)
            .map_err(|e| ErrorInfo::InvalidInput { message: e })?;
        if verb == LifecycleVerb::Stop {
            layers.reverse();
        }

        // The shared network is external:true in compose files — Mast owns
        // its lifecycle. Create it (idempotently) before members come up.
        if verb == LifecycleVerb::Up
            && record.members.iter().any(|m| !self.is_host(&ProjectId(m.project_id.clone())))
        {
            let network = mast_compose::workspace_network_name(&record.name);
            let argv: Vec<String> =
                ["docker", "network", "create", "--driver", "bridge", network.as_str()]
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
            match mast_docker::run_command(&argv, None, &[], Duration::from_secs(20), 64 * 1024)
                .await
            {
                Ok(out) if out.success() => {
                    self.emit_op(
                        handle,
                        op_id,
                        OperationEventKind::Output {
                            line: format!("created shared network {network}"),
                            stderr: false,
                        },
                    );
                }
                Ok(out) if out.stderr.contains("already exists") => {}
                Ok(out) => tracing::warn!("network create: {}", out.stderr.trim()),
                Err(e) => tracing::warn!("network create failed: {e}"),
            }
        }

        // Take every member's lock up front — all or Conflict.
        let member_ids: Vec<String> =
            record.members.iter().map(|m| m.project_id.clone()).collect();
        {
            let mut busy = self.inner.busy_projects.lock().unwrap();
            if let Some(taken) = member_ids.iter().find(|m| busy.contains(*m)) {
                return Err(ErrorInfo::Conflict {
                    message: format!("an operation is already running on {taken}"),
                });
            }
            for member in &member_ids {
                busy.insert(member.clone());
            }
        }
        let release = |engine: &Engine| {
            let mut busy = engine.inner.busy_projects.lock().unwrap();
            for member in &member_ids {
                busy.remove(member);
            }
        };

        let result = self.run_workspace_layers(handle, op_id, &layers, &graph, verb).await;
        release(self);
        self.hint();
        result
    }

    async fn run_workspace_layers(
        &self,
        handle: &Arc<OpHandle>,
        op_id: OperationId,
        layers: &[Vec<String>],
        graph: &[(String, Vec<String>)],
        verb: LifecycleVerb,
    ) -> Result<(), ErrorInfo> {
        if verb != LifecycleVerb::Up {
            // One member at a time, the last step first; the first failure
            // ends the run.
            for member in layers.iter().flatten() {
                let name = self.member_name(member);
                self.emit_op(
                    handle,
                    op_id,
                    OperationEventKind::Output {
                        line: format!("[{name}] {}…", verb.label()),
                        stderr: false,
                    },
                );
                let result =
                    self.run_workspace_member(handle, op_id, member, &name, verb, None).await;
                self.hint();
                if let Err(MemberError::Cancelled(error) | MemberError::Failed { error, .. }) =
                    result
                {
                    return Err(error);
                }
            }
            return Ok(());
        }
        // On the way up a failure is recorded and the run carries on: only
        // members that need a failed (or skipped) one are left alone.
        let mut failures: Vec<String> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        let mut down: BTreeSet<String> = BTreeSet::new();
        for (layer_index, layer) in layers.iter().enumerate() {
            // Steps run in order, so every dependency's fate is already
            // known — a skipped one is in `down` too, which carries the skip
            // down the chain. (A step's members never depend on each other.)
            let mut runnable: Vec<(String, String)> = Vec::new();
            for member in layer {
                let name = self.member_name(member);
                let waits_on: Vec<String> = graph
                    .iter()
                    .find(|(id, _)| id == member)
                    .map(|(_, deps)| {
                        deps.iter()
                            .filter(|d| down.contains(*d))
                            .map(|d| self.member_name(d))
                            .collect()
                    })
                    .unwrap_or_default();
                if waits_on.is_empty() {
                    runnable.push((member.clone(), name));
                    continue;
                }
                self.emit_op(
                    handle,
                    op_id,
                    OperationEventKind::Output {
                        line: format!("[{name}] not started — waits on {}", waits_on.join(", ")),
                        stderr: false,
                    },
                );
                skipped.push(name);
                down.insert(member.clone());
            }

            let outcomes = self.start_workspace_step(handle, op_id, &runnable).await;
            // A cancel stops everything, whatever the members said — unless
            // it came too late to stop any of them.
            if handle.cancel.is_cancelled() && outcomes.iter().any(|o| !matches!(o, Some(Ok(())))) {
                let error = outcomes.into_iter().flatten().find_map(Result::err).map(|e| match e {
                    MemberError::Cancelled(error) | MemberError::Failed { error, .. } => error,
                });
                return Err(error.unwrap_or(ErrorInfo::Internal { message: "cancelled".into() }));
            }
            // Recorded in the step's order, whichever finished first.
            let mut started: Vec<(&String, &String)> = Vec::new();
            for ((member, name), outcome) in runnable.iter().zip(outcomes) {
                match outcome {
                    // A native start has already waited for its listener:
                    // only compose members are worth waiting on.
                    Some(Ok(())) if !self.is_host(&ProjectId(member.clone())) => {
                        started.push((member, name));
                    }
                    Some(Ok(())) | None => {}
                    Some(Err(MemberError::Cancelled(error))) => return Err(error),
                    Some(Err(MemberError::Failed { detail, .. })) => {
                        failures.push(format!("{name} {detail}"));
                        down.insert(member.clone());
                    }
                }
            }

            // Between steps: wait for what started to be Ready before
            // dependents start — for all of it at once, so a step with
            // several slow members costs one ready_timeout, not one each.
            if layer_index < layers.len() - 1 && !started.is_empty() {
                let waits = started.iter().map(|(member, name)| async move {
                    let outcome = self.wait_ready(member, name, handle, op_id).await;
                    let line = match &outcome {
                        Ok(()) => Some((format!("[{name}] ready"), false)),
                        Err(_) if handle.cancel.is_cancelled() => None,
                        Err(e) => Some((format!("[{name}] {e}"), true)),
                    };
                    if let Some((line, stderr)) = line {
                        self.emit_op(handle, op_id, OperationEventKind::Output { line, stderr });
                    }
                    outcome
                });
                let outcomes = futures::future::join_all(waits).await;
                for ((member, name), outcome) in started.iter().zip(outcomes) {
                    match outcome {
                        Ok(()) => {}
                        Err(e) if handle.cancel.is_cancelled() => {
                            return Err(ErrorInfo::Internal { message: format!("{name}: {e}") });
                        }
                        Err(e) => {
                            failures.push(format!("{name} {e}"));
                            down.insert((*member).clone());
                        }
                    }
                }
            }
        }
        if failures.is_empty() {
            return Ok(());
        }
        let mut message = failures.join("; ");
        if !skipped.is_empty() {
            message.push_str(&format!("; not started: {}", skipped.join(", ")));
        }
        Err(ErrorInfo::Internal { message })
    }

    /// Start one step's members side by side: at most
    /// [`MAX_CONCURRENT_STARTS`] at once, launched in the step's order.
    /// Returns each member's outcome in that order — `None` for one a cancel
    /// kept from launching. After a cancel nothing more launches, and the
    /// members already starting stop on the same token.
    ///
    /// Host ports. When members started one at a time, an earlier member's
    /// ports were already bound when a later one's preflight checked them,
    /// which is how two members that publish the same port got separated:
    /// the later one moved. Side by side, that has to be arranged:
    ///
    /// - Members whose ports clash ([`MemberPorts::clash`]) never run
    ///   together. The later one waits for the earlier one to finish
    ///   starting, so its preflight finds the port bound and moves off it,
    ///   exactly as before — and if the port cannot be moved, it is still
    ///   the later member that fails. Members whose ports don't clash, the
    ///   usual case, are not held back; and once a move is in `.env` the
    ///   next run's members no longer clash at all.
    /// - Preflights take turns, and each records its moves at once
    ///   ([`Engine::remap_conflicting_ports`]). Two members pushed off
    ///   different ports by something outside the workspace would otherwise
    ///   both pick the same free one.
    async fn start_workspace_step(
        &self,
        handle: &Arc<OpHandle>,
        op_id: OperationId,
        members: &[(String, String)],
    ) -> Vec<Option<Result<(), MemberError>>> {
        let ports: Vec<MemberPorts> = members.iter().map(|(id, _)| self.member_ports(id)).collect();
        let preflight = &tokio::sync::Mutex::new(());
        let mut outcomes: Vec<Option<Result<(), MemberError>>> =
            members.iter().map(|_| None).collect();
        let mut waiting: Vec<usize> = (0..members.len()).collect();
        let mut running = FuturesUnordered::new();
        loop {
            while running.len() < MAX_CONCURRENT_STARTS && !handle.cancel.is_cancelled() {
                // The first waiting member no unfinished earlier one clashes
                // with.
                let Some(at) = waiting.iter().position(|&i| {
                    (0..i).all(|j| outcomes[j].is_some() || !ports[i].clash(&ports[j]))
                }) else {
                    break;
                };
                let i = waiting.remove(at);
                let (member, name) = &members[i];
                let line = format!("[{name}] start…");
                self.emit_op(handle, op_id, OperationEventKind::Output { line, stderr: false });
                running.push(async move {
                    let outcome = self
                        .run_workspace_member(
                            handle,
                            op_id,
                            member,
                            name,
                            LifecycleVerb::Up,
                            Some(preflight),
                        )
                        .await;
                    (i, outcome)
                });
            }
            let Some((i, outcome)) = running.next().await else { break };
            self.hint();
            if let Err(MemberError::Failed { detail, .. }) = &outcome
                && !handle.cancel.is_cancelled()
            {
                let name = &members[i].1;
                self.emit_op(
                    handle,
                    op_id,
                    OperationEventKind::Output { line: format!("[{name}] {detail}"), stderr: true },
                );
            }
            outcomes[i] = Some(outcome);
        }
        outcomes
    }

    /// A member's name in the run's output: its project's, or its id once
    /// the project is gone.
    fn member_name(&self, id: &str) -> String {
        let st = self.inner.state.lock().unwrap();
        st.projects.get(id).map(|e| e.summary.name.clone()).unwrap_or_else(|| id.to_string())
    }

    /// The host ports `member` takes when it starts. A compose member's are
    /// the ones its resolved model publishes — unresolved, the ones its
    /// `.env` names. A native member's are its sidecars' (when compose runs
    /// any), plus the loopback ports its server asks for first.
    fn member_ports(&self, member: &str) -> MemberPorts {
        let (fixed, native_env) = {
            let st = self.inner.state.lock().unwrap();
            let Some(entry) = st.projects.get(member) else {
                return MemberPorts::default();
            };
            let native = entry.summary.host_app.is_some();
            let fixed: BTreeSet<u16> = match &entry.model {
                Some(model) => {
                    model.services.iter().flat_map(|s| s.published_ports.iter().copied()).collect()
                }
                // A native app's `.env` ports are not published by anyone.
                None if native => BTreeSet::new(),
                None => entry.host_ports.iter().map(|(_, port)| *port).collect(),
            };
            (fixed, native.then(|| entry.record.path.join(".env")))
        };
        let flexible = native_env
            .map(|env| {
                let (server, reverb) =
                    crate::host::preferred_ports(&mast_compose::parse_env_file(&env));
                BTreeSet::from([server, reverb])
            })
            .unwrap_or_default();
        MemberPorts { fixed, flexible }
    }

    /// One member's verb within a workspace run. `preflight` is the step's
    /// turn for the host-port preflight (see
    /// [`Engine::start_workspace_step`]); Stop has none.
    async fn run_workspace_member(
        &self,
        handle: &Arc<OpHandle>,
        op_id: OperationId,
        member: &str,
        name: &str,
        verb: LifecycleVerb,
        preflight: Option<&tokio::sync::Mutex<()>>,
    ) -> Result<(), MemberError> {
        let project = ProjectId(member.to_string());
        if self.is_host(&project) {
            // Attribute the native lifecycle's lines the way the compose
            // forwarder below does. The label is this member's alone, while
            // the step's other members start beside it.
            let result = with_output_label(
                op_id,
                format!("[{name}] "),
                self.host_lifecycle(handle, op_id, &project, verb),
            )
            .await;
            return result.map_err(|error| MemberError::Failed {
                detail: format!("{} failed: {}", verb.label(), bare_message(&error)),
                error,
            });
        }
        let (invocation, redactor) = {
            let st = self.inner.state.lock().unwrap();
            let entry = st.projects.get(member).ok_or_else(|| MemberError::Failed {
                error: ErrorInfo::NotFound { what: format!("project {member}") },
                detail: "is no longer a project".into(),
            })?;
            let invocation = entry.invocation.clone().ok_or_else(|| MemberError::Failed {
                error: ErrorInfo::InvalidInput { message: format!("{name} is not resolved") },
                detail: "is not resolved".into(),
            })?;
            (invocation, entry.redactor.clone())
        };
        // An earlier member that publishes one of these ports has finished
        // starting by now, so the port is bound and this check moves off
        // it; and the step's preflights take turns, so a move made beside
        // this one is already recorded. See start_workspace_step.
        if verb == LifecycleVerb::Up {
            let _turn = match preflight {
                Some(turn) => Some(turn.lock().await),
                None => None,
            };
            self.preflight_ports(handle, op_id, &project, &format!("[{name}] ")).await;
        }
        // Stopping a whole workspace is the same evidence-destroying
        // moment as stopping one project, and members go down in
        // dependency order — so the one that failed first is often
        // the one whose log matters.
        if verb == LifecycleVerb::Stop {
            let requests = self.capture_requests_for_project(
                &project,
                CaptureReason::Teardown { verb: verb.label().to_string() },
            );
            for request in requests {
                self.run_capture(request).await;
            }
        }
        let (line_tx, mut line_rx) = mpsc::channel::<mast_docker::OutputLine>(256);
        let forwarder = {
            let engine = self.clone();
            let handle = handle.clone();
            let redactor = redactor.clone();
            let prefix = name.to_string();
            tokio::spawn(async move {
                while let Some(line) = line_rx.recv().await {
                    engine.emit_op(
                        &handle,
                        op_id,
                        OperationEventKind::Output {
                            line: format!("[{prefix}] {}", redactor.redact(&line.line)),
                            stderr: line.stderr,
                        },
                    );
                }
            })
        };
        let result = self
            .inner
            .deps
            .runner
            .run(&invocation, verb, None, line_tx, handle.cancel.clone())
            .await;
        let _ = forwarder.await;
        match result {
            Ok(CommandOutcome::Exited(0)) => Ok(()),
            Ok(CommandOutcome::Exited(code)) => {
                let detail = format!("{} failed (exit {code})", verb.label());
                Err(MemberError::Failed {
                    error: ErrorInfo::Internal { message: format!("{name} {detail}") },
                    detail,
                })
            }
            Ok(CommandOutcome::Cancelled) => Err(MemberError::Cancelled(ErrorInfo::Internal {
                message: format!("cancelled during {name}"),
            })),
            Err(e) => {
                let e = redactor.redact(&e);
                Err(MemberError::Failed {
                    error: ErrorInfo::Internal { message: format!("{name}: {e}") },
                    detail: format!("{} failed: {e}", verb.label()),
                })
            }
        }
    }

    /// Readiness ladder (plan §7): compose healthcheck when present → Laravel
    /// HTTP `/up` on the host-published APP_PORT → stable-running grace.
    /// (Explicit per-project overrides and TCP-on-selected-port arrive with
    /// probe configuration.)
    async fn wait_ready(
        &self,
        project_id: &str,
        name: &str,
        handle: &OpHandle,
        op_id: OperationId,
    ) -> Result<(), String> {
        let deadline = std::time::Instant::now() + self.inner.config.ready_timeout;
        let grace = self.inner.config.ready_grace;
        let mut announced: Option<&'static str> = None;
        let mut announce = |engine: &Engine, mode: &'static str| {
            if announced != Some(mode) {
                announced = Some(mode);
                engine.emit_op(
                    handle,
                    op_id,
                    OperationEventKind::Output {
                        line: format!("[{name}] waiting for readiness ({mode})…"),
                        stderr: false,
                    },
                );
            }
        };
        let mut http_absent = false;
        let mut running_since: Option<std::time::Instant> = None;

        loop {
            if handle.cancel.is_cancelled() {
                return Err("cancelled".into());
            }
            let (running, healthchecked, healthy, app_port) = {
                let st = self.inner.state.lock().unwrap();
                match st.projects.get(project_id) {
                    Some(e) => (
                        e.summary.status == ProjectStatus::Running,
                        e.summary.services.iter().any(|s| s.health != ServiceHealth::Unknown),
                        !e.summary.services.iter().any(|s| {
                            matches!(s.health, ServiceHealth::Unhealthy | ServiceHealth::Starting)
                        }),
                        e.app_port,
                    ),
                    None => return Err("project disappeared".into()),
                }
            };

            if running {
                if healthchecked {
                    announce(self, "compose healthcheck");
                    if healthy {
                        return Ok(());
                    }
                } else if let Some(port) = app_port
                    && !http_absent
                {
                    announce(self, "http /up");
                    match probe_http_up(port).await {
                        UpProbe::Ready => return Ok(()),
                        UpProbe::NotReady => {}
                        UpProbe::EndpointAbsent => {
                            http_absent = true;
                            self.emit_op(
                                handle,
                                op_id,
                                OperationEventKind::Output {
                                    line: format!(
                                        "[{name}] /up not served — falling back to \
                                         stable-running grace"
                                    ),
                                    stderr: false,
                                },
                            );
                        }
                    }
                } else {
                    announce(self, "stable-running grace");
                    match running_since {
                        Some(since) if since.elapsed() >= grace => return Ok(()),
                        Some(_) => {}
                        None => running_since = Some(std::time::Instant::now()),
                    }
                }
            } else {
                running_since = None;
            }

            if std::time::Instant::now() >= deadline {
                // The whole workspace start is about to fail on this member,
                // and the reason is in its output. Nobody was tailing it —
                // that is precisely why the timeout is so opaque today.
                self.capture_stalled_services(project_id).await;
                return Err("did not become ready in time".into());
            }
            self.hint();
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

/// Why one member of a workspace run did not finish its verb.
enum MemberError {
    /// The operation was cancelled: the whole run stops here.
    Cancelled(ErrorInfo),
    /// This member failed. `error` is what a Stop run ends with; `detail`
    /// ("start failed (exit 1)") follows the member's name in an Up run's
    /// output line and closing summary.
    Failed { error: ErrorInfo, detail: String },
}

/// Host ports a workspace member takes when it starts
/// ([`Engine::member_ports`]).
#[derive(Default)]
struct MemberPorts {
    /// Ports compose publishes: the start fails when something else holds
    /// one. (A preflight moves a member off a port that is already bound —
    /// only one already bound.)
    fixed: BTreeSet<u16>,
    /// Ports a native server asks for first, taking any free one instead.
    flexible: BTreeSet<u16>,
}

impl MemberPorts {
    /// Would these two race for a port if they started side by side? Two
    /// flexible claims never do: whichever binds second moves on its own.
    fn clash(&self, other: &MemberPorts) -> bool {
        !self.fixed.is_disjoint(&other.fixed)
            || !self.fixed.is_disjoint(&other.flexible)
            || !self.flexible.is_disjoint(&other.fixed)
    }
}

/// An error's message without its Display category ("invalid input: …").
fn bare_message(error: &ErrorInfo) -> String {
    match error {
        ErrorInfo::Internal { message }
        | ErrorInfo::InvalidInput { message }
        | ErrorInfo::Conflict { message } => message.clone(),
        other => other.to_string(),
    }
}

enum UpProbe {
    Ready,
    NotReady,
    /// 404/405 — no health endpoint on this app; fall back to grace.
    EndpointAbsent,
}

/// Minimal HTTP GET /up against the host-published port. No HTTP client
/// dependency — we control both ends of a two-line request.
async fn probe_http_up(port: u16) -> UpProbe {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(Ok(mut stream)) = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    else {
        return UpProbe::NotReady;
    };
    let request =
        format!("GET /up HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).await.is_err() {
        return UpProbe::NotReady;
    }
    let mut buf = [0u8; 128];
    let n = match tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => n,
        _ => return UpProbe::NotReady,
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    match head.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()) {
        Some(status) if (200..300).contains(&status) => UpProbe::Ready,
        Some(404 | 405) => UpProbe::EndpointAbsent,
        _ => UpProbe::NotReady,
    }
}
