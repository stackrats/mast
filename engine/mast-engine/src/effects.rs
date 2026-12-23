//! Effect loops: everything with I/O lives here, outside the state-owning
//! core. Inputs are hints, inspection is truth (plan §3): docker events and
//! file changes only schedule a reconcile; the reconcile re-inspects and
//! diffs fresh observations into minimal patches.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use mast_contract::{DiscoveredProject, DockerStatus, DockerUnavailable, PatchEvent, ServiceState};
use mast_docker::{
    BollardAdapter, CommandError, ContainerObservation, DockerError, RuntimeAdapter,
    resolve_endpoint,
};
use tokio::sync::mpsc;

use crate::{Engine, RuntimeConnector, derive_status, map_container_state, map_health};

/// Production connector: ADR-0002 endpoint resolution + bollard, verified
/// with a ping before being handed to the engine.
pub struct RealConnector;

#[async_trait::async_trait]
impl RuntimeConnector for RealConnector {
    async fn connect(&self) -> Result<(Arc<dyn RuntimeAdapter>, DockerStatus), DockerError> {
        let endpoint = resolve_endpoint().await?;
        let adapter =
            BollardAdapter::connect(&endpoint).map_err(|e| at_endpoint(e, &endpoint.host))?;
        adapter.ping().await.map_err(|e| at_endpoint(e, &endpoint.host))?;
        let status = DockerStatus {
            available: true,
            context_name: Some(endpoint.context_name.clone()),
            endpoint: Some(endpoint.host.clone()),
            error: None,
            reason: None,
        };
        Ok((Arc::new(adapter), status))
    }
}

pub(crate) fn start(engine: Engine) {
    let (hint_tx, hint_rx) = mpsc::channel::<()>(64);
    *engine.inner.hint_tx.lock().unwrap() = Some(hint_tx.clone());
    tokio::spawn(docker_loop(engine.clone()));
    tokio::spawn(file_watcher_loop(engine.clone(), hint_tx));
    tokio::spawn(reconcile_loop(engine, hint_rx));
}

/// Maintain the daemon connection: resolve → connect → stream events (each
/// event is a hint); on stream end or failure, mark unavailable and retry
/// with backoff. Reconnect triggers a full reconcile (resync after outage).
async fn docker_loop(engine: Engine) {
    let mut backoff = Duration::from_secs(1);
    loop {
        match engine.inner.deps.connector.connect().await {
            Ok((adapter, status)) => {
                backoff = Duration::from_secs(1);
                *engine.inner.adapter.lock().unwrap() = Some(adapter.clone());
                engine.update_docker_status(status);
                engine.hint();
                // First contact with the daemon: sweep share tunnels a
                // previous engine left publishing. A tunnel with no live
                // operation is unmanaged and invisible — and still public.
                engine.cleanup_orphan_shares().await;
                match adapter.events().await {
                    Ok(mut events) => {
                        while events.next().await.is_some() {
                            engine.hint();
                        }
                    }
                    Err(e) => tracing::warn!("docker event stream failed: {e}"),
                }
                // Stream ended: connection lost.
                *engine.inner.adapter.lock().unwrap() = None;
                // The daemon answered once and then stopped. Whatever it is
                // now, it is not "never installed".
                let last_endpoint = engine.inner.state.lock().unwrap().docker.endpoint.clone();
                engine.update_docker_status_unavailable(
                    "docker connection lost",
                    DockerUnavailable::NotRunning,
                    last_endpoint,
                );
            }
            Err(e) => {
                *engine.inner.adapter.lock().unwrap() = None;
                // Name the endpoint even though we could not reach it.
                // Diagnostics reports "could not reach the daemon at X", and
                // "(unknown endpoint)" is the least useful thing it can say
                // about a socket whose path we know perfectly well. Costs one
                // CLI call per failed attempt, on a loop already sleeping
                // between them; when the CLI itself is missing this resolves
                // to None, which is the honest answer.
                let endpoint = resolve_endpoint().await.ok().map(|ep| ep.host);
                engine.update_docker_status_unavailable(
                    &connect_error_text(&e),
                    classify_unavailable(&e, endpoint.as_deref()),
                    endpoint,
                );
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(15));
    }
}

/// A missing docker CLI is the first thing a newcomer hits, and the raw spawn
/// error ("program not found") reads like a crash. Name the actual repair —
/// the retry loop re-probes the well-known install locations, so installing
/// is genuinely all it takes.
fn connect_error_text(e: &DockerError) -> String {
    match e {
        DockerError::Command(CommandError::Spawn { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            "docker CLI not found — install Docker Desktop (or Docker Engine) and start it"
                .to_string()
        }
        _ => e.to_string(),
    }
}

/// Attach the endpoint to a connection failure.
///
/// bollard reports what went wrong with the transport and never where. "Where"
/// is the difference between a local daemon that is not running and a remote
/// host that will not answer — the same failure, and opposite advice.
fn at_endpoint(e: DockerError, host: &str) -> DockerError {
    match e {
        // Rewrap the payload, not the rendered error: `DockerError::Api`'s
        // Display already prefixes "docker API error:", so wrapping the whole
        // string printed it twice.
        DockerError::Api(message) => DockerError::Api(format!("{message} (endpoint: {host})")),
        other => DockerError::Api(format!("{other} (endpoint: {host})")),
    }
}

/// Which of the four repairs the user is actually facing.
///
/// Only the missing-CLI case is structural; the rest have to be read out of the
/// message, because bollard and hyper wrap the operating system's errno by the
/// time it reaches us and the variant that survives says only "Connect". The
/// substrings matched here are the ones the platforms actually emit — a socket
/// that is not there, a connection nobody is listening for, a socket this user
/// may not open.
///
/// Unknown text classifies as `Unreachable`, which is the honest answer: it is
/// the bucket whose advice is "here is what went wrong, we cannot narrow it
/// further", and clients show the raw error alongside it.
fn classify_unavailable(e: &DockerError, endpoint: Option<&str>) -> DockerUnavailable {
    if let DockerError::Command(CommandError::Spawn { source, .. }) = e {
        if source.kind() == std::io::ErrorKind::NotFound {
            return DockerUnavailable::NotInstalled;
        }
        if source.kind() == std::io::ErrorKind::PermissionDenied {
            return DockerUnavailable::PermissionDenied;
        }
    }
    let text = e.to_string().to_ascii_lowercase();
    // Order matters: a permission failure on a socket path also mentions the
    // path, so the narrower diagnosis has to be tested first.
    if text.contains("permission denied") || text.contains("access is denied") {
        return DockerUnavailable::PermissionDenied;
    }
    // `client error (connect)` is the one that matters and the one this first
    // shipped without. hyper reports a refused connection with exactly that and
    // nothing else — no errno, no path — so the earlier list, written against a
    // plausible-looking string rather than an observed one, matched none of it
    // and every stopped daemon on Linux was reported as "unreachable".
    let refused = text.contains("client error (connect)")
        || text.contains("error trying to connect")
        || text.contains("no such file or directory")
        || text.contains("connection refused")
        || text.contains("cannot connect to the docker daemon")
        || text.contains("is the docker daemon running")
        || text.contains("the system cannot find the file specified");
    if !refused {
        return DockerUnavailable::Unreachable;
    }
    // The message has told us all it can. hyper reports a socket that is not
    // there and a socket we may not open with the same six words — "client
    // error (Connect)" — and no errno survives to distinguish them. Reading it
    // harder cannot work, so ask the socket instead.
    if let Some(path) = unix_socket_path(endpoint) {
        return probe_unix_socket(std::path::Path::new(path));
    }
    // A refused remote endpoint is a network problem, and "start Docker" is
    // useless advice for a host on the other end of a cable. Absent any
    // endpoint at all we assume local, which is what almost every install is.
    let remote = text.contains("tcp://")
        || text.contains("ssh://")
        || text.contains("http://")
        || text.contains("https://");
    if remote {
        DockerUnavailable::Unreachable
    } else {
        DockerUnavailable::NotRunning
    }
}

/// The filesystem path of a `unix://` endpoint, if that is what this is.
fn unix_socket_path(endpoint: Option<&str>) -> Option<&str> {
    endpoint?.strip_prefix("unix://").filter(|path| !path.is_empty())
}

/// Ask the socket directly what is wrong with it.
///
/// This is the authoritative answer where the error text is not: opening the
/// socket returns a real errno, and the three that matter are distinct.
/// Connecting succeeds when the daemon is there and it was the API call above
/// that failed — a different problem again, and not one to advise "start
/// Docker" for.
///
/// Cheap, and only on the failure path: a local socket connect that is
/// immediately dropped, once per retry on a loop already sleeping between
/// attempts.
#[cfg(unix)]
fn probe_unix_socket(path: &std::path::Path) -> DockerUnavailable {
    use std::io::ErrorKind;
    use std::os::unix::net::UnixStream;
    match UnixStream::connect(path) {
        Ok(_) => DockerUnavailable::Unreachable,
        Err(e) => match e.kind() {
            ErrorKind::PermissionDenied => DockerUnavailable::PermissionDenied,
            // Absent, or present with nobody listening — a stale socket file
            // outlives the daemon that made it, and both mean "not running".
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => DockerUnavailable::NotRunning,
            _ => DockerUnavailable::Unreachable,
        },
    }
}

#[cfg(not(unix))]
fn probe_unix_socket(_path: &std::path::Path) -> DockerUnavailable {
    DockerUnavailable::NotRunning
}

/// Inside a project's `public/`, only `hot` matters to Mast; a build that
/// writes its output straight into `public/` must not set off a reconcile
/// per file. Inside `.git`, only worktrees coming and going do: every git
/// command an agent runs touches the index and the logs there. Everything
/// else watched is a project root or a watched directory, where any change
/// may matter.
fn relevant_change(path: &std::path::Path) -> bool {
    let parent = path.parent().and_then(|dir| dir.file_name());
    if parent.is_some_and(|name| name == ".git") {
        return path.file_name().is_some_and(|name| name == "worktrees");
    }
    if parent.is_some_and(|name| name == "worktrees")
        && path
            .parent()
            .and_then(|dir| dir.parent())
            .and_then(|dir| dir.file_name())
            .is_some_and(|name| name == ".git")
    {
        return true;
    }
    let in_public = parent.is_some_and(|name| name == "public");
    !in_public || path.file_name().is_some_and(|name| name == "hot")
}

/// Watch watched-directories and imported project roots (non-recursive) for
/// compose-file/.env changes; every debounced burst is one hint. The watcher
/// is rebuilt when the watched path set changes.
async fn file_watcher_loop(engine: Engine, hint_tx: mpsc::Sender<()>) {
    use notify::RecursiveMode;
    let mut watched: Vec<PathBuf> = Vec::new();
    // Kept alive across rebuilds; replaced (dropping the old watcher) when
    // the watched path set changes.
    let mut _debouncer: Option<
        notify_debouncer_full::Debouncer<notify::RecommendedWatcher, notify_debouncer_full::RecommendedCache>,
    > = None;
    loop {
        let desired: Vec<PathBuf> = {
            let st = engine.inner.state.lock().unwrap();
            let mut paths = st.watched_directories.clone();
            paths.extend(st.projects.values().map(|e| e.record.path.clone()));
            paths
        };
        // `public/` too, for `public/hot`: a Vite starting or exiting there
        // changes where every page gets its assets, and the card should say
        // so now rather than on the next timed pass. And `.git` with its
        // `worktrees`, so an agent's new worktree shows up as it is made
        // (ADR-0012) — `.git` itself for the first one, since git creates
        // `worktrees/` then and removes it with the last.
        let mut desired: Vec<PathBuf> = desired
            .into_iter()
            .flat_map(|path| {
                let public = path.join("public");
                let git = path.join(".git");
                let worktrees = git.join("worktrees");
                let git = git.is_dir().then_some(git);
                let worktrees = worktrees.is_dir().then_some(worktrees);
                std::iter::once(path)
                    .chain(public.is_dir().then_some(public))
                    .chain(git)
                    .chain(worktrees)
            })
            .collect();
        desired.sort();
        desired.dedup();
        if desired != watched {
            let tx = hint_tx.clone();
            match notify_debouncer_full::new_debouncer(
                Duration::from_millis(200),
                None,
                move |result: notify_debouncer_full::DebounceEventResult| {
                    if result.is_ok_and(|events| {
                        events.iter().any(|event| event.paths.iter().any(|path| relevant_change(path)))
                    }) {
                        let _ = tx.try_send(());
                    }
                },
            ) {
                Ok(mut new_debouncer) => {
                    let mut ok = true;
                    for path in &desired {
                        if let Err(e) = new_debouncer.watch(path, RecursiveMode::NonRecursive) {
                            tracing::warn!("cannot watch {}: {e}", path.display());
                            ok = false;
                        }
                    }
                    _debouncer = Some(new_debouncer);
                    // Retain successful watches, but retry missing paths on
                    // the next pass (renames and temporarily absent mounts).
                    if ok {
                        watched = desired;
                    } else {
                        watched.clear();
                    }
                }
                Err(e) => tracing::warn!("file watcher unavailable: {e}"),
            }
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

/// Debounced hint consumer + periodic full reconcile.
async fn reconcile_loop(engine: Engine, mut hint_rx: mpsc::Receiver<()>) {
    reconcile(&engine).await;
    loop {
        tokio::select! {
            received = hint_rx.recv() => {
                if received.is_none() {
                    return;
                }
                // Coalesce the burst.
                tokio::time::sleep(engine.inner.config.hint_debounce).await;
                while hint_rx.try_recv().is_ok() {}
                reconcile(&engine).await;
            }
            _ = tokio::time::sleep(engine.inner.config.reconcile_interval) => {
                reconcile(&engine).await;
            }
        }
    }
}

impl Engine {
    pub(crate) fn update_docker_status(&self, status: DockerStatus) {
        self.with_state(|st, events| {
            if st.docker != status {
                st.docker = status.clone();
                events.push(PatchEvent::DockerStatusChanged { status });
            }
        });
    }

    pub(crate) fn update_docker_status_unavailable(
        &self,
        error: &str,
        reason: DockerUnavailable,
        endpoint: Option<String>,
    ) {
        self.with_state(|st, events| {
            if st.docker.available
                || st.docker.error.as_deref() != Some(error)
                || st.docker.reason != Some(reason)
                || st.docker.endpoint != endpoint
            {
                st.docker.available = false;
                st.docker.error = Some(error.to_string());
                st.docker.reason = Some(reason);
                st.docker.endpoint = endpoint;
                events.push(PatchEvent::DockerStatusChanged { status: st.docker.clone() });
            }
        });
    }
}

/// One reconcile pass: discovery scan, per-project resolution refresh,
/// observation, association, diff → patches.
async fn reconcile(engine: &Engine) {
    // ---- discovery (blocking fs) ----
    let directories: Vec<PathBuf> =
        engine.inner.state.lock().unwrap().watched_directories.clone();
    let scan_directories = directories.clone();
    let candidates = tokio::task::spawn_blocking(move || mast_project::scan_directories(&scan_directories))
        .await
        .unwrap_or_default();

    // ---- per-project resolution (blocking fs + offline `config` subprocess) ----
    let project_dirs: Vec<(String, PathBuf)> = {
        let st = engine.inner.state.lock().unwrap();
        st.projects.values().map(|e| (e.record.id.clone(), e.record.path.clone())).collect()
    };
    let process_env = engine.inner.deps.process_env.clone();
    let mut resolutions = HashMap::new();
    let mut frameworks = HashMap::new();
    let mut host_issues = HashMap::new();
    let mut managed = HashMap::new();
    let mut warnings: HashMap<String, Vec<String>> = HashMap::new();
    let mut redactors: HashMap<String, crate::Redactor> = HashMap::new();
    // (probe port, declared host-port forwards, compose port → `.env` key)
    // per project.
    type PortInfo = (Option<u16>, Vec<(String, u16)>, BTreeMap<u16, String>);
    let mut app_ports: HashMap<String, PortInfo> = HashMap::new();
    // (branch, dirty) per project — display-only git chips (M8).
    let mut git_infos: HashMap<String, (Option<String>, Option<bool>)> = HashMap::new();
    // (detected app processes, APP_SERVICE) per project (M8.5).
    type ProcessInfo = (Vec<&'static mast_laravel::processes::ProcessDef>, String);
    let mut process_infos: HashMap<String, ProcessInfo> = HashMap::new();
    // Browsable address from .env, per project.
    let mut app_urls: HashMap<String, Option<String>> = HashMap::new();
    // Sail PHP runtime info (current series + vendored alternatives).
    let mut php_infos: HashMap<String, Option<mast_contract::PhpVersionInfo>> = HashMap::new();
    // Content hash of the compose files at resolution time — the model must
    // refresh on in-place edits, which change no part of the invocation.
    let mut fingerprints: HashMap<String, Option<u64>> = HashMap::new();
    // The committed mast.yml's contribution (commands + its own warnings).
    let mut manifests: HashMap<String, crate::manifest::Manifest> = HashMap::new();
    // Git worktrees besides the project's own checkout (ADR-0012).
    let mut worktree_lists: HashMap<String, Vec<mast_contract::Worktree>> = HashMap::new();
    let mut missing_directories = Vec::new();
    for (id, dir) in &project_dirs {
        if !dir.is_dir() {
            missing_directories.push(id.clone());
        }
        let env = process_env.clone();
        let dir = dir.clone();
        let (
            resolved,
            framework,
            fingerprint,
            project_warnings,
            issues,
            redactor,
            ports,
            git,
            procs,
            app_url,
            php,
            manifest,
            worktrees,
        ) = tokio::task::spawn_blocking(move || {
            let framework = mast_project::framework(&dir);
            let resolved = match mast_compose::resolve_invocation(&dir, &env) {
                Ok(invocation) => Ok(Some(invocation)),
                Err(mast_compose::ComposeError::NoComposeFile(_))
                    if framework.is_some_and(mast_contract::Framework::uses_host) =>
                {
                    Ok(None)
                }
                Err(error) => Err(error.to_string()),
            };
            let invocation = resolved.as_ref().ok().and_then(Option::as_ref);
            let fingerprint = invocation.map(|inv| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                for file in &inv.files {
                    file.path.hash(&mut h);
                    std::fs::read(&file.path).unwrap_or_default().hash(&mut h);
                }
                h.finish()
            });
            // Which key moves which published port, read from the compose
            // source — the resolved model only carries the numbers.
            let port_keys: BTreeMap<u16, String> = invocation
                .map(|inv| {
                    inv.files
                        .iter()
                        .filter_map(|f| std::fs::read_to_string(&f.path).ok())
                        .flat_map(|text| mast_compose::published_port_env_keys(&text))
                        .filter(|(_, key)| mast_laravel::is_host_port_key(key))
                        .collect()
                })
                .unwrap_or_default();
            let redactor = crate::Redactor::from_env_file(&dir.join(".env"));
            let env = mast_compose::parse_env_file(&dir.join(".env"));
            let app_port = env.get("APP_PORT").and_then(|v| v.parse::<u16>().ok());
            let mut host_ports: Vec<(String, u16)> = env
                .iter()
                .filter(|(k, _)| mast_laravel::is_host_port_key(k))
                .filter_map(|(k, v)| v.parse::<u16>().ok().map(|p| (k.clone(), p)))
                .collect();
            host_ports.sort();
            let composer = std::fs::read_to_string(dir.join("composer.json")).ok();
            let detected = mast_laravel::processes::detect_processes(composer.as_deref(), &env);
            let app_service =
                env.get("APP_SERVICE").cloned().unwrap_or_else(|| "laravel.test".to_string());
            (
                resolved,
                framework,
                fingerprint,
                mast_project::project_warnings(&dir),
                (
                    crate::host_setup::issues(&dir, framework, &env),
                    framework.is_some_and(mast_contract::Framework::uses_host)
                        && crate::host_setup::managed_stack(&dir),
                ),
                redactor,
                (app_port, host_ports, port_keys),
                git_info(&dir),
                (detected, app_service),
                mast_laravel::app_url(&env),
                crate::php::php_info(&dir),
                crate::manifest::read(&dir),
                crate::agents::read_worktrees(&dir),
            )
        })
        .await
        .unwrap_or_else(|e| {
            (
                Err(e.to_string()),
                None,
                None,
                Vec::new(),
                (Vec::new(), false),
                crate::Redactor::default(),
                (None, Vec::new(), BTreeMap::new()),
                (None, None),
                (Vec::new(), String::new()),
                None,
                None,
                crate::manifest::Manifest::default(),
                Vec::new(),
            )
        });
        frameworks.insert(id.clone(), framework);
        host_issues.insert(id.clone(), issues.0);
        managed.insert(id.clone(), issues.1);
        resolutions.insert(id.clone(), resolved);
        fingerprints.insert(id.clone(), fingerprint);
        warnings.insert(id.clone(), project_warnings);
        redactors.insert(id.clone(), redactor);
        app_ports.insert(id.clone(), ports);
        git_infos.insert(id.clone(), git);
        process_infos.insert(id.clone(), procs);
        app_urls.insert(id.clone(), app_url);
        php_infos.insert(id.clone(), php);
        manifests.insert(id.clone(), manifest);
        worktree_lists.insert(id.clone(), worktrees);
    }

    // Refresh resolved models where the invocation OR the file content
    // changed (subprocess). Content matters: a catalog add, a retag, or an
    // external edit rewrites the file without touching the invocation.
    let mut models: HashMap<String, Result<mast_compose::ResolvedModel, String>> = HashMap::new();
    for (id, resolution) in &resolutions {
        if let Ok(Some(invocation)) = resolution {
            let fingerprint = fingerprints.get(id).copied().flatten();
            let needs_model = {
                let st = engine.inner.state.lock().unwrap();
                st.projects.get(id).is_none_or(|e| {
                    e.invocation.as_ref() != Some(invocation)
                        || e.model.is_none()
                        || e.compose_fingerprint != fingerprint
                })
            };
            if needs_model {
                models.insert(
                    id.clone(),
                    mast_compose::resolve_model(invocation).await.map_err(|e| e.to_string()),
                );
            }
        }
    }

    // ---- observation ----
    let adapter = engine.inner.adapter.lock().unwrap().clone();
    let observations = match adapter {
        Some(adapter) => match adapter.list_compose_containers().await {
            Ok(list) => Some(list),
            Err(e) => {
                tracing::warn!("container listing failed: {e}");
                None
            }
        },
        None => None,
    };

    // What runs inside each running app container, and who started it: one
    // `/proc` walk per project (see `inventory`). It also answers the app
    // processes' running states (M8.5).
    let mut process_scans: HashMap<String, crate::inventory::Scan> = HashMap::new();
    let mut vite_facts: HashMap<String, crate::inventory::ViteFacts> = HashMap::new();
    if let Some(observations) = &observations {
        for (id, dir) in &project_dirs {
            let Some((_, app_service)) = process_infos.get(id) else { continue };
            let dir_str = dir.to_string_lossy();
            // The project's own containers, as its services are matched: a
            // nested worktree's stack has config files under the project
            // root too, and must not be scanned as the project's app.
            let compose_name = resolutions
                .get(id)
                .and_then(|r| r.as_ref().ok().and_then(Option::as_ref))
                .map(|invocation| invocation.project_name.as_str());
            let worktrees = worktree_lists.get(id).map(Vec::as_slice).unwrap_or_default();
            let matched: Vec<&ContainerObservation> = observations
                .iter()
                .filter(|o| {
                    o.state == "running"
                        && compose_name == Some(o.project.as_str())
                        && observation_belongs_to(o, &dir_str)
                        && !in_worktree(o, worktrees)
                })
                .collect();
            let container = matched
                .iter()
                .find(|o| o.service == *app_service)
                .or_else(|| matched.iter().find(|o| o.service.contains("app")))
                .or_else(|| if matched.len() == 1 { Some(&matched[0]) } else { None });
            let Some(container) = container else { continue };
            let argv: Vec<String> = [
                "docker",
                "exec",
                container.id.as_str(),
                "sh",
                "-c",
                crate::inventory::SCAN_SCRIPT,
            ]
            .map(String::from)
            .into();
            if let Ok(out) =
                mast_docker::run_command(&argv, None, &[], Duration::from_secs(5), 1024 * 1024)
                    .await
                && out.success()
                && let Some(scan) = crate::inventory::parse(&out.stdout)
            {
                process_scans.insert(id.clone(), scan);
                let dir = dir.clone();
                if let Ok(facts) =
                    tokio::task::spawn_blocking(move || crate::inventory::read_vite_facts(&dir)).await
                {
                    vite_facts.insert(id.clone(), facts);
                }
            }
        }
    }
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Agent sessions and the jobs on this machine working in each project's
    // checkout or worktrees: one walk of the process table (ADR-0012).
    let places: Vec<crate::agents::Place> = project_dirs
        .iter()
        .flat_map(|(id, dir)| {
            let worktrees = worktree_lists.get(id).map(Vec::as_slice).unwrap_or_default();
            std::iter::once(crate::agents::Place {
                project: id.clone(),
                dir: dir.clone(),
                worktree: None,
            })
            .chain(worktrees.iter().map(|w| crate::agents::Place {
                project: id.clone(),
                dir: PathBuf::from(&w.path),
                worktree: Some(PathBuf::from(&w.path)),
            }))
        })
        .collect();
    let activity = if places.is_empty() {
        crate::agents::Activity::default()
    } else {
        tokio::task::spawn_blocking(move || {
            crate::agents::scan_host()
                .map(|scan| crate::agents::classify(&scan, &places, now_unix))
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default()
    };
    // What this session is running, per project — read before the state
    // lock, never inside it.
    let lives: HashMap<String, crate::inventory::Live> =
        process_scans.keys().map(|id| (id.clone(), engine.live_in(id))).collect();

    // ---- fold everything into state, emitting minimal patches ----
    // The fold also notices services that died since the last pass. It runs
    // under the state lock and so cannot await, so it only *decides*: the
    // reads happen after, off the lock.
    let capture_requests = engine.with_state(|st, events| {
        let mut capture_requests: Vec<crate::captures::CaptureRequest> = Vec::new();
        // A project Mast is currently operating on had its capture taken by
        // the teardown itself, with the container still alive.
        let busy = engine.inner.busy_projects.lock().unwrap().clone();
        let imported: Vec<PathBuf> =
            st.projects.values().map(|e| e.record.path.clone()).collect();
        let discovered: Vec<DiscoveredProject> = candidates
            .iter()
            .filter(|c| !imported.contains(&c.path))
            .map(|c| DiscoveredProject {
                path: c.path.to_string_lossy().into_owned(),
                name: c.name.clone(),
                is_sail: c.is_sail,
                framework: c.framework,
            })
            .collect();
        if st.watched_directories == directories && st.discovered != discovered {
            st.discovered = discovered.clone();
            events.push(PatchEvent::DiscoveryChanged { discovered });
        }

        if !redactors.is_empty() {
            st.redactor_all = crate::Redactor::union(redactors.values());
        }
        let crash_notices = engine.inner.crash_notices.lock().unwrap().clone();
        for entry in st.projects.values_mut() {
            let id = entry.record.id.clone();
            // Diff against the previous summary, including resolution errors.
            // Mutating entry.summary before this copy hid error-only patches.
            let mut summary = entry.summary.clone();
            if let Some(redactor) = redactors.get(&id) {
                entry.redactor = redactor.clone();
            }
            if let Some((app_port, _, _)) = app_ports.get(&id) {
                entry.app_port = *app_port;
            }
            match resolutions.get(&id) {
                Some(Ok(Some(invocation))) => {
                    if entry.invocation.as_ref() != Some(invocation) {
                        entry.invocation = Some(invocation.clone());
                    }
                    match models.get(&id) {
                        Some(Ok(model)) => {
                            entry.model = Some(model.clone());
                            entry.compose_fingerprint =
                                fingerprints.get(&id).copied().flatten();
                            summary.resolution_error = None;
                        }
                        Some(Err(e)) => {
                            summary.resolution_error = Some(entry.redactor.redact(e));
                        }
                        None => summary.resolution_error = None,
                    }
                }
                Some(Ok(None)) => {
                    entry.invocation = None;
                    entry.model = None;
                    entry.compose_fingerprint = None;
                    summary.resolution_error = None;
                }
                Some(Err(e)) => {
                    entry.invocation = None;
                    entry.model = None;
                    summary.resolution_error = Some(entry.redactor.redact(e));
                }
                None => {}
            }

            // Ports must be merged after the model update above: `.env` gives
            // the actionable key names, the resolved model gives the ports
            // compose actually publishes.
            if let Some((_, env_ports, port_keys)) = app_ports.get(&id) {
                entry.host_ports = merge_host_ports(env_ports, port_keys, entry.model.as_ref());
            }

            summary.compose_project_name =
                entry.invocation.as_ref().map(|i| i.project_name.clone());
            summary.is_sail = entry
                .invocation
                .as_ref()
                .map(|i| i.is_sail())
                .unwrap_or(entry.record.is_sail);
            let framework = frameworks.get(&id).copied().flatten();
            // Keep ownership of an active server even during an editor's
            // atomic replacement of Cargo.toml or go.mod.
            if !summary.host_app.as_ref().is_some_and(|app| app.port.is_some()) {
                summary.framework = framework;
                if framework.is_some_and(mast_contract::Framework::uses_host)
                    && entry
                        .record
                        .host_enabled
                        .unwrap_or(entry.invocation.is_none() || managed.get(&id) == Some(&true))
                {
                    let app = summary.host_app.get_or_insert_with(Default::default);
                    app.idle_minutes = entry.record.idle_minutes.unwrap_or(15);
                } else {
                    summary.host_app = None;
                }
            }
            summary.warnings = warnings.get(&id).cloned().unwrap_or_default();
            if entry.invocation.as_ref().is_some_and(|i| i.both_base_families) {
                summary.warnings.push(
                    "Both compose.yaml and docker-compose.yml families exist — compose picks \
                     compose.yaml and only warns on stderr."
                        .to_string(),
                );
            }
            if let Some(notice) = crash_notices.get(&id) {
                summary.warnings.push(notice.clone());
            }
            if let Some(manifest) = manifests.get(&id) {
                entry.manifest = manifest.clone();
            }
            summary.commands = crate::manifest::merged(
                &entry.manifest.commands,
                &crate::commands_to_contract(&entry.record),
            );
            summary.warnings.extend(entry.manifest.warnings.iter().cloned());
            // Saved commands were validated when saved, so a merged view that
            // cannot run implicates the manifest — someone else's commit, and
            // therefore a warning rather than a project that refuses to load.
            if let Err(message) = crate::commands::check_order(&summary.commands) {
                summary.warnings.push(format!("mast.yml: {message}"));
            }
            if let Some((branch, dirty)) = git_infos.get(&id) {
                summary.git_branch = branch.clone();
                summary.git_dirty = *dirty;
            }
            if let Some(url) = app_urls.get(&id) {
                summary.app_url = url.clone();
            }
            if let Some(php) = php_infos.get(&id) {
                summary.php = php.clone();
            }
            let scan = process_scans.get(&id);
            let counts = scan.map(crate::inventory::kind_counts).unwrap_or_default();
            let live = lives.get(&id).cloned().unwrap_or_default();
            summary.container_runs = scan
                .map(|scan| crate::inventory::runs(scan, &live, now_unix))
                .unwrap_or_default();
            summary.advisories =
                crate::inventory::duplicate_advisories(&summary.container_runs, &counts);
            if let Some(facts) = vite_facts.get(&id) {
                summary
                    .advisories
                    .extend(crate::inventory::vite_advisories(facts, &summary.container_runs));
            }
            let mut worktrees = worktree_lists.get(&id).cloned().unwrap_or_default();
            if let Some(observations) = &observations {
                for worktree in &mut worktrees {
                    worktree.containers = crate::agents::worktree_containers(
                        observations,
                        std::path::Path::new(&worktree.path),
                    );
                }
            } else {
                // Docker unreachable says nothing about what runs there.
                for worktree in &mut worktrees {
                    if let Some(previous) =
                        entry.summary.worktrees.iter().find(|w| w.path == worktree.path)
                    {
                        worktree.containers = previous.containers.clone();
                    }
                }
            }
            summary.advisories.extend(crate::agents::shared_name_advisories(
                summary.compose_project_name.as_deref(),
                &worktrees,
            ));
            summary.worktrees = worktrees;
            summary.agent_sessions = activity.sessions.get(&id).cloned().unwrap_or_default();
            summary.host_runs = activity.runs.get(&id).cloned().unwrap_or_default();
            if let Some((detected, _)) = process_infos.get(&id) {
                // Running means a process that IS the daemon, found by the
                // same reading of each command line as everything else here —
                // not the daemon's name anywhere in any command line, which a
                // dev-stack runner carries in its arguments long after the
                // pane running it has died.
                summary.processes = detected
                    .iter()
                    .map(|def| {
                        let instances = crate::inventory::kind_of_process_id(def.id)
                            .and_then(|kind| counts.get(kind).copied())
                            .unwrap_or(0);
                        mast_contract::ProcessState {
                            id: def.id.to_string(),
                            title: def.title.to_string(),
                            running: instances > 0,
                            instances,
                        }
                    })
                    .collect();
            }

            if let Some(observations) = &observations {
                let project_dir = entry.record.path.to_string_lossy().into_owned();
                let matched: Vec<&ContainerObservation> = observations
                    .iter()
                    .filter(|o| {
                        summary.compose_project_name.as_deref() == Some(o.project.as_str())
                            && observation_belongs_to(o, &project_dir)
                            && !in_worktree(o, &summary.worktrees)
                    })
                    .collect();
                let app_service = process_infos.get(&id).map(|(_, name)| name.as_str());
                let services = build_services(entry.model.as_ref(), &matched, app_service);
                if !busy.contains(&id) {
                    collect_deaths(
                        &id,
                        &summary.name,
                        &entry.summary.services,
                        &services,
                        &matched,
                        &mut capture_requests,
                    );
                }
                summary.services = services;
                summary.status = derive_status(&summary.services);
            }

            if let Some(app) = &mut summary.host_app {
                app.issues = host_issues.get(&id).cloned().unwrap_or_default();
                summary.processes =
                    entry.summary.processes.iter().filter(|p| p.running).cloned().collect();
                crate::host::sync_summary(&mut summary);
            }
            if missing_directories.contains(&id) {
                summary.resolution_error = Some(format!(
                    "project directory is missing: {} — restore it or import its new location",
                    entry.record.path.display()
                ));
                summary.services.clear();
                summary.processes.clear();
                summary.status = mast_contract::ProjectStatus::Failed;
            }

            if entry.summary != summary {
                entry.summary = summary.clone();
                events.push(PatchEvent::ProjectUpdated { project: summary });
            }
        }

        // Workspace statuses derive from members; emit when they changed.
        if !events.is_empty() && !st.workspaces.is_empty() {
            events.push(PatchEvent::WorkspacesChanged {
                workspaces: crate::workspace_summaries(st),
            });
        }
        capture_requests
    });
    for project in missing_directories {
        let id = mast_contract::ProjectId(project);
        engine.cancel_project_operations(&id, None);
        engine.stop_host(&id).await;
    }
    // Off the lock: read each dead container's tail before anything removes
    // it. Detached, because a reconcile must not wait on docker logs.
    //
    // Only the instance that owns mutation writes them. Observation converges
    // across instances (plan §1), so a second Mast reconciles the same deaths
    // and would file the same captures into the same shared database.
    if !engine.read_only() {
        engine.spawn_captures(capture_requests);
    }
    // The ports just re-read may have moved under a domain the proxy serves.
    engine.converge_proxy().await;
}

/// Diff one project's services across a reconcile and record which deaths are
/// worth a post-mortem.
///
/// A changed container id means the container was replaced without Mast asking
/// — its log went with it, so there is nothing to read and nothing to record.
///
/// A service with no previous observation is the interesting case rather than
/// the boring one: it is what a container that died while Mast was closed
/// looks like on the first reconcile after it opens. Treating "unseen" as
/// "was alive" makes that a death like any other. It cannot spam, because the
/// capture window bounds what can be read — a container that died last week
/// yields no lines, and a capture with no lines is not recorded.
fn collect_deaths(
    project_id: &str,
    project_name: &str,
    previous: &[ServiceState],
    current: &[ServiceState],
    observed: &[&ContainerObservation],
    out: &mut Vec<crate::captures::CaptureRequest>,
) {
    use mast_contract::{ContainerState, ServiceHealth};

    for new in current {
        let Some(container_id) = new.container_id.clone() else {
            continue;
        };
        // Only a previous observation *of this same container* says anything
        // about how it got here. A service declared by the model but not yet
        // observed carries `container_id: None`, which is a first sighting,
        // not a replacement — and a different id is a replacement, whose log
        // is already gone.
        let old = previous
            .iter()
            .find(|s| s.name == new.name)
            .filter(|s| s.container_id.is_some());
        if let Some(old) = old
            && old.container_id.as_deref() != Some(container_id.as_str())
        {
            continue;
        }
        let exit_code = observed.iter().find(|o| o.id == container_id).and_then(|o| o.exit_code);
        // Never seen alive: assume it was, so whatever state it is in now
        // reads as the transition into it.
        let was_running = old.map(|o| o.state == Some(ContainerState::Running)).unwrap_or(true);
        let previous_health = old.map(|o| o.health).unwrap_or(ServiceHealth::Unknown);
        if let Some(reason) = crate::captures::death_reason(
            was_running,
            new.state.as_ref(),
            previous_health,
            new.health,
            exit_code,
        ) {
            out.push(crate::captures::CaptureRequest {
                project: mast_contract::ProjectId(project_id.to_string()),
                project_name: project_name.to_string(),
                service: new.name.clone(),
                container_id,
                reason,
            });
        }
    }
}

/// Branch + dirty via shell git (plan risk §4: gix stays display-only behind
/// a fallback; shell git is that fallback and already proven by snapshots).
/// One subprocess per project per reconcile; (None, None) outside a repo.
fn git_info(dir: &std::path::Path) -> (Option<String>, Option<bool>) {
    let mut cmd = std::process::Command::new("git");
    cmd.args(["-C"]).arg(dir).args(["status", "--porcelain", "--branch"]);
    // A reading must never take index.lock: an agent committing in this
    // checkout at the same moment would fail.
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    // This is the one spawn that bypasses mast-docker's runner, so it needs
    // its own CREATE_NO_WINDOW — per project per reconcile, it was an
    // endless console flicker on Windows.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd.output();
    let Ok(output) = output else { return (None, None) };
    if !output.status.success() {
        return (None, None);
    }
    parse_git_status(&String::from_utf8_lossy(&output.stdout))
}

/// Parse `git status --porcelain --branch` output into (branch, dirty).
fn parse_git_status(text: &str) -> (Option<String>, Option<bool>) {
    let mut lines = text.lines();
    let branch = lines.next().and_then(|header| {
        let header = header.strip_prefix("## ")?;
        if header.starts_with("HEAD") {
            return Some("detached".to_string());
        }
        // "main...origin/main [ahead 1]" → "main"; "No commits yet on main".
        let header = header.strip_prefix("No commits yet on ").unwrap_or(header);
        Some(header.split("...").next().unwrap_or(header).to_string())
    });
    let dirty = Some(lines.next().is_some());
    (branch, dirty)
}

/// Host ports this project publishes, labelled for the collision warnings and
/// for the remapper, which can only move a port it can name a key for.
///
/// The `.env` scan alone is not enough: Sail publishes its Vite port as
/// `'${VITE_PORT:-5173}:${VITE_PORT:-5173}'`, so two projects that never set
/// `VITE_PORT` both claim 5173 with nothing in either `.env` to compare. The
/// resolved model carries the post-interpolation ports, so it is the source of
/// truth; the label comes from whichever key governs the port — `.env` first
/// (it is definitive), then the compose default (`${VITE_PORT:-5173}` names
/// the key even when `.env` is silent), and only then the service name, which
/// says where the port comes from but not how to move it.
fn merge_host_ports(
    env_ports: &[(String, u16)],
    port_keys: &BTreeMap<u16, String>,
    model: Option<&mast_compose::ResolvedModel>,
) -> Vec<(String, u16)> {
    let mut ports = env_ports.to_vec();
    if let Some(model) = model {
        for service in &model.services {
            for port in &service.published_ports {
                if !ports.iter().any(|(_, known)| known == port) {
                    let label =
                        port_keys.get(port).cloned().unwrap_or_else(|| service.name.clone());
                    ports.push((label, *port));
                }
            }
        }
    }
    ports.sort();
    ports.dedup();
    ports
}

/// ADR-0002/0001 association cross-check: same project name is not enough —
/// the container must actually come from this directory (guards against
/// same-name projects in different directories).
fn observation_belongs_to(observation: &ContainerObservation, project_dir: &str) -> bool {
    observation.working_dir.as_deref() == Some(project_dir)
        || observation.config_files.iter().any(|f| {
            std::path::Path::new(f).starts_with(std::path::Path::new(project_dir))
        })
}

/// Whether a container was started from one of the project's worktrees —
/// the worktree's stack, even when its config files sit under the project
/// root or its `.env` copied the project's compose name (ADR-0012).
fn in_worktree(observation: &ContainerObservation, worktrees: &[mast_contract::Worktree]) -> bool {
    worktrees
        .iter()
        .any(|w| crate::agents::started_from(observation, std::path::Path::new(&w.path)))
}

/// Union of declared services (resolved model) and observed containers.
/// Host-side dashboard URL and database port for a declared service, when
/// the image is recognized and the container-side convention port is
/// actually published. The mapping comes from `port_targets`, so a moved
/// FORWARD_* port still lands on the right address.
fn service_host_endpoints(
    declared: &mast_compose::ResolvedService,
) -> (Option<String>, Option<u16>) {
    let Some(image) = declared.image.as_deref() else {
        return (None, None);
    };
    let host_for = |container: u16| {
        declared
            .port_targets
            .iter()
            .find(|(_, target)| *target == container)
            .map(|(host, _)| *host)
    };
    let ui_url = mast_compose::catalog::ui_port_for_image(image)
        .and_then(host_for)
        .map(|port| format!("http://localhost:{port}"));
    let db_port = mast_laravel::db::db_image_series(image)
        .map(|(kind, _)| match kind {
            mast_laravel::db::DbKind::Pgsql => 5432,
            _ => 3306,
        })
        .and_then(host_for);
    (ui_url, db_port)
}

/// One order for every project: the app service on top — it is the one you
/// look at first and the one every verb defaults to — then the companions
/// alphabetically, so a given service set always reads the same way and the
/// app does not drift down the list just because the project was named
/// "zeta". `app_service` is `APP_SERVICE` from `.env`; when it is absent or
/// names nothing declared, the list is plain alphabetical.
fn build_services(
    model: Option<&mast_compose::ResolvedModel>,
    observed: &[&ContainerObservation],
    app_service: Option<&str>,
) -> Vec<ServiceState> {
    let mut services: Vec<ServiceState> = Vec::new();
    if let Some(model) = model {
        for declared in &model.services {
            let (ui_url, db_port) = service_host_endpoints(declared);
            services.push(ServiceState {
                name: declared.name.clone(),
                container_id: None,
                state: None,
                health: mast_contract::ServiceHealth::Unknown,
                ui_url,
                db_port,
                orphaned: false,
                data_volumes: declared.volumes.clone(),
            });
        }
    }
    for container in observed {
        let state = Some(map_container_state(&container.state));
        let health = map_health(container.health.as_deref());
        if let Some(existing) = services.iter_mut().find(|s| s.name == container.service) {
            existing.container_id = Some(container.id.clone());
            existing.state = state;
            existing.health = health;
        } else {
            services.push(ServiceState {
                name: container.service.clone(),
                container_id: Some(container.id.clone()),
                state,
                health,
                ui_url: None,
                db_port: None,
                // Observed but not declared: with a resolved model in hand
                // this container is a leftover from an earlier config.
                // Without one (resolution failed) nothing can be said about
                // membership, so it stays a plain service.
                orphaned: model.is_some(),
                data_volumes: Vec::new(),
            });
        }
    }
    services.sort_by(|a, b| {
        let rank = |s: &ServiceState| usize::from(Some(s.name.as_str()) != app_service);
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });
    services
}

#[cfg(test)]
mod tests {
    use super::{
        CommandError, DockerError, build_services, connect_error_text, merge_host_ports,
        parse_git_status, relevant_change,
    };

    #[test]
    fn only_the_hot_file_counts_inside_public() {
        use std::path::Path;
        assert!(relevant_change(Path::new("/p/app/public/hot")));
        assert!(!relevant_change(Path::new("/p/app/public/app.js")));
        assert!(!relevant_change(Path::new("/p/app/public/build")));
        assert!(relevant_change(Path::new("/p/app/.env")));
        assert!(relevant_change(Path::new("/p/app/public")));
        assert!(relevant_change(Path::new("/p/new-project")));
    }

    #[test]
    fn inside_git_only_worktrees_coming_and_going_count() {
        use std::path::Path;
        assert!(relevant_change(Path::new("/p/app/.git/worktrees")));
        assert!(relevant_change(Path::new("/p/app/.git/worktrees/fix-login")));
        assert!(!relevant_change(Path::new("/p/app/.git/index")));
        assert!(!relevant_change(Path::new("/p/app/.git/index.lock")));
        assert!(!relevant_change(Path::new("/p/app/.git/FETCH_HEAD")));
        assert!(relevant_change(Path::new("/p/app/.git")));
    }

    #[test]
    fn container_association_respects_directory_boundaries() {
        let mut observed = mast_docker::ContainerObservation {
            id: "container".into(), name: "app".into(), project: "app".into(),
            service: "app".into(), config_files: vec!["/code/app-other/compose.yaml".into()],
            working_dir: Some("/code/app-other".into()), state: "running".into(),
            health: None, exit_code: None, config_hash: None, networks: Vec::new(),
            published_ports: Vec::new(),
        };
        assert!(!super::observation_belongs_to(&observed, "/code/app"));
        observed.config_files = vec!["/code/app/compose.yaml".into()];
        assert!(super::observation_belongs_to(&observed, "/code/app"));
    }

    fn model(services: &[(&str, &[u16])]) -> mast_compose::ResolvedModel {
        mast_compose::ResolvedModel {
            name: "demo".into(),
            services: services
                .iter()
                .map(|(name, ports)| mast_compose::ResolvedService {
                    name: (*name).into(),
                    image: None,
                    aliases: Vec::new(),
                    published_ports: ports.to_vec(),
                    volumes: Vec::new(),
                    port_targets: Vec::new(),
                })
                .collect(),
            external_networks: Vec::new(),
        }
    }

    fn keys(pairs: &[(u16, &str)]) -> std::collections::BTreeMap<u16, String> {
        pairs.iter().map(|(port, key)| (*port, (*key).to_string())).collect()
    }

    #[test]
    fn host_ports_include_compose_defaults_absent_from_env() {
        // Sail's `'${VITE_PORT:-5173}:${VITE_PORT:-5173}'` with no VITE_PORT
        // in .env — the case that let two workspace members collide silently.
        // The compose default still names the key that moves it.
        let env = vec![("APP_PORT".to_string(), 8081)];
        let merged = merge_host_ports(
            &env,
            &keys(&[(80, "APP_PORT"), (5173, "VITE_PORT")]),
            Some(&model(&[("laravel.test", &[8081, 5173])])),
        );
        assert_eq!(merged, vec![("APP_PORT".into(), 8081), ("VITE_PORT".into(), 5173)]);
    }

    #[test]
    fn a_port_no_key_governs_is_labelled_by_its_service() {
        // A hand-written `- '9000:9000'`: nothing in `.env` moves it.
        let merged =
            merge_host_ports(&[], &keys(&[(80, "APP_PORT")]), Some(&model(&[("minio", &[9000])])));
        assert_eq!(merged, vec![("minio".into(), 9000)]);
    }

    #[test]
    fn env_key_labels_win_over_service_names() {
        let env = vec![("FORWARD_DB_PORT".to_string(), 33061)];
        let merged = merge_host_ports(&env, &keys(&[]), Some(&model(&[("mariadb", &[33061])])));
        assert_eq!(merged, vec![("FORWARD_DB_PORT".into(), 33061)]);
    }

    #[test]
    fn host_ports_survive_a_missing_model() {
        let env = vec![("APP_PORT".to_string(), 8081)];
        assert_eq!(merge_host_ports(&env, &keys(&[]), None), env);
    }

    #[test]
    fn git_status_parsing_covers_branch_shapes() {
        assert_eq!(
            parse_git_status("## main...origin/main [ahead 1]\n"),
            (Some("main".into()), Some(false))
        );
        assert_eq!(parse_git_status("## feature/x\n M src/a.rs\n"), (
            Some("feature/x".into()),
            Some(true)
        ));
        assert_eq!(
            parse_git_status("## No commits yet on main\n?? new.txt\n"),
            (Some("main".into()), Some(true))
        );
        assert_eq!(
            parse_git_status("## HEAD (no branch)\n"),
            (Some("detached".into()), Some(false))
        );
        assert_eq!(parse_git_status(""), (None, Some(false)));
    }

    /// The post-git-pull trap: containers created by an older config keep
    /// running under service keys the new file no longer declares. They must
    /// surface as orphans — compose verbs cannot address them.
    #[test]
    fn observed_but_undeclared_services_are_orphaned() {
        let m = model(&[("app", &[])]);
        let container = |service: &str| mast_docker::ContainerObservation {
            id: format!("{service}-id"),
            name: format!("demo-{service}-1"),
            project: "demo".into(),
            service: service.into(),
            config_files: Vec::new(),
            working_dir: None,
            state: "running".into(),
            health: None,
            exit_code: None,
            config_hash: None,
            networks: Vec::new(),
            published_ports: Vec::new(),
        };
        let app = container("app");
        let old = container("old-db");
        let services = build_services(Some(&m), &[&app, &old], None);
        let by_name = |n: &str| services.iter().find(|s| s.name == n).unwrap();
        assert!(!by_name("app").orphaned);
        assert!(by_name("old-db").orphaned);
        // Without a resolved model nothing can be said about membership.
        let services = build_services(None, &[&old], None);
        assert!(!services[0].orphaned, "{services:?}");
    }

    /// The app first, the rest alphabetically — and the app does not sink
    /// just because its name sorts late.
    #[test]
    fn the_app_service_leads_and_the_rest_stay_alphabetical() {
        let m = model(&[("redis", &[]), ("zeta.test", &[]), ("mailpit", &[]), ("mysql", &[])]);
        let names = |app| {
            build_services(Some(&m), &[], app)
                .into_iter()
                .map(|s| s.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(Some("zeta.test")), ["zeta.test", "mailpit", "mysql", "redis"]);
        // No APP_SERVICE, or one naming nothing declared: plain alphabetical.
        assert_eq!(names(None), ["mailpit", "mysql", "redis", "zeta.test"]);
        assert_eq!(names(Some("laravel.test")), ["mailpit", "mysql", "redis", "zeta.test"]);
    }

    #[test]
    fn missing_docker_cli_gets_repair_instructions() {
        let spawn_failed = DockerError::Command(CommandError::Spawn {
            argv0: "docker".into(),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        });
        assert!(connect_error_text(&spawn_failed).contains("install Docker Desktop"));
        // Every other failure keeps its own words.
        let api = DockerError::Api("boom".into());
        assert_eq!(connect_error_text(&api), api.to_string());
    }
}

#[cfg(test)]
mod docker_classification_tests {
    use super::*;

    fn api(message: &str) -> DockerError {
        DockerError::Api(message.to_string())
    }

    fn spawn(kind: std::io::ErrorKind) -> DockerError {
        DockerError::Command(CommandError::Spawn {
            argv0: "docker".into(),
            source: std::io::Error::new(kind, "test"),
        })
    }

    // The state of every machine that has never had Docker, and the one the
    // retry loop can genuinely fix by itself once the user installs it.
    #[test]
    fn a_missing_cli_is_not_installed() {
        assert_eq!(
            classify_unavailable(&spawn(std::io::ErrorKind::NotFound), None),
            DockerUnavailable::NotInstalled
        );
    }

    // Verbatim from an Omarchy guest with dockerd stopped. Note what is NOT
    // here: no errno, no socket path, no "is the daemon running". hyper reports
    // a refused connection as "client error (Connect)" and stops.
    //
    // The first version of this test invented a "No such file or directory (os
    // error 2)" suffix that reads plausibly and does not occur, so the
    // classifier matched none of the real string and every stopped daemon was
    // reported to the user as "Docker isn't reachable". A test written from a
    // guess at the data cannot fail on the data being wrong.
    const REAL_STOPPED_DAEMON: &str =
        "docker API error: Error in the hyper legacy client: client error (Connect) \
         (endpoint: unix:///var/run/docker.sock)";

    #[test]
    fn the_error_a_stopped_daemon_actually_produces_is_not_running() {
        assert_eq!(
            classify_unavailable(&api(REAL_STOPPED_DAEMON), None),
            DockerUnavailable::NotRunning
        );
    }

    #[test]
    fn a_dead_socket_is_not_running() {
        for message in [
            "error trying to connect: Connection refused (os error 111) \
             (endpoint: unix:///var/run/docker.sock)",
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. \
             Is the docker daemon running?",
            "The system cannot find the file specified. (os error 2) \
             (endpoint: npipe:////./pipe/docker_engine)",
        ] {
            assert_eq!(
                classify_unavailable(&api(message), None),
                DockerUnavailable::NotRunning,
                "{message}"
            );
        }
    }

    // The same transport failure against a remote host is not a stopped local
    // daemon, and "start the Docker service" would send the reader to the wrong
    // machine entirely.
    #[test]
    fn the_same_failure_against_a_remote_endpoint_is_unreachable() {
        for endpoint in ["tcp://10.0.0.4:2375", "ssh://user@buildbox", "https://docker.example"] {
            let message = format!(
                "docker API error: Error in the hyper legacy client: client error (Connect) \
                 (endpoint: {endpoint})"
            );
            assert_eq!(
                classify_unavailable(&api(&message), None),
                DockerUnavailable::Unreachable,
                "{endpoint}"
            );
        }
    }

    #[test]
    fn a_refused_socket_is_a_permission_problem() {
        for message in [
            "error trying to connect: Permission denied (os error 13) \
             (endpoint: unix:///var/run/docker.sock)",
            "Got permission denied while trying to connect to the Docker daemon socket",
            "Access is denied. (os error 5)",
        ] {
            assert_eq!(
                classify_unavailable(&api(message), None),
                DockerUnavailable::PermissionDenied,
                "{message}"
            );
        }
        assert_eq!(
            classify_unavailable(&spawn(std::io::ErrorKind::PermissionDenied), None),
            DockerUnavailable::PermissionDenied
        );
    }

    // A permission failure names the socket path too, so it also matches the
    // not-running substrings. The narrower diagnosis has to win, or every
    // group-membership problem is reported as a stopped daemon and the advice
    // sends the user to restart a service that is already running.
    #[test]
    fn permission_wins_over_the_path_it_mentions() {
        let both = api(
            "error trying to connect to unix:///var/run/docker.sock: \
             Permission denied (os error 13)",
        );
        assert_eq!(classify_unavailable(&both, None), DockerUnavailable::PermissionDenied);
    }

    // Not a catch-all for "we did not think about it": Unreachable's advice is
    // "here is the raw error", which is the right answer when we cannot narrow
    // it and the wrong one whenever we can.
    #[test]
    fn anything_unrecognised_is_unreachable() {
        assert_eq!(
            classify_unavailable(&api("certificate verify failed"), None),
            DockerUnavailable::Unreachable
        );
        assert_eq!(classify_unavailable(&api(""), None), DockerUnavailable::Unreachable);
        assert_eq!(
            classify_unavailable(&DockerError::UnsupportedEndpoint("ssh://box".into()), None),
            DockerUnavailable::Unreachable
        );
    }

    // The reason this exists at all: hyper reports a socket that is not there
    // and a socket we may not open with the same six words, so no amount of
    // reading the message can separate them. These drive real sockets — and
    // so, like the probe they exercise, exist only where unix sockets do.
    #[cfg(unix)]
    mod socket_probe {
        use super::*;
        use std::os::unix::net::UnixListener;

        fn tempdir() -> tempfile::TempDir {
            // macOS runner TMPDIR paths can consume most of sockaddr_un's
            // path limit before a fixture name is appended. Use a short,
            // private directory and retain its guard through each probe.
            tempfile::Builder::new().prefix("mast-sp-").tempdir_in("/tmp").unwrap()
        }

        #[test]
        fn a_socket_that_is_not_there_is_not_running() {
            let dir = tempdir();
            let missing = dir.path().join("docker.sock");
            assert_eq!(probe_unix_socket(&missing), DockerUnavailable::NotRunning);
        }

        // The state that had Mast telling a user with a healthy daemon to
        // start it: dockerd running, socket present, this process not in the
        // group. Skipped as root, which bypasses the permission bits and would
        // make the assertion meaningless rather than failing honestly.
        #[test]
        fn a_socket_we_may_not_open_is_a_permission_problem() {
            if unsafe { libc_geteuid() } == 0 {
                eprintln!("skipped: running as root, which ignores the mode bits");
                return;
            }
            let dir = tempdir();
            let path = dir.path().join("docker.sock");
            let _listener = UnixListener::bind(&path).unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o000))
                .unwrap();
            assert_eq!(probe_unix_socket(&path), DockerUnavailable::PermissionDenied);
        }

        // A socket that answers means the transport is fine and something
        // above it failed — not a stopped daemon, and not advice to start one.
        #[test]
        fn a_socket_that_answers_is_neither() {
            let dir = tempdir();
            let path = dir.path().join("docker.sock");
            let _listener = UnixListener::bind(&path).unwrap();
            assert_eq!(probe_unix_socket(&path), DockerUnavailable::Unreachable);
        }

        // A stale socket file outlives the daemon that created it, so "the
        // file exists" is not evidence that anything is listening.
        #[test]
        fn a_stale_socket_file_is_not_running() {
            let dir = tempdir();
            let path = dir.path().join("docker.sock");
            let listener = UnixListener::bind(&path).unwrap();
            drop(listener);
            assert_eq!(probe_unix_socket(&path), DockerUnavailable::NotRunning);
        }

        #[test]
        fn only_unix_endpoints_are_probed() {
            assert_eq!(unix_socket_path(Some("unix:///var/run/docker.sock")), Some("/var/run/docker.sock"));
            assert_eq!(unix_socket_path(Some("tcp://10.0.0.4:2375")), None);
            assert_eq!(unix_socket_path(Some("unix://")), None);
            assert_eq!(unix_socket_path(None), None);
        }

        // End to end through the classifier: the generic hyper message plus a
        // real refused socket must come out as a permission problem, which is
        // the case that shipped wrong.
        #[test]
        fn the_generic_message_over_a_refused_socket_is_permission_denied() {
            if unsafe { libc_geteuid() } == 0 {
                eprintln!("skipped: running as root");
                return;
            }
            let dir = tempdir();
            let path = dir.path().join("docker.sock");
            let _listener = UnixListener::bind(&path).unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o000))
                .unwrap();
            let endpoint = format!("unix://{}", path.display());
            assert_eq!(
                classify_unavailable(&api(REAL_STOPPED_DAEMON), Some(&endpoint)),
                DockerUnavailable::PermissionDenied
            );
        }

        unsafe extern "C" {
            #[link_name = "geteuid"]
            fn libc_geteuid() -> u32;
        }
    }

    #[test]
    fn classification_ignores_case() {
        assert_eq!(
            classify_unavailable(&api("PERMISSION DENIED"), None),
            DockerUnavailable::PermissionDenied
        );
        assert_eq!(
            classify_unavailable(&api("Connection Refused"), None),
            DockerUnavailable::NotRunning
        );
    }
}
