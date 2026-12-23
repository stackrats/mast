//! Cancellable-operation machinery (carried over from M1): every mutation
//! runs as a tracked operation with a replayable event history, and the
//! generic streamed-subprocess runner feeds command output into that history.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use mast_contract::{ErrorInfo, OperationEvent, OperationEventKind, OperationId};
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::{Engine, Redactor};

pub(crate) struct OpHandle {
    pub(crate) cancel: CancellationToken,
    /// Project ownership survives dispatch so removing a project can stop its
    /// managed commands before dropping it from the dashboard.
    pub(crate) project: Mutex<Option<mast_contract::ProjectId>>,
    /// Remote cleanup can fail after cancellation was requested. That is a
    /// failure, not confirmation that the command has stopped.
    pub(crate) cancel_failed: AtomicBool,
    /// Full history so late subscribers replay from the first event.
    pub(crate) events: Mutex<Vec<OperationEvent>>,
    pub(crate) events_tx: broadcast::Sender<(usize, OperationEvent)>,
    /// Error signatures spotted in this operation's output (first-seen
    /// order, deduped), with the line that matched — some signatures carry
    /// their repair argument in it (the missing network's name). A failing
    /// operation ends with their explanations, so the known failure waves —
    /// GPG outages, port squatters, version-locked volumes — read as
    /// sentences instead of scrollback.
    pub(crate) signatures: Mutex<Vec<(&'static mast_diagnostics::ErrorSignature, String)>>,
    /// Set while this operation runs a host command: its output is read
    /// for the port it announces (project, command name).
    pub(crate) announces: Mutex<Option<(mast_contract::ProjectId, String)>>,
}

tokio::task_local! {
    /// Set while a workspace run drives a host-run member: the operation and
    /// the label ("[name] ") prefixed to each of its output lines, so they
    /// read like a compose member's. Per member rather than per operation —
    /// the members of one workspace step start side by side, so a single
    /// slot on the handle would hand one member's label to another's lines.
    static OUTPUT_LABEL: (OperationId, String);
}

/// Run `fut` with every output line it emits on `op` prefixed with `label`.
/// The label holds while `fut` is polled, wherever that happens — inside a
/// `FuturesUnordered` next to other members' futures included — but not in a
/// task `fut` spawns: see [`keep_output_label`].
pub(crate) async fn with_output_label<F: std::future::Future>(
    op: OperationId,
    label: String,
    fut: F,
) -> F::Output {
    OUTPUT_LABEL.scope((op, label), fut).await
}

/// `fut`, still under the output label it was created under (if any) when
/// it runs on another task. Task-locals do not cross `tokio::spawn`, so a
/// forwarder spawned for a labelled member's command is wrapped in this.
pub(crate) fn keep_output_label<F: std::future::Future>(
    fut: F,
) -> impl std::future::Future<Output = F::Output> {
    let label = OUTPUT_LABEL.try_with(Clone::clone).ok();
    async move {
        match label {
            Some(label) => OUTPUT_LABEL.scope(label, fut).await,
            None => fut.await,
        }
    }
}

impl Engine {
    pub(crate) fn new_operation(&self) -> (OperationId, Arc<OpHandle>) {
        let id = OperationId(self.inner.next_op.fetch_add(1, Ordering::Relaxed) + 1);
        let (events_tx, _) = broadcast::channel(64);
        let handle = Arc::new(OpHandle {
            cancel: CancellationToken::new(),
            project: Mutex::new(None),
            cancel_failed: AtomicBool::new(false),
            events: Mutex::new(Vec::new()),
            events_tx,
            signatures: Mutex::new(Vec::new()),
            announces: Mutex::new(None),
        });
        self.inner.ops.lock().unwrap().insert(id.0, handle.clone());
        (id, handle)
    }

    pub(crate) fn emit_op(&self, handle: &OpHandle, id: OperationId, kind: OperationEventKind) {
        // Only this operation's lines: a labelled member may dispatch another
        // operation, whose output is its own.
        let label =
            OUTPUT_LABEL.try_with(|(op, label)| (*op == id).then(|| label.clone())).ok().flatten();
        let kind = match (kind, label) {
            (OperationEventKind::Output { line, stderr }, Some(label)) => {
                OperationEventKind::Output { line: format!("{label}{line}"), stderr }
            }
            (kind, _) => kind,
        };
        // Only a host command's lines are read for a port — a build's
        // thousands of lines are not worth parsing for one.
        if let OperationEventKind::Output { line, .. } = &kind
            && let Some((project, command)) = handle.announces.lock().unwrap().clone()
            && let Some(port) = crate::command_https::announced_port(line)
        {
            self.note_command_port(&project, &command, port);
        }
        if let OperationEventKind::Output { line, .. } = &kind
            && let Some(sig) = mast_diagnostics::classify_line(line)
        {
            let mut seen = handle.signatures.lock().unwrap();
            if !seen.iter().any(|(s, _)| s.id == sig.id) {
                seen.push((sig, line.clone()));
            }
        }
        let event = OperationEvent { operation: id, kind };
        // Push + broadcast under the history lock so index order is total.
        let mut events = handle.events.lock().unwrap();
        let index = events.len();
        events.push(event.clone());
        let _ = handle.events_tx.send((index, event));
    }

    /// Run `work` as a tracked operation: Started → (work) → Completed/Failed.
    ///
    /// Commands spawned inside `work` are attributed to the action that
    /// dispatched it (M9 history) via the context registered in `dispatch`.
    pub(crate) fn spawn_operation<F>(&self, id: OperationId, handle: Arc<OpHandle>, work: F)
    where
        F: std::future::Future<Output = Result<(), ErrorInfo>> + Send + 'static,
    {
        let engine = self.clone();
        let context = self.inner.op_contexts.lock().unwrap().remove(&id.0);
        let project = context.as_ref().and_then(|c| c.project.clone());
        tokio::spawn(async move {
            engine.emit_op(&handle, id, OperationEventKind::Started);
            let work = async move {
                match context {
                    Some(context) => crate::history::with_context(context, work).await,
                    None => work.await,
                }
            };
            match work.await {
                Ok(()) => engine.emit_op(&handle, id, OperationEventKind::Completed),
                // A cancelled command comes back as an error. Report it as the
                // cancellation it was — otherwise every cancel reads as
                // "internal error: cancelled".
                Err(_) if handle.cancel.is_cancelled()
                    && !handle.cancel_failed.load(Ordering::Relaxed) => {
                    engine.emit_op(&handle, id, OperationEventKind::Cancelled)
                }
                Err(e) => {
                    engine.flush_signature_explanations(&handle, id, project.as_ref());
                    engine.emit_op(&handle, id, OperationEventKind::Failed { error: e.to_string() })
                }
            }
        });
    }

    /// Emit the explanations owed for this operation's matched error
    /// signatures (see [`Self::emit_op`]) — called just before a Failed
    /// terminal event, from every path that emits one. When a signature maps
    /// to a repair and the operation belongs to a project, a FixAvailable
    /// event follows, powering the failure's Fix button (the repair's
    /// preview spells out exactly what would change before anything does).
    pub(crate) fn flush_signature_explanations(
        &self,
        handle: &OpHandle,
        id: OperationId,
        project: Option<&mast_contract::ProjectId>,
    ) {
        let matched: Vec<_> =
            handle.signatures.lock().unwrap().iter().take(3).cloned().collect();
        for (sig, line) in matched {
            self.emit_op(
                handle,
                id,
                OperationEventKind::Output {
                    line: format!("likely cause: {}", sig.explanation),
                    stderr: false,
                },
            );
            self.emit_op(
                handle,
                id,
                OperationEventKind::Output { line: format!("  fix: {}", sig.advice), stderr: false },
            );
            if let (Some(project), Some(repair)) = (project, sig.repair) {
                let arg = mast_diagnostics::signatures::extract_repair_arg(sig, &line);
                if let Some(spec) = mast_diagnostics::repair_spec(repair, arg.as_deref()) {
                    self.emit_op(
                        handle,
                        id,
                        OperationEventKind::FixAvailable {
                            repair: crate::diagnostics::offer_to_contract(spec),
                            project: project.clone(),
                        },
                    );
                }
            }
        }
    }

    /// Progress/cancellation exerciser; touches no state.
    pub(crate) fn run_fake_operation(&self, id: OperationId, handle: Arc<OpHandle>) {
        let engine = self.clone();
        tokio::spawn(async move {
            engine.emit_op(&handle, id, OperationEventKind::Started);
            for percent in (0..=100u8).step_by(10) {
                tokio::select! {
                    _ = handle.cancel.cancelled() => {
                        engine.emit_op(&handle, id, OperationEventKind::Cancelled);
                        return;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(120)) => {
                        engine.emit_op(&handle, id, OperationEventKind::Progress {
                            percent,
                            message: format!("fake startup {percent}%"),
                        });
                    }
                }
            }
            engine.emit_op(&handle, id, OperationEventKind::Completed);
        });
    }

    /// Replays the operation's history from its first event, then follows live
    /// until a terminal event.
    pub fn operation_events(
        &self,
        id: OperationId,
    ) -> Result<BoxStream<'static, OperationEvent>, ErrorInfo> {
        let handle = self
            .inner
            .ops
            .lock()
            .unwrap()
            .get(&id.0)
            .cloned()
            .ok_or(ErrorInfo::NotFound { what: format!("operation {}", id.0) })?;
        let live_rx = handle.events_tx.subscribe();
        let past: Vec<OperationEvent> = handle.events.lock().unwrap().clone();

        let (tx, out_rx) = mpsc::channel::<OperationEvent>(64);
        tokio::spawn(async move {
            let skip = past.len();
            let mut done = false;
            for event in past {
                done = event.kind.is_terminal();
                if tx.send(event).await.is_err() {
                    return;
                }
            }
            if done {
                return;
            }
            let mut live_rx = live_rx;
            loop {
                match live_rx.recv().await {
                    Ok((index, event)) => {
                        if index < skip {
                            continue; // already replayed from history
                        }
                        let terminal = event.kind.is_terminal();
                        if tx.send(event).await.is_err() {
                            return;
                        }
                        if terminal {
                            return;
                        }
                    }
                    // Op event volumes are tiny; treat lag/close as end-of-stream.
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        });

        Ok(futures::stream::unfold(out_rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }

    pub fn cancel(&self, id: OperationId) -> Result<(), ErrorInfo> {
        let ops = self.inner.ops.lock().unwrap();
        let handle =
            ops.get(&id.0).ok_or(ErrorInfo::NotFound { what: format!("operation {}", id.0) })?;
        handle.cancel.cancel();
        Ok(())
    }

    /// Run one subprocess streamed into the operation's output, honoring
    /// cancellation (same process-group semantics as lifecycle ops). Shared by
    /// repairs, project commands, app processes, and project creation.
    pub(crate) async fn run_streamed_command(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        argv: &[String],
        cwd: Option<&Path>,
        redactor: &Redactor,
        budget: impl Into<mast_docker::StreamBudget>,
    ) -> Result<(), ErrorInfo> {
        self.run_streamed_command_env(handle, op, argv, cwd, &[], redactor, budget).await
    }

    /// [`Self::run_streamed_command`] with an env overlay on the child —
    /// for invocations that need e.g. `SAIL_SKIP_CHECKS=1` without putting
    /// it on the argv.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_streamed_command_env(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        argv: &[String],
        cwd: Option<&Path>,
        env_overlay: &[(String, String)],
        redactor: &Redactor,
        budget: impl Into<mast_docker::StreamBudget>,
    ) -> Result<(), ErrorInfo> {
        let outcome = self
            .stream_child(handle, op, argv, cwd, env_overlay, redactor, budget, handle.cancel.clone())
            .await?;
        match outcome {
            mast_docker::CommandOutcome::Exited(0) => Ok(()),
            mast_docker::CommandOutcome::Exited(code) => Err(ErrorInfo::Internal {
                message: format!(
                    "{} exited with status {code}",
                    argv.first().cloned().unwrap_or_default()
                ),
            }),
            mast_docker::CommandOutcome::Cancelled => {
                Err(ErrorInfo::Internal { message: "cancelled".into() })
            }
        }
    }

    /// One child subprocess streamed into the operation's output, returning
    /// the raw outcome. `cancel` decides which token kills it — normally the
    /// operation's own, but a supervisor ([`Engine::supervise_command`])
    /// passes a per-run child token so it can restart the child without
    /// ending the operation.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn stream_child(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        argv: &[String],
        cwd: Option<&Path>,
        env_overlay: &[(String, String)],
        redactor: &Redactor,
        budget: impl Into<mast_docker::StreamBudget>,
        cancel: CancellationToken,
    ) -> Result<mast_docker::CommandOutcome, ErrorInfo> {
        let (line_tx, mut line_rx) = mpsc::channel::<mast_docker::OutputLine>(256);
        let forwarder = {
            let engine = self.clone();
            let handle = handle.clone();
            let redactor = redactor.clone();
            // A workspace's native member runs its compose sidecars through
            // here: their lines are the member's too.
            tokio::spawn(keep_output_label(async move {
                while let Some(line) = line_rx.recv().await {
                    engine.emit_op(
                        &handle,
                        op,
                        OperationEventKind::Output {
                            line: redactor.redact(&line.line),
                            stderr: line.stderr,
                        },
                    );
                }
            }))
        };
        let result = mast_docker::run_streaming(
            argv,
            cwd,
            env_overlay,
            line_tx,
            cancel,
            budget,
            Duration::from_secs(8),
        )
        .await;
        // The process has exited: forward what it wrote, but only for a
        // moment. The forwarder ends when every holder of the output pipes
        // has closed them, and a background process the command left behind
        // inherits them — waiting on it would hold the operation open for as
        // long as that process runs. Its later output belongs to no
        // operation, so it is dropped.
        let mut forwarder = forwarder;
        if tokio::time::timeout(Duration::from_secs(2), &mut forwarder).await.is_err() {
            forwarder.abort();
        }
        result.map_err(|e| ErrorInfo::Internal { message: redactor.redact(&e.to_string()) })
    }
}
