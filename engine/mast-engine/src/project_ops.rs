//! Per-project operations: env reporting, import, the new-project wizard,
//! lifecycle verbs, user commands, app processes, and log streams.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use mast_compose::ComposeInvocation;
use mast_contract::{
    CaptureReason, ContainerState, EnvEntryView, EnvFinding, EnvReport, ErrorInfo,
    FindingSeverity, LogLine, OperationEventKind, OperationId, PatchEvent, ProjectId,
    ProjectStatus,
};
use tokio::sync::mpsc;

use mast_docker::CommandOutcome;

use crate::diagnostics::COMPOSER_IMAGE;
use crate::lifecycle::LifecycleVerb;
use crate::ops::OpHandle;

/// The app service name Sail scaffolds into every project.
const SAIL_APP_SERVICE: &str = "laravel.test";
use crate::{Engine, ProjectEntry, Redactor, initial_summary, internal_err};

impl Engine {
    /// The tail of `storage/logs/laravel.log`, parsed into grouped entries
    /// (newest first). On demand only, like the env report — log bodies
    /// routinely carry user data. Reads at most the last 256 KiB, so a
    /// months-old multi-gigabyte log answers as fast as a fresh one.
    pub async fn laravel_log(
        &self,
        project: &ProjectId,
    ) -> Result<mast_contract::LaravelLogReport, ErrorInfo> {
        const WINDOW: u64 = 256 * 1024;
        const MAX_ENTRIES: usize = 300;
        let path = {
            let st = self.inner.state.lock().unwrap();
            st.projects
                .get(&project.0)
                .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?
                .record
                .path
                .clone()
        };
        tokio::task::spawn_blocking(move || {
            use std::io::{Read, Seek, SeekFrom};
            let log_path = path.join("storage/logs/laravel.log");
            let Ok(mut file) = std::fs::File::open(&log_path) else {
                return Ok(mast_contract::LaravelLogReport {
                    exists: false,
                    entries: Vec::new(),
                    truncated: false,
                });
            };
            let len = file.metadata().map_err(crate::internal_err)?.len();
            let mut truncated = len > WINDOW;
            if truncated {
                file.seek(SeekFrom::End(-(WINDOW as i64))).map_err(crate::internal_err)?;
            }
            let mut body = String::new();
            // Not read_to_string: a seek can land mid-UTF-8-sequence.
            let mut bytes = Vec::with_capacity(WINDOW as usize);
            file.read_to_end(&mut bytes).map_err(crate::internal_err)?;
            body.push_str(&String::from_utf8_lossy(&bytes));
            let mut parsed = mast_laravel::log::parse_log(&body);
            if parsed.len() > MAX_ENTRIES {
                truncated = true;
                parsed.drain(..parsed.len() - MAX_ENTRIES);
            }
            parsed.reverse();
            let entries = parsed
                .into_iter()
                .map(|e| mast_contract::LaravelLogEntry {
                    timestamp: e.timestamp,
                    environment: e.environment,
                    level: e.level,
                    message: e.message,
                    detail: e.detail,
                })
                .collect();
            Ok(mast_contract::LaravelLogReport { exists: true, entries, truncated })
        })
        .await
        .map_err(crate::internal_err)?
    }

    /// Build the env editor payload: entries with secret flags, the
    /// .env/.env.example diff, and validation findings against the resolved
    /// service names. On demand only — never in snapshots/patches.
    pub async fn env_report(&self, project: &ProjectId) -> Result<EnvReport, ErrorInfo> {
        let (path, service_names) = {
            let st = self.inner.state.lock().unwrap();
            let entry = st
                .projects
                .get(&project.0)
                .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
            // Hostname checks must accept every DNS name a service answers
            // to, not just its key (container_name, network aliases).
            let services = entry
                .model
                .as_ref()
                .map(|m| {
                    m.services
                        .iter()
                        .flat_map(|s| {
                            std::iter::once(s.name.clone()).chain(s.aliases.iter().cloned())
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            (entry.record.path.clone(), services)
        };
        tokio::task::spawn_blocking(move || {
            let env_path = path.join(".env");
            let example_path = path.join(".env.example");
            let env_exists = env_path.is_file();
            let example_exists = example_path.is_file();
            let env_src = std::fs::read_to_string(&env_path).unwrap_or_default();
            let example_src = std::fs::read_to_string(&example_path).unwrap_or_default();
            let env = mast_laravel::EnvFile::parse(&env_src);
            let example = mast_laravel::EnvFile::parse(&example_src);
            let example_keys: Vec<String> =
                example.entries().map(|e| e.key.clone()).collect();

            let entries: Vec<EnvEntryView> = env
                .entries()
                .map(|e| EnvEntryView {
                    secret: mast_laravel::is_secret_key(&e.key),
                    in_example: example_keys.contains(&e.key),
                    key: e.key.clone(),
                    value: e.value.clone(),
                })
                .collect();
            let missing_from_env: Vec<String> = example_keys
                .iter()
                .filter(|k| env.get(k).is_none())
                .cloned()
                .collect();

            let pairs: Vec<(String, String)> =
                entries.iter().map(|e| (e.key.clone(), e.value.clone())).collect();
            let findings = mast_laravel::validate(&pairs, &service_names)
                .into_iter()
                .map(|f| EnvFinding {
                    severity: match f.severity {
                        mast_laravel::Severity::Warning => FindingSeverity::Warning,
                        mast_laravel::Severity::Error => FindingSeverity::Error,
                    },
                    key: f.key,
                    message: f.message,
                })
                .collect();

            Ok(EnvReport { env_exists, example_exists, entries, missing_from_env, findings })
        })
        .await
        .map_err(internal_err)?
    }

    pub(crate) fn project_path(&self, project: &ProjectId) -> Result<PathBuf, ErrorInfo> {
        let st = self.inner.state.lock().unwrap();
        st.projects
            .get(&project.0)
            .map(|e| e.record.path.clone())
            .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })
    }

    pub(crate) fn project_launch_context(
        &self,
        project: &ProjectId,
    ) -> Result<(PathBuf, Option<String>), ErrorInfo> {
        let st = self.inner.state.lock().unwrap();
        let entry = st
            .projects
            .get(&project.0)
            .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
        Ok((entry.record.path.clone(), st.integrations.terminal.clone()))
    }

    /// Lifecycle verbs: validated + project-locked synchronously, then run as
    /// a cancellable operation with streamed output.
    /// Import the project at `path` into the metadata store + live state
    /// (no-op if already imported).
    pub(crate) async fn import_project_at(&self, path: PathBuf) -> Result<(), ErrorInfo> {
        let engine2 = self.clone();
        let record =
            tokio::task::spawn_blocking(move || engine2.inner.deps.store.import_project(&path))
                .await
                .map_err(internal_err)?
                .map_err(|e| ErrorInfo::InvalidInput { message: e.to_string() })?;
        self.with_state(|st, events| {
            if !st.projects.contains_key(&record.id) {
                let entry = ProjectEntry {
                    summary: initial_summary(&record),
                    record,
                    invocation: None,
                    model: None,
                    redactor: Redactor::default(),
                    app_port: None,
                    host_ports: Vec::new(),
                    compose_fingerprint: None,
                    manifest: crate::manifest::Manifest::default(),
                };
                events.push(PatchEvent::ProjectAdded { project: entry.summary.clone() });
                st.projects.insert(entry.record.id.clone(), entry);
            }
        });
        self.hint();
        Ok(())
    }

    /// New-project wizard (M7): the flow the Sail docs describe —
    /// `composer create-project`, `composer require laravel/sail --dev`, then
    /// `php artisan sail:install --php=…`, each run in the official
    /// `composer` image so no PHP is needed on the host. Sail writes the
    /// compose file itself, so every runtime it ships (through 8.5) is
    /// reachable; the retired laravel.build endpoint stopped at 8.4.
    pub(crate) async fn create_project(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        parent: &str,
        name: &str,
        php: &str,
        services: &[String],
    ) -> Result<(), ErrorInfo> {
        // `$services` in Sail's InteractsWithDockerComposeServices.
        const ALLOWED_SERVICES: [&str; 15] = [
            "mysql", "pgsql", "mariadb", "mongodb", "redis", "valkey", "memcached",
            "meilisearch", "typesense", "minio", "rustfs", "mailpit", "rabbitmq", "selenium",
            "soketi",
        ];
        let target = new_project_target(parent, name)?;
        // Runtimes Sail ships in vendor/laravel/sail/runtimes.
        if !["80", "81", "82", "83", "84", "85"].contains(&php) {
            return Err(ErrorInfo::InvalidInput { message: format!("unsupported PHP series {php}") });
        }
        // sail:install takes a dotted version ("8.5"), not our wire form.
        let php_dotted = format!("{}.{}", &php[0..1], &php[1..2]);
        let mut build_services: Vec<&String> = Vec::new();
        for service in services {
            if ALLOWED_SERVICES.contains(&service.as_str()) {
                build_services.push(service);
            } else {
                return Err(ErrorInfo::InvalidInput {
                    message: format!("unknown Sail service \"{service}\""),
                });
            }
        }
        // Sail writes the service blocks in `--with` order, so the click
        // order in the wizard would otherwise leak into the compose file:
        // two projects with the same picks, two different files. Sort into
        // ALLOWED_SERVICES order — Sail's own catalog order, and the order the
        // chips are listed in — and drop repeats. The app service is written
        // first by Sail regardless, which is where it belongs.
        build_services.sort_by_key(|s| ALLOWED_SERVICES.iter().position(|a| a == &s.as_str()));
        build_services.dedup();

        if !self.inner.state.lock().unwrap().docker.available {
            return Err(ErrorInfo::InvalidInput {
                message: "docker is not reachable — the installer runs in a container".into(),
            });
        }

        let redactor = Redactor::default();
        let (uid, gid) = crate::diagnostics::uid_gid();
        // Composer writes its cache to $COMPOSER_HOME; the default is
        // unwritable when the container runs as the host user.
        let composer_run = |mount: &Path, entrypoint: Option<&str>| -> Vec<String> {
            let mut argv: Vec<String> = ["docker", "run", "--rm", "-u"].map(String::from).into();
            argv.push(format!("{uid}:{gid}"));
            argv.extend(["-e".into(), "COMPOSER_HOME=/tmp".into(), "-v".into()]);
            argv.push(format!("{}:/app", mount.display()));
            argv.extend(["-w".into(), "/app".into()]);
            if let Some(entrypoint) = entrypoint {
                argv.extend(["--entrypoint".into(), entrypoint.into()]);
            }
            argv.push(COMPOSER_IMAGE.into());
            argv
        };
        // Long: the first run pulls the image and the whole framework.
        let long = Duration::from_secs(30 * 60);
        let app_service = format!("{name}.test");

        // Everything that writes into `target` runs here so one failure — a
        // cancel included — can undo the lot. Cleanup is only safe because the
        // existence check above refused to start unless the path was free, so
        // nothing under it predates this operation.
        let scaffold: Result<(), ErrorInfo> = async {
            self.emit_op(
                handle,
                op,
                OperationEventKind::Output {
                    line: format!(
                        "creating {name} in {parent} (first run pulls the composer image)"
                    ),
                    stderr: false,
                },
            );
            let mut create = composer_run(&PathBuf::from(parent), None);
            create.extend(
                ["create-project", "laravel/laravel", name, "--no-interaction"].map(String::from),
            );
            self.run_streamed_command(handle, op, &create, None, &redactor, long).await?;

            if !target.is_dir() {
                return Err(ErrorInfo::Internal {
                    message: format!("composer finished but {} was not created", target.display()),
                });
            }

            self.emit_op(
                handle,
                op,
                OperationEventKind::Output {
                    line: "requiring laravel/sail".into(),
                    stderr: false,
                },
            );
            let mut require = composer_run(&target, None);
            require
                .extend(["require", "laravel/sail", "--dev", "--no-interaction"].map(String::from));
            self.run_streamed_command(handle, op, &require, None, &redactor, long).await?;

            // `--with` is always passed. Sail's non-interactive fallback when
            // the flag is absent is its own default set — mysql, redis,
            // selenium, mailpit — so omitting it on an empty selection quietly
            // installs four services nobody picked. `none` is Sail's spelling
            // for "the app container and nothing else".
            let with = if build_services.is_empty() {
                "none".to_string()
            } else {
                build_services.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(",")
            };
            // Sail rewrites the DB_* block only when one of its three
            // relational services is installed; otherwise the skeleton's
            // SQLite survives, already migrated by composer's
            // post-create-project-cmd. Mirror that condition so the wizard can
            // say which database the project was born with — and pin it below.
            let sqlite = !build_services
                .iter()
                .any(|s| matches!(s.as_str(), "mysql" | "mariadb" | "pgsql"));
            self.emit_op(
                handle,
                op,
                OperationEventKind::Output {
                    line: format!("sail:install --with={with} --php={php_dotted}"),
                    stderr: false,
                },
            );
            let mut install = composer_run(&target, Some("php"));
            install.extend(["artisan", "sail:install"].map(String::from));
            install.push(format!("--with={with}"));
            install.push(format!("--php={php_dotted}"));
            install.push("--no-interaction".into());
            self.run_streamed_command(handle, op, &install, None, &redactor, long).await?;

            if sqlite {
                self.emit_op(
                    handle,
                    op,
                    OperationEventKind::Output {
                        line: "no database service selected — keeping SQLite at \
                               database/database.sqlite (already migrated)"
                            .into(),
                        stderr: false,
                    },
                );
            }

            // Sail names the app service `laravel.test` in every project it
            // scaffolds, which is ambiguous the moment you run more than one.
            // Rename it after the app itself, and point APP_SERVICE at the new
            // name so the `sail` script still finds the container.
            //
            // WWWUSER/WWWGROUP are exported by that same `sail` script rather
            // than by compose. Mast drives `docker compose` directly, so without
            // them the build arg and container env interpolate empty and files
            // written inside the container land with the wrong owner on Linux.
            // Written before the rename so compose validation sees them set.
            self.emit_op(
                handle,
                op,
                OperationEventKind::Output {
                    line: format!(
                        "setting APP_SERVICE={app_service}, WWWUSER={uid}, WWWGROUP={gid}"
                    ),
                    stderr: false,
                },
            );
            let env_path = target.join(".env");
            let backups = self.inner.deps.store.backups_dir();
            let fixed_url = tokio::task::spawn_blocking({
                let app_service = app_service.clone();
                let target = target.clone();
                move || -> Result<Option<String>, mast_laravel::EnvWriteError> {
                    // A born project must come out healthy — the doctors are
                    // for drift, not for the wizard's own output:
                    // (1) Laravel's writable directories, unconditionally —
                    // scaffolding through a containerized composer over a
                    // bind mount has arrived without them (the tempnam-500
                    // field case), and create_dir_all is free when they
                    // already exist.
                    for dir in [
                        "storage/framework/cache/data",
                        "storage/framework/sessions",
                        "storage/framework/views",
                        "storage/logs",
                        "bootstrap/cache",
                    ] {
                        let _ = std::fs::create_dir_all(target.join(dir));
                    }
                    // (2) SQLite, when no relational service was picked.
                    // Sail leaves DB_CONNECTION alone in that case, so the
                    // skeleton's sqlite is already correct — this just makes
                    // it explicit, and recreates the file if the create-project
                    // scripts ever fail to.
                    if sqlite {
                        let db = target.join("database").join("database.sqlite");
                        if !db.exists() {
                            let _ = std::fs::File::create(&db);
                        }
                    }
                    let mut fixed_url = None;
                    mast_laravel::edit_env_file(&env_path, Some(&backups), |f| {
                        fixed_url = reconcile_bootstrap_url(f)?;
                        if sqlite {
                            f.set("DB_CONNECTION", "sqlite")?;
                        }
                        f.set("APP_SERVICE", &app_service)?;
                        f.set("WWWUSER", &uid.to_string())?;
                        f.set("WWWGROUP", &gid.to_string())
                    })?;
                    Ok(fixed_url)
                }
            })
            .await
            .map_err(internal_err)?
            .map_err(crate::env_write_error)?;
            if let Some(change) = fixed_url {
                self.emit_op(
                    handle,
                    op,
                    OperationEventKind::Output {
                        line: format!("reconciled the app URL and port: set {change}"),
                        stderr: false,
                    },
                );
            }

            self.rename_service(handle, op, &target, SAIL_APP_SERVICE, &app_service).await?;
            self.force_php_root_for_windows(handle, op, &target, &app_service).await
        }
        .await;
        self.discard_scaffold_on_error(handle, op, &target, scaffold).await?;

        self.import_project_at(target.clone()).await?;

        self.emit_op(
            handle,
            op,
            OperationEventKind::Output {
                line: format!("{name} created and imported"),
                stderr: false,
            },
        );
        Ok(())
    }

    /// Undo a failed or cancelled scaffold by removing the directory it was
    /// building.
    ///
    /// Only ever called on a path [`create_project`] refused to touch unless it
    /// was free, so the whole tree was written by this operation — there is no
    /// pre-existing work to lose. A cleanup failure is reported but never
    /// replaces the error that caused it.
    async fn discard_scaffold_on_error(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        target: &Path,
        result: Result<(), ErrorInfo>,
    ) -> Result<(), ErrorInfo> {
        let Err(err) = result else { return Ok(()) };
        if target.is_dir() {
            self.emit_op(
                handle,
                op,
                OperationEventKind::Output {
                    line: format!("removing the partly-created {}", target.display()),
                    stderr: false,
                },
            );
            let path = target.to_path_buf();
            let removed =
                tokio::task::spawn_blocking(move || std::fs::remove_dir_all(path)).await;
            if let Ok(Err(e)) = removed {
                self.emit_op(
                    handle,
                    op,
                    OperationEventKind::Output {
                        line: format!("could not remove {}: {e}", target.display()),
                        stderr: true,
                    },
                );
            }
        }
        Err(err)
    }

    /// Rename a compose service through the full write transaction (validated
    /// by `docker compose`, backed up, refused on an external edit). Used on
    /// the freshly scaffolded project, which is not imported yet, so the
    /// invocation is resolved straight from the directory.
    /// Windows bind mounts hand every project file to root and silently
    /// ignore chmod, so the sail user PHP runs as can never write storage/ —
    /// a fresh project 500s on its first page ("tempnam(): file created in
    /// the system's temporary directory"). Bake sail's own answer in at
    /// birth: SUPERVISOR_PHP_USER=root through the compose file (the stub
    /// does not forward it from `.env`). Runtime-gated so a project born on
    /// Windows is immune; elsewhere the uid/gid parity story already works.
    async fn force_php_root_for_windows(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        dir: &Path,
        service: &str,
    ) -> Result<(), ErrorInfo> {
        if !cfg!(windows) {
            return Ok(());
        }
        let env = self.inner.deps.process_env.clone();
        let invocation = tokio::task::spawn_blocking({
            let dir = dir.to_path_buf();
            move || mast_compose::resolve_invocation(&dir, &env)
        })
        .await
        .map_err(internal_err)?
        .map_err(internal_err)?;
        let file = invocation
            .files
            .first()
            .map(|f| f.path.clone())
            .ok_or(ErrorInfo::Internal { message: "invocation has no files".into() })?;
        let source = std::fs::read_to_string(&file).map_err(internal_err)?;
        use mast_yaml_edit::{Edit, key};
        let env_path = vec![key("services"), key(service), key("environment")];
        let candidates = vec![
            Edit::InsertMapKey {
                path: env_path.clone(),
                key: "SUPERVISOR_PHP_USER".into(),
                value: "'root'".into(),
            },
            Edit::InsertSeqItem { path: env_path, value: "SUPERVISOR_PHP_USER=root".into() },
            Edit::InsertMapBlock {
                path: vec![key("services"), key(service)],
                key: "environment".into(),
                lines: vec!["SUPERVISOR_PHP_USER: 'root'".into()],
            },
        ];
        let Some(chosen) =
            candidates.into_iter().find(|e| mast_yaml_edit::apply(&source, e).is_ok())
        else {
            // Non-fatal: the writability doctor and its repair catch this
            // after the first start.
            return Ok(());
        };
        self.write_compose(
            &invocation,
            &file,
            &[chosen],
            vec![format!("{service}: environment SUPERVISOR_PHP_USER -> root")],
        )
        .await?;
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output {
                line: format!(
                    "{service}: PHP runs as root in-container — Windows bind mounts are \
                     root-owned and ignore chmod"
                ),
                stderr: false,
            },
        );
        Ok(())
    }

    async fn rename_service(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        dir: &Path,
        from: &str,
        to: &str,
    ) -> Result<(), ErrorInfo> {
        let env = self.inner.deps.process_env.clone();
        let invocation = tokio::task::spawn_blocking({
            let dir = dir.to_path_buf();
            move || mast_compose::resolve_invocation(&dir, &env)
        })
        .await
        .map_err(internal_err)?
        .map_err(internal_err)?;
        let file = invocation
            .files
            .first()
            .map(|f| f.path.clone())
            .ok_or(ErrorInfo::Internal { message: "invocation has no files".into() })?;

        let edits = [mast_yaml_edit::Edit::RenameKey {
            path: vec![mast_yaml_edit::key("services"), mast_yaml_edit::key(from)],
            to: to.to_string(),
        }];
        let backups = self.inner.deps.store.backups_dir();
        mast_compose::apply_compose_edit(&invocation, &file, &edits, Some(&backups))
            .await
            .map_err(|e| match e {
                mast_compose::ComposeEditError::ConflictExternalEdit => {
                    ErrorInfo::Conflict { message: e.to_string() }
                }
                other => ErrorInfo::InvalidInput { message: other.to_string() },
            })?;
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output {
                line: format!("renamed service {from} to {to} in {}", file.display()),
                stderr: false,
            },
        );
        Ok(())
    }

    pub(crate) fn process_context(
        &self,
        project: &ProjectId,
    ) -> Result<(ComposeInvocation, PathBuf, Redactor), ErrorInfo> {
        let st = self.inner.state.lock().unwrap();
        let entry = st
            .projects
            .get(&project.0)
            .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
        let invocation = entry.invocation.clone().ok_or_else(|| ErrorInfo::InvalidInput {
            message: "project not resolved yet".into(),
        })?;
        Ok((invocation, entry.record.path.clone(), entry.redactor.clone()))
    }

    /// Start a Laravel app process: `sail artisan …` (terminal parity) for
    /// sail projects, `docker compose exec -T <app> php artisan …` otherwise.
    /// Watches application code until the process exits or is stopped.
    pub(crate) async fn start_process(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        project: &ProjectId,
        process: &str,
    ) -> Result<(), ErrorInfo> {
        if self.is_host(project) {
            return self.host_worker(handle, op, project, process).await;
        }
        let def = mast_laravel::processes::process_def(process).ok_or_else(|| {
            ErrorInfo::InvalidInput { message: format!("unknown process {process}") }
        })?;
        let (invocation, dir, redactor) = self.process_context(project)?;
        let _run = crate::supervise::ProcessRun::register(self, project, process, op)?;
        if let Err(error) = self.retry_failed_cleanup(
            project, crate::custom_command::CleanupTarget::Process(process.to_string()),
        ).await {
            handle.cancel_failed.store(true, std::sync::atomic::Ordering::Relaxed);
            return Err(error);
        }
        let app_service = app_service_of(&dir);
        let argv = match &invocation.runner {
            mast_compose::Runner::Sail { script } if cfg!(unix) => {
                let mut argv = vec![script.to_string_lossy().into_owned(), "artisan".into()];
                argv.extend(def.artisan.iter().map(|s| s.to_string()));
                argv
            }
            _ => {
                let mut tail = vec!["php".to_string(), "artisan".to_string()];
                tail.extend(def.artisan.iter().map(|s| s.to_string()));
                compose_exec_argv(&invocation, &app_service, &tail)
            }
        };
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output { line: format!("$ {}", argv.join(" ")), stderr: false },
        );
        let container = self.process_container_id(project, &app_service);
        let stop_argv = process_stop_argv(&invocation, &app_service, def, container.as_deref());
        let result = self
            .supervise_process(handle, op, def, &argv, &stop_argv, &dir, &redactor)
            .await;
        if handle.cancel_failed.load(std::sync::atomic::Ordering::Relaxed) {
            self.inner.failed_cleanup.lock().unwrap().insert(
                (project.0.clone(), crate::custom_command::CleanupTarget::Process(process.to_string())),
                crate::custom_command::FailedCleanup { argv: stop_argv, dir, operation: op },
            );
        }
        self.hint();
        result
    }

    /// Stop a Laravel app process by cmdline match inside the app container —
    /// SIGTERM, catching terminal-started instances too (killing a
    /// `docker exec` client never kills the in-container process).
    pub(crate) async fn stop_process(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        project: &ProjectId,
        process: &str,
    ) -> Result<(), ErrorInfo> {
        if self.is_host(project) {
            return self.stop_host_worker(project, process).await;
        }
        let def = mast_laravel::processes::process_def(process).ok_or_else(|| {
            ErrorInfo::InvalidInput { message: format!("unknown process {process}") }
        })?;
        // End the supervisor before signalling the daemon, otherwise an
        // overlapping file change could immediately bring it back.
        let (_stopping, active) = crate::supervise::ProcessRun::stopping(self, project, process, op);
        let cleaned = if let Some(active) = active {
            self.cancel(active)?;
            let mut events = self.operation_events(active)?;
            tokio::time::timeout(Duration::from_secs(25), async {
                while let Some(event) = events.next().await {
                    match event.kind {
                        OperationEventKind::Cancelled => return Ok(true),
                        OperationEventKind::Completed => return Ok(false),
                        OperationEventKind::Failed { error } => {
                            handle.cancel_failed.store(true, std::sync::atomic::Ordering::Relaxed);
                            return Err(ErrorInfo::Internal { message: error });
                        }
                        _ => {}
                    }
                }
                Err(ErrorInfo::Internal {
                    message: "process operation ended without a terminal event".into(),
                })
            })
            .await
            .map_err(|_| ErrorInfo::Internal {
                message: format!("{} is still stopping", def.title),
            })??
        } else {
            false
        };
        if !cleaned {
            // Retry the original container identity before resolving current
            // project metadata: a moved directory must not prevent Stop.
            let target = crate::custom_command::CleanupTarget::Process(process.to_string());
            let retried = match self.retry_failed_cleanup(project, target.clone()).await {
                Ok(retried) => retried,
                Err(error) => {
                    handle.cancel_failed.store(true, std::sync::atomic::Ordering::Relaxed);
                    return Err(error);
                }
            };
            if !retried {
                let (invocation, dir, _) = self.process_context(project)?;
                let app_service = app_service_of(&dir);
                let container = self.process_container_id(project, &app_service);
                let stop_argv = process_stop_argv(&invocation, &app_service, def, container.as_deref());
                if let Err(error) = run_process_stop(&stop_argv, &dir).await {
                    handle.cancel_failed.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.inner.failed_cleanup.lock().unwrap().insert(
                        (project.0.clone(), target),
                        crate::custom_command::FailedCleanup { argv: stop_argv, dir, operation: op },
                    );
                    return Err(error);
                }
            }
        }
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output {
                line: format!("{} stopped", def.title),
                stderr: false,
            },
        );
        self.hint();
        Ok(())
    }

    fn process_container_id(&self, project: &ProjectId, app_service: &str) -> Option<String> {
        self.inner.state.lock().unwrap().projects.get(&project.0)
            .and_then(|entry| entry.summary.services.iter().find(|service| service.name == app_service))
            .and_then(|service| service.container_id.clone())
    }

    /// Stop copies of command `name` that an earlier Mast session left running
    /// in the app container, so running it replaces them rather than adding a
    /// second. Quitting Mast never ends what its `docker exec`s started, so
    /// without this every relaunch's auto-start doubles the dev stack. Only
    /// runs whose record names this exact command qualify; nothing started
    /// outside Mast is touched. Finding them is best-effort — a failed scan
    /// starts the command as before — but a leftover that will not stop
    /// stops the run.
    async fn replace_leftovers(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        project: &ProjectId,
        container: &str,
        name: &str,
    ) -> Result<(), ErrorInfo> {
        let argv: Vec<String> = ["docker", "exec", container, "sh", "-c", crate::inventory::SCAN_SCRIPT]
            .map(String::from)
            .into();
        let Ok(out) =
            mast_docker::run_command(&argv, None, &[], Duration::from_secs(5), 1024 * 1024).await
        else {
            return Ok(());
        };
        let Some(scan) = out.success().then(|| crate::inventory::parse(&out.stdout)).flatten() else {
            return Ok(());
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let wanted = crate::custom_command::record_name(name);
        let leftovers = crate::inventory::runs(&scan, &self.live_in(&project.0), now)
            .into_iter()
            .filter(|run| {
                matches!(&run.owner, mast_contract::ContainerRunOwner::EarlierMast { command } if *command == wanted)
            });
        for run in leftovers {
            self.emit_op(
                handle,
                op,
                OperationEventKind::Output {
                    line: format!(
                        "stopping the {name} an earlier Mast session left running ({} processes)",
                        run.process_count
                    ),
                    stderr: false,
                },
            );
            let stop: Vec<String> = vec![
                "docker".into(),
                "exec".into(),
                container.into(),
                "sh".into(),
                "-c".into(),
                crate::inventory::stop_tree_script(run.pid, run.start_ticks),
            ];
            run_process_stop(&stop, Path::new("")).await?;
        }
        Ok(())
    }

    /// The container whose processes the card lists — reconcile's choice:
    /// the app service, else the one service named like an app, else the
    /// only service there is.
    pub(crate) fn inventory_container(&self, project: &ProjectId) -> Option<String> {
        let path = self.inner.state.lock().unwrap().projects.get(&project.0)?.record.path.clone();
        let app_service = app_service_of(&path);
        let st = self.inner.state.lock().unwrap();
        let services: Vec<&mast_contract::ServiceState> = st
            .projects
            .get(&project.0)?
            .summary
            .services
            .iter()
            .filter(|service| service.state == Some(mast_contract::ContainerState::Running))
            .collect();
        let chosen = services
            .iter()
            .find(|service| service.name == app_service)
            .or_else(|| services.iter().find(|service| service.name.contains("app")))
            .or_else(|| if services.len() == 1 { services.first() } else { None })?;
        chosen.container_id.clone()
    }

    /// Stop one process tree in the app container, as listed on the card —
    /// whoever started it. Identified by root PID and start time, so a
    /// listing that has gone stale can never reach a different process.
    pub(crate) async fn stop_container_run(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        project: &ProjectId,
        pid: u32,
        start_ticks: u64,
    ) -> Result<(), ErrorInfo> {
        let container = self.inventory_container(project).ok_or_else(|| ErrorInfo::InvalidInput {
            message: "the app container is not running".into(),
        })?;
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output {
                line: format!("stopping process {pid} and everything it started"),
                stderr: false,
            },
        );
        let argv: Vec<String> = vec![
            "docker".into(),
            "exec".into(),
            container,
            "sh".into(),
            "-c".into(),
            crate::inventory::stop_tree_script(pid, start_ticks),
        ];
        let result = run_process_stop(&argv, Path::new("")).await;
        self.hint();
        result?;
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output { line: "stopped".into(), stderr: false },
        );
        Ok(())
    }

    /// Run one user-defined command (M7.5): whitespace-split argv, no shell;
    /// `sail` resolves to vendor/bin/sail; cwd = project dir; streamed +
    /// cancellable (dev servers run until stopped).
    pub(crate) async fn run_project_command(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        project: &ProjectId,
        name: &str,
    ) -> Result<(), ErrorInfo> {
        let (path, redactor, cmd, invocation) = {
            let st = self.inner.state.lock().unwrap();
            let entry = st
                .projects
                .get(&project.0)
                .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
            // The summary's list is the merged view — saved commands plus
            // whatever the committed mast.yml contributes.
            let cmd = entry
                .summary
                .commands
                .iter()
                .find(|c| c.name == name)
                .cloned()
                .ok_or(ErrorInfo::NotFound { what: format!("command \"{name}\"") })?;
            (entry.record.path.clone(), entry.redactor.clone(), cmd, entry.invocation.clone())
        };
        let command = cmd.command.clone();
        let cwd = cmd.cwd.clone();
        // A terminal failure can still have a live container process behind
        // it. Retrying Run must finish that exact process family's cleanup
        // before a replacement is allowed to start.
        if let Err(error) = self.retry_failed_cleanup(
            project, crate::custom_command::CleanupTarget::Command(name.to_string()),
        ).await {
            handle.cancel_failed.store(true, std::sync::atomic::Ordering::Relaxed);
            return Err(error);
        }
        let mut argv: Vec<String> = command.split_whitespace().map(String::from).collect();
        let mut stop_argv = None;
        // Held until the command ends, so the card can tell this run's
        // processes from everyone else's.
        let mut _registration: Option<CommandRunRegistration> = None;
        if argv.is_empty() {
            return Err(ErrorInfo::InvalidInput { message: "empty command".into() });
        }
        // A command on this machine may serve a domain; one in the app
        // container is reached through the app's.
        let on_host = argv[0] != "sail";
        // A relative override walks from the project; absolute stands alone.
        // Resolved at run time, not save time — the sibling repo may be
        // cloned after the command is.
        let run_dir = match &cwd {
            Some(dir) => {
                let resolved = path.join(dir);
                let resolved = resolved.canonicalize().map_err(|_| ErrorInfo::InvalidInput {
                    message: format!(
                        "working directory {} does not exist (from \"{dir}\")",
                        resolved.display()
                    ),
                })?;
                if !resolved.is_dir() {
                    return Err(ErrorInfo::InvalidInput {
                        message: format!("{} is not a directory", resolved.display()),
                    });
                }
                resolved
            }
            None => path.clone(),
        };
        if argv[0] == "sail" {
            if cwd.is_some() {
                return Err(ErrorInfo::InvalidInput {
                    message: "sail commands only work from the project root — leave the \
                              working directory empty"
                        .into(),
                });
            }
            let script = path.join("vendor/bin/sail");
            if !script.is_file() {
                return Err(ErrorInfo::InvalidInput {
                    message: "vendor/bin/sail not found — bootstrap the project first \
                              (Diagnostics offers a containerized composer install)"
                        .into(),
                });
            }
            let app_service = app_service_of(&path);
            let container = self.process_container_id(project, &app_service);
            if let Some(managed) = crate::custom_command::prepare(
                &path, invocation.as_ref(), &app_service, container.as_deref(), name, &argv[1..], op,
            )? {
                if let Some(container) = &container {
                    self.replace_leftovers(handle, op, project, container, name).await?;
                }
                _registration = Some(CommandRunRegistration::new(self, &managed.run, project, name));
                argv = managed.argv;
                stop_argv = Some(managed.stop_argv);
            } else {
                #[cfg(unix)]
                {
                    argv[0] = script.to_string_lossy().into_owned();
                }
                // Windows cannot execute the bash wrapper. Compose verbs
                // use the resolved invocation, as Sail's passthrough does.
                #[cfg(not(unix))]
                {
                    let invocation = invocation.ok_or_else(|| ErrorInfo::InvalidInput {
                        message: "project not resolved yet".into(),
                    })?;
                    argv = sail_fallback_argv(&invocation, &app_service, &argv[1..])
                        .ok_or_else(|| ErrorInfo::InvalidInput {
                            message: "sail needs a subcommand".into(),
                        })?;
                }
            }
        }
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output {
                line: if run_dir == path {
                    format!("$ {command}")
                } else {
                    format!("$ {command}  (in {})", run_dir.display())
                },
                stderr: false,
            },
        );
        // After the echoed command line: only what the command prints says
        // where it serves.
        let _announces = on_host
            .then(|| crate::command_https::AnnounceGuard::new(self, handle, project, name));
        if cmd.auto_restart || !cmd.restart_when_changed.is_empty() || stop_argv.is_some() {
            let result = self.supervise_command(handle, op, &cmd, &argv, &run_dir, &redactor, stop_argv.as_deref()).await;
            if handle.cancel_failed.load(std::sync::atomic::Ordering::Relaxed)
                && let Some(argv) = stop_argv
            {
                self.inner.failed_cleanup.lock().unwrap().insert(
                    (project.0.clone(), crate::custom_command::CleanupTarget::Command(name.to_string())),
                    crate::custom_command::FailedCleanup { argv, dir: run_dir, operation: op },
                );
            }
            return result;
        }
        // A week ≈ unbounded: dev servers run until the user stops them.
        self.run_streamed_command(handle, op, &argv, Some(&run_dir), &redactor, Duration::from_secs(7 * 24 * 3600))
            .await
    }

    /// Move the project's saved commands into a committed `mast.yml`. After
    /// the export a command lives in exactly one place: the file the repo
    /// carries. The saved list is cleared — leaving copies behind would make
    /// every later edit a question of which one wins.
    pub(crate) async fn export_project_manifest(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        project: &ProjectId,
    ) -> Result<(), ErrorInfo> {
        let (dir, saved) = {
            let st = self.inner.state.lock().unwrap();
            let entry = st
                .projects
                .get(&project.0)
                .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
            (entry.record.path.clone(), crate::commands_to_contract(&entry.record))
        };
        if saved.is_empty() {
            return Err(ErrorInfo::InvalidInput {
                message: "no saved commands to share — add one first".into(),
            });
        }
        if let Some(existing) = crate::manifest::manifest_path(&dir) {
            return Err(ErrorInfo::InvalidInput {
                message: format!(
                    "{} already exists — add your commands there directly",
                    existing.file_name().unwrap_or_default().to_string_lossy()
                ),
            });
        }
        let path = dir.join(crate::manifest::MANIFEST_NAMES[0]);
        let body = crate::manifest::render(&saved);
        let result = std::fs::write(&path, &body)
            .map_err(|e| ErrorInfo::Internal { message: format!("cannot write mast.yml: {e}") });
        self.record_config_write(
            &path,
            saved.iter().map(|c| format!("{}: {}", c.name, c.command)).collect(),
            &result,
        );
        result?;
        let all = self.with_state(|st, events| {
            if let Some(entry) = st.projects.get_mut(&project.0) {
                entry.record.commands.clear();
                entry.manifest = crate::manifest::parse(&body);
                entry.summary.commands = entry.manifest.commands.clone();
                events.push(PatchEvent::ProjectUpdated { project: entry.summary.clone() });
            }
            st.projects.values().map(|e| e.record.clone()).collect::<Vec<_>>()
        });
        self.inner.deps.store.save_projects(&all).map_err(internal_err)?;
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output {
                line: format!(
                    "wrote {} — commit it and every clone of this repo gets these commands",
                    path.display()
                ),
                stderr: false,
            },
        );
        Ok(())
    }

    pub(crate) fn dispatch_lifecycle(
        &self,
        project: ProjectId,
        verb: LifecycleVerb,
        service: Option<String>,
    ) -> Result<OperationId, ErrorInfo> {
        if service.is_none() && self.is_host(&project) {
            return self.dispatch_host(project, verb);
        }
        let (invocation, redactor, project_name, orphan_container, orphan_running, orphan_remove) = {
            let st = self.inner.state.lock().unwrap();
            let entry = st
                .projects
                .get(&project.0)
                .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
            let invocation = entry.invocation.clone().ok_or_else(|| ErrorInfo::InvalidInput {
                message: entry
                    .summary
                    .resolution_error
                    .clone()
                    .unwrap_or_else(|| "project not resolved yet".into()),
            })?;
            if entry.summary.framework.is_some_and(mast_contract::Framework::uses_host) {
                let dir = &entry.record.path;
                crate::host_setup::ensure_checkout(
                    dir,
                    &mast_compose::parse_env_file(&dir.join(".env")),
                )?;
            }
            // An orphaned service (observed container, gone from the compose
            // file) cannot be addressed through compose — its verb goes
            // straight to the docker CLI against the container.
            let orphan_container = service.as_deref().and_then(|name| {
                entry
                    .summary
                    .services
                    .iter()
                    .find(|s| s.orphaned && s.name == name)
                    .and_then(|s| s.container_id.clone())
            });
            // A whole-project stop must reach the leftovers too, or "Stop"
            // leaves half the project running (the post-git-pull trap).
            let orphan_running: Vec<(String, String)> =
                if service.is_none() && verb == LifecycleVerb::Stop {
                    entry
                        .summary
                        .services
                        .iter()
                        .filter(|s| {
                            s.orphaned
                                && matches!(
                                    s.state,
                                    Some(
                                        ContainerState::Running
                                            | ContainerState::Restarting
                                            | ContainerState::Paused
                                    )
                                )
                        })
                        .filter_map(|s| s.container_id.clone().map(|id| (s.name.clone(), id)))
                        .collect()
                } else {
                    Vec::new()
                };
            // A whole-project rebuild reaps every observed leftover itself,
            // before compose runs — any state, not just running.
            let orphan_remove: Vec<(String, String)> =
                if service.is_none() && verb == LifecycleVerb::Rebuild {
                    entry
                        .summary
                        .services
                        .iter()
                        .filter(|s| s.orphaned)
                        .filter_map(|s| s.container_id.clone().map(|id| (s.name.clone(), id)))
                        .collect()
                } else {
                    Vec::new()
                };
            (
                invocation,
                entry.redactor.clone(),
                entry.summary.name.clone(),
                orphan_container,
                orphan_running,
                orphan_remove,
            )
        };
        if orphan_container.is_some() && verb == LifecycleVerb::Rebuild {
            return Err(ErrorInfo::InvalidInput {
                message: format!(
                    "{} is no longer in the compose file — Rebuild the whole project to \
                     replace it",
                    service.as_deref().unwrap_or_default()
                ),
            });
        }
        // A deliberate new operation supersedes any crash notice.
        self.inner.crash_notices.lock().unwrap().remove(&project.0);
        {
            let mut busy = self.inner.busy_projects.lock().unwrap();
            if !busy.insert(project.0.clone()) {
                return Err(ErrorInfo::Conflict {
                    message: format!("an operation is already running on {}", project.0),
                });
            }
        }

        let (id, handle) = self.new_operation();
        let engine = self.clone();
        tokio::spawn(async move {
            // Journaled for crash recovery; removed on any terminal event.
            // (Effect context — small sync writes to the metadata store.)
            let _ = engine.inner.deps.store.journal_push(mast_project::OperationJournalEntry {
                operation: id.0,
                project_id: project.0.clone(),
                verb: match &service {
                    Some(service) => format!("{} {service}", verb.label()),
                    None => verb.label().to_string(),
                },
                started_unix: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            });
            engine.emit_op(&handle, id, OperationEventKind::Started);
            // Whole-project starts flip status optimistically; per-service
            // verbs let observation settle the service's state instead. A
            // rebuild ends with everything up, and its port preflight matters
            // most of all — a stale config is exactly when ports moved.
            if service.is_none()
                && matches!(
                    verb,
                    LifecycleVerb::Up | LifecycleVerb::Restart | LifecycleVerb::Rebuild
                )
            {
                engine.with_state(|st, events| {
                    if let Some(entry) = st.projects.get_mut(&project.0)
                        && entry.summary.status != ProjectStatus::Starting
                    {
                        entry.summary.status = ProjectStatus::Starting;
                        events.push(PatchEvent::ProjectStatusChanged {
                            id: project.clone(),
                            status: ProjectStatus::Starting,
                        });
                    }
                });
                engine.preflight_ports(&handle, id, &project, "").await;
            }

            // Capture before the command, not after: `restart` reuses the
            // container but `rebuild` recreates it, and a removed container
            // takes its log with it. `Up` is excluded — there is nothing to
            // post-mortem about a container that is about to start.
            if matches!(verb, LifecycleVerb::Stop | LifecycleVerb::Restart | LifecycleVerb::Rebuild)
            {
                let reason = CaptureReason::Teardown { verb: verb.label().to_string() };
                let requests = match &service {
                    Some(service) => {
                        engine.capture_request(&project, service, reason).into_iter().collect()
                    }
                    None => engine.capture_requests_for_project(&project, reason),
                };
                for request in requests {
                    engine.run_capture(request).await;
                }
            }

            let (line_tx, mut line_rx) = mpsc::channel::<mast_docker::OutputLine>(256);
            let forwarder = {
                let engine = engine.clone();
                let handle = handle.clone();
                let redactor = redactor.clone();
                tokio::spawn(async move {
                    while let Some(line) = line_rx.recv().await {
                        engine.emit_op(
                            &handle,
                            id,
                            OperationEventKind::Output {
                                line: redactor.redact(&line.line),
                                stderr: line.stderr,
                            },
                        );
                    }
                })
            };

            let label = match &service {
                Some(service) => {
                    format!("{} {project_name} ({service})", capitalize(verb.label()))
                }
                None => format!("{} {project_name}", capitalize(verb.label())),
            };
            let result = crate::history::with_context(
                crate::history::CommandContext {
                    label,
                    project: Some(project.clone()),
                    operation: Some(id),
                },
                async {
                    if let Some(container_id) = &orphan_container {
                        // The file no longer knows this service — drive the
                        // container itself.
                        return engine
                            .inner
                            .deps
                            .runner
                            .run_container(
                                verb,
                                container_id,
                                line_tx.clone(),
                                handle.cancel.clone(),
                            )
                            .await;
                    }
                    // Rebuild reaps observed leftovers itself before compose
                    // runs. `--remove-orphans` stays as the backstop for
                    // leftovers Mast never saw, but it stumbles over a
                    // half-torn one ("is not connected to the network"),
                    // while removal by id has no bookkeeping to trip on. A
                    // failed removal is only logged — compose gets its
                    // chance at it next.
                    for (name, container_id) in &orphan_remove {
                        let _ = line_tx
                            .send(mast_docker::OutputLine {
                                line: format!("removing {name} (no longer in the compose file)"),
                                stderr: false,
                            })
                            .await;
                        if let Ok(CommandOutcome::Cancelled) = engine
                            .inner
                            .deps
                            .runner
                            .remove_container(container_id, line_tx.clone(), handle.cancel.clone())
                            .await
                        {
                            return Ok(CommandOutcome::Cancelled);
                        }
                    }
                    let mut outcome = engine
                        .inner
                        .deps
                        .runner
                        .run(
                            &invocation,
                            verb,
                            service.as_deref(),
                            line_tx.clone(),
                            handle.cancel.clone(),
                        )
                        .await;
                    for (name, container_id) in &orphan_running {
                        let _ = line_tx
                            .send(mast_docker::OutputLine {
                                line: format!("stopping {name} (no longer in the compose file)"),
                                stderr: false,
                            })
                            .await;
                        match engine
                            .inner
                            .deps
                            .runner
                            .run_container(
                                LifecycleVerb::Stop,
                                container_id,
                                line_tx.clone(),
                                handle.cancel.clone(),
                            )
                            .await
                        {
                            Ok(CommandOutcome::Exited(0)) => {}
                            Ok(CommandOutcome::Cancelled) => {
                                outcome = Ok(CommandOutcome::Cancelled);
                                break;
                            }
                            // The compose verb's own failure stays the
                            // headline; a leftover that would not stop only
                            // fails an otherwise-clean operation.
                            Ok(CommandOutcome::Exited(code)) => {
                                if matches!(outcome, Ok(CommandOutcome::Exited(0))) {
                                    outcome = Err(format!(
                                        "failed to stop leftover container {name} (exit {code})"
                                    ));
                                }
                            }
                            Err(e) => {
                                if matches!(outcome, Ok(CommandOutcome::Exited(0))) {
                                    outcome =
                                        Err(format!("failed to stop leftover container {name}: {e}"));
                                }
                            }
                        }
                    }
                    outcome
                },
            )
            .await;
            drop(line_tx);
            let _ = forwarder.await;

            let kind = match result {
                Ok(CommandOutcome::Exited(0)) => OperationEventKind::Completed,
                Ok(CommandOutcome::Exited(code)) => OperationEventKind::Failed {
                    error: format!("{} exited with status {code}", verb.label()),
                },
                Ok(CommandOutcome::Cancelled) => OperationEventKind::Cancelled,
                Err(e) => OperationEventKind::Failed { error: redactor.redact(&e) },
            };
            // A failing verb owes its explanation (and Fix button, when a
            // signature maps to a repair) before the terminal event.
            if matches!(kind, OperationEventKind::Failed { .. }) {
                engine.flush_signature_explanations(&handle, id, Some(&project));
            }
            // Order matters: journal cleared and lock released BEFORE the
            // terminal event — once a client sees the terminal, dispatching a
            // follow-up verb must succeed.
            let _ = engine.inner.deps.store.journal_remove(id.0);
            engine.inner.busy_projects.lock().unwrap().remove(&project.0);
            engine.emit_op(&handle, id, kind);
            // Whatever happened, inspection is truth: reconcile settles state.
            engine.hint();
        });
        Ok(id)
    }

    /// Remove one orphaned service's leftover container — `docker rm -f` by
    /// observed id, with the same op plumbing (busy lock, journal, capture,
    /// streamed output) as a lifecycle verb. Refuses non-orphans: a declared
    /// service's container belongs to compose.
    pub(crate) fn dispatch_remove_orphan(
        &self,
        project: ProjectId,
        service: String,
    ) -> Result<OperationId, ErrorInfo> {
        let (container_id, redactor, project_name) = {
            let st = self.inner.state.lock().unwrap();
            let entry = st
                .projects
                .get(&project.0)
                .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
            let state = entry
                .summary
                .services
                .iter()
                .find(|s| s.name == service)
                .ok_or(ErrorInfo::NotFound { what: format!("service {service}") })?;
            if !state.orphaned {
                return Err(ErrorInfo::InvalidInput {
                    message: format!(
                        "{service} is declared by the compose file — remove it there \
                         (or via the catalog), not by deleting its container"
                    ),
                });
            }
            let container_id = state.container_id.clone().ok_or(ErrorInfo::NotFound {
                what: format!("a container for {service}"),
            })?;
            (container_id, entry.redactor.clone(), entry.summary.name.clone())
        };
        {
            let mut busy = self.inner.busy_projects.lock().unwrap();
            if !busy.insert(project.0.clone()) {
                return Err(ErrorInfo::Conflict {
                    message: format!("an operation is already running on {}", project.0),
                });
            }
        }
        let (id, handle) = self.new_operation();
        let engine = self.clone();
        tokio::spawn(async move {
            let _ = engine.inner.deps.store.journal_push(mast_project::OperationJournalEntry {
                operation: id.0,
                project_id: project.0.clone(),
                verb: format!("remove {service}"),
                started_unix: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            });
            engine.emit_op(&handle, id, OperationEventKind::Started);
            // Removal takes the retained log with it — capture first.
            let reason = CaptureReason::Teardown { verb: "remove".to_string() };
            if let Some(request) = engine.capture_request(&project, &service, reason) {
                engine.run_capture(request).await;
            }
            let (line_tx, mut line_rx) = mpsc::channel::<mast_docker::OutputLine>(256);
            let forwarder = {
                let engine = engine.clone();
                let handle = handle.clone();
                let redactor = redactor.clone();
                tokio::spawn(async move {
                    while let Some(line) = line_rx.recv().await {
                        engine.emit_op(
                            &handle,
                            id,
                            OperationEventKind::Output {
                                line: redactor.redact(&line.line),
                                stderr: line.stderr,
                            },
                        );
                    }
                })
            };
            let result = crate::history::with_context(
                crate::history::CommandContext {
                    label: format!("Remove {project_name} ({service})"),
                    project: Some(project.clone()),
                    operation: Some(id),
                },
                engine.inner.deps.runner.remove_container(
                    &container_id,
                    line_tx.clone(),
                    handle.cancel.clone(),
                ),
            )
            .await;
            drop(line_tx);
            let _ = forwarder.await;
            let kind = match result {
                Ok(CommandOutcome::Exited(0)) => OperationEventKind::Completed,
                Ok(CommandOutcome::Exited(code)) => OperationEventKind::Failed {
                    error: format!("remove exited with status {code}"),
                },
                Ok(CommandOutcome::Cancelled) => OperationEventKind::Cancelled,
                Err(e) => OperationEventKind::Failed { error: redactor.redact(&e) },
            };
            let _ = engine.inner.deps.store.journal_remove(id.0);
            engine.inner.busy_projects.lock().unwrap().remove(&project.0);
            engine.emit_op(&handle, id, kind);
            engine.hint();
        });
        Ok(id)
    }

    /// Follow a service's container logs (plan §3: dedicated channel, never
    /// through the patch store).
    pub async fn service_logs(
        &self,
        project: &ProjectId,
        service: &str,
        tail: u32,
    ) -> Result<BoxStream<'static, LogLine>, ErrorInfo> {
        let container_id = {
            let st = self.inner.state.lock().unwrap();
            let entry = st
                .projects
                .get(&project.0)
                .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
            entry
                .summary
                .services
                .iter()
                .find(|s| s.name == service)
                .and_then(|s| s.container_id.clone())
                .ok_or(ErrorInfo::NotFound {
                    what: format!("no container for service {service}"),
                })?
        };
        let adapter = self
            .inner
            .adapter
            .lock()
            .unwrap()
            .clone()
            .ok_or(ErrorInfo::Internal { message: "docker unavailable".into() })?;
        let stream = adapter
            .container_logs(&container_id, tail)
            .await
            .map_err(internal_err)?;
        let service = service.to_string();
        Ok(stream
            .map(move |chunk| LogLine {
                service: service.clone(),
                message: chunk.message,
                stderr: chunk.stderr,
            })
            .boxed())
    }
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Sail's own app-service selector: `.env` `APP_SERVICE`, default
/// `laravel.test`.
/// The classic limits everyone tunes, in display order.
const PHP_INI_KEYS: [&str; 6] = [
    "memory_limit",
    "max_execution_time",
    "upload_max_filesize",
    "post_max_size",
    "max_input_vars",
    "opcache.enable",
];

impl crate::Engine {
    /// The PHP runtime as it actually is: `php -m` and the common limits via
    /// `ini_get`, both from the RUNNING app container — what the runtime
    /// loaded beats what any file promises — plus the vendored runtime files
    /// that change them, for the dialog's edit buttons.
    pub async fn php_runtime(
        &self,
        project: &ProjectId,
    ) -> Result<mast_contract::PhpRuntimeReport, ErrorInfo> {
        let (path, services) = {
            let st = self.inner.state.lock().unwrap();
            let entry = st
                .projects
                .get(&project.0)
                .ok_or(ErrorInfo::NotFound { what: format!("project {}", project.0) })?;
            (entry.record.path.clone(), entry.summary.services.clone())
        };
        let app = app_service_of(&path);
        let container = services
            .iter()
            .find(|s| s.name == app && s.state == Some(mast_contract::ContainerState::Running))
            .and_then(|s| s.container_id.clone())
            .ok_or_else(|| ErrorInfo::InvalidInput {
                message: format!("{app} is not running — start the project first"),
            })?;

        let exec = |tail: Vec<String>| {
            let container = container.clone();
            async move {
                let mut argv: Vec<String> =
                    ["docker", "exec", container.as_str()].map(String::from).into();
                let label = tail.join(" ");
                argv.extend(tail);
                let out = mast_docker::run_command(
                    &argv,
                    None,
                    &[],
                    crate::diagnostics::PROBE_TIMEOUT,
                    crate::diagnostics::PROBE_CAP,
                )
                .await
                .map_err(crate::internal_err)?;
                if !out.success() {
                    return Err(ErrorInfo::Internal {
                        message: format!("{label} failed: {}", out.stderr.trim()),
                    });
                }
                Ok(out.stdout)
            }
        };

        let modules = exec(["php", "-m"].map(String::from).into()).await?;
        let mut extensions: Vec<String> = modules
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('['))
            .map(str::to_string)
            .collect();
        extensions.sort_by_key(|e| e.to_ascii_lowercase());
        extensions.dedup();

        let script = format!(
            "foreach ([{}] as $k) echo $k, '=', ini_get($k), PHP_EOL;",
            PHP_INI_KEYS.map(|k| format!("'{k}'")).join(",")
        );
        let raw =
            exec(vec!["php".into(), "-r".into(), script]).await?;
        let reported: std::collections::HashMap<&str, &str> =
            raw.lines().filter_map(|l| l.split_once('=')).collect();
        // Fixed order from the key list, not hash order — the dialog reads
        // top-down the same way every time.
        let ini = PHP_INI_KEYS
            .iter()
            .map(|key| mast_contract::PhpIniValue {
                key: (*key).to_string(),
                value: reported.get(key).unwrap_or(&"").trim().to_string(),
            })
            .collect();

        // The vendored runtime's own files, when the standard layout holds —
        // the dialog's edit buttons point straight at them.
        let runtime_file = |name: &str| {
            crate::php::runtime_context(&path)
                .map(|context| format!("{}/{name}", context.trim_end_matches('/')))
                .filter(|rel| path.join(rel).is_file())
        };
        let (managed, can_manage, manage_blocked) =
            crate::php::extension_support(&path, &app_service_of(&path));
        Ok(mast_contract::PhpRuntimeReport {
            extensions,
            ini,
            ini_file: runtime_file("php.ini"),
            dockerfile: runtime_file("Dockerfile"),
            managed,
            can_manage,
            manage_blocked,
        })
    }

    /// Clone a repository and make it a working Mast project: the
    /// team-onboarding mirror of [`Engine::create_project`]. Bootstrap runs
    /// only where a fresh clone is actually missing something — vendor/,
    /// .env, APP_KEY — and never edits files the repository committed:
    /// those belong to the team, and the diagnostics doctors already handle
    /// their drift.
    pub(crate) async fn clone_project(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        url: &str,
        parent: &str,
        name: &str,
    ) -> Result<(), ErrorInfo> {
        let url = url.trim();
        if let Some(problem) = clone_url_problem(url) {
            return Err(ErrorInfo::InvalidInput { message: problem });
        }
        let target = new_project_target(parent, name)?;
        let redactor = Redactor::default();
        let emit = |line: String| {
            self.emit_op(handle, op, OperationEventKind::Output { line, stderr: false });
        };

        emit(format!("cloning into {}", target.display()));
        let clone: Vec<String> = [
            "git",
            "clone",
            "--recurse-submodules",
            url,
            &target.to_string_lossy(),
        ]
        .map(String::from)
        .into();
        self.run_streamed_command(
            handle,
            op,
            &clone,
            None,
            &redactor,
            Duration::from_secs(30 * 60),
        )
        .await?;

        // Compose interpolates `.env` too, so the copy is not Laravel-only.
        let env_path = target.join(".env");
        if !env_path.exists() && target.join(".env.example").is_file() {
            let result = std::fs::copy(target.join(".env.example"), &env_path)
                .map(|_| ())
                .map_err(|e| ErrorInfo::Internal { message: format!("cannot create .env: {e}") });
            self.record_file_write(
                &format!("Clone {name}"),
                None,
                &env_path.to_string_lossy(),
                vec!["created .env as a copy of .env.example".into()],
                result.as_ref().err().map(|e| e.to_string()),
            );
            result?;
            emit("created .env from .env.example".into());
        }

        // The rest of the bootstrap is Laravel-shaped and skipped wholesale
        // otherwise — a cloned plain compose project needs none of it.
        if target.join("composer.json").is_file() {
            let (uid, gid) = crate::diagnostics::uid_gid();
            if !target.join("vendor").is_dir() {
                emit("composer install, containerized — first run pulls the image".into());
                let argv = crate::diagnostics::composer_install_argv(&target, uid, gid);
                self.run_streamed_command(
                    handle,
                    op,
                    &argv,
                    Some(&target),
                    &redactor,
                    Duration::from_secs(30 * 60),
                )
                .await?;
            }
            let needs_key = env_path.is_file()
                && mast_compose::parse_env_file(&env_path)
                    .get("APP_KEY")
                    .is_none_or(|key| key.trim().is_empty());
            if needs_key && target.join("artisan").is_file() {
                emit("generating the app key".into());
                let argv = crate::diagnostics::artisan_key_generate_argv(&target, uid, gid);
                self.run_streamed_command(
                    handle,
                    op,
                    &argv,
                    Some(&target),
                    &redactor,
                    Duration::from_secs(5 * 60),
                )
                .await?;
            }
        }

        self.import_project_at(target).await?;
        emit(format!(
            "{name} cloned and imported — anything still missing (Sail itself, node modules) \
             shows up in Diagnostics with a one-click fix"
        ));
        Ok(())
    }
}

impl Engine {
    /// Persist a dragged ordering: rank = index in `ids`. Projects the list
    /// does not name keep their old rank, so a stale client cannot shuffle
    /// what it never saw.
    pub(crate) fn reorder_projects(&self, ids: &[ProjectId]) -> Result<(), ErrorInfo> {
        let all = self.with_state(|st, events| {
            let rank_of: std::collections::HashMap<&str, u32> =
                ids.iter().enumerate().map(|(i, id)| (id.0.as_str(), i as u32)).collect();
            for entry in st.projects.values_mut() {
                if let Some(&rank) = rank_of.get(entry.record.id.as_str())
                    && entry.record.rank != rank
                {
                    entry.record.rank = rank;
                    entry.summary.rank = rank;
                    events.push(PatchEvent::ProjectUpdated { project: entry.summary.clone() });
                }
            }
            st.projects.values().map(|e| e.record.clone()).collect::<Vec<_>>()
        });
        self.inner.deps.store.save_projects(&all).map_err(internal_err)
    }
}

/// Where a new project may land: an existing parent directory, a name that
/// is a safe compose project name, a path nothing occupies yet. Shared by
/// the create and clone wizards so the two cannot drift.
pub(crate) fn new_project_target(parent: &str, name: &str) -> Result<PathBuf, ErrorInfo> {
    let valid_name = !name.is_empty()
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !valid_name {
        return Err(ErrorInfo::InvalidInput {
            message: "project name must be lowercase letters, digits, - or _".into(),
        });
    }
    let parent_dir = PathBuf::from(parent);
    if !parent_dir.is_dir() {
        return Err(ErrorInfo::InvalidInput { message: format!("{parent} is not a directory") });
    }
    let target = parent_dir.join(name);
    if target.exists() {
        return Err(ErrorInfo::InvalidInput {
            message: format!("{} already exists", target.display()),
        });
    }
    Ok(target)
}

/// Why a clone URL is refused, or None when it can run. Effect history
/// records every argv verbatim and forever, so an http(s) URL carrying
/// credentials must never reach `git clone`. SSH forms keep their user part
/// — `git@github.com:…` names an account, not a secret.
fn clone_url_problem(url: &str) -> Option<String> {
    if url.is_empty() || url.chars().any(char::is_whitespace) {
        return Some("that does not look like a git URL".into());
    }
    let http_host = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .and_then(|rest| rest.split('/').next());
    if http_host.is_some_and(|host| host.contains('@')) {
        return Some(
            "credentials embedded in the URL would be recorded in effect history — clone over \
             SSH or set up a git credential helper instead"
                .into(),
        );
    }
    None
}

pub(crate) fn app_service_of(dir: &Path) -> String {
    mast_compose::parse_env_file(&dir.join(".env"))
        .get("APP_SERVICE")
        .cloned()
        .unwrap_or_else(|| "laravel.test".to_string())
}

/// The wizard's URL/port reconciliation, pure over the parsed `.env` so the
/// decision table is testable: an APP_URL pinning a port sail will not
/// publish (installers write :8000, `artisan serve`'s default; sail
/// publishes `${APP_PORT:-80}`) is honored by writing APP_PORT to match —
/// :80 is a collision magnet on dev machines, and the port preflight remaps
/// APP_PORT (dragging APP_URL along) if another project claims it. Only
/// when APP_PORT is already pinned elsewhere does the URL follow the port.
/// Returns a description of the change made, if any.
fn reconcile_bootstrap_url(
    f: &mut mast_laravel::EnvFile,
) -> Result<Option<String>, mast_laravel::EnvError> {
    let Some(url) = f.get("APP_URL").map(|e| e.value.clone()) else { return Ok(None) };
    let Some(from) = mast_laravel::explicit_port(&url) else { return Ok(None) };
    match f.get("APP_PORT").and_then(|e| e.value.trim().parse::<u16>().ok()) {
        None => {
            f.set("APP_PORT", &from.to_string())?;
            Ok(Some(format!("APP_PORT={from} (publishing where APP_URL points)")))
        }
        Some(app_port) if app_port != from => {
            match mast_laravel::rewrite_explicit_port(&url, from, app_port) {
                Some(to) => {
                    f.set("APP_URL", &to)?;
                    Ok(Some(format!("APP_URL={to}")))
                }
                None => Ok(None),
            }
        }
        Some(_) => Ok(None),
    }
}

/// What `sail <tail…>` means when the wrapper itself cannot run (Windows,
/// where CreateProcess refuses bash scripts): compose verbs pass straight
/// through the resolved invocation — the wrapper's own passthrough — and
/// everything else execs in the app service, with sail's artisan sugar
/// (`artisan`/`art`/`tinker`/`test` become `php artisan …`). `None` when
/// there is no subcommand to map.
#[cfg(any(not(unix), test))]
fn sail_fallback_argv(
    invocation: &ComposeInvocation,
    app_service: &str,
    tail: &[String],
) -> Option<Vec<String>> {
    const COMPOSE_VERBS: [&str; 12] = [
        "up", "down", "stop", "restart", "ps", "build", "pull", "push", "logs", "config", "exec",
        "run",
    ];
    let first = tail.first()?;
    if COMPOSE_VERBS.contains(&first.as_str()) {
        let refs: Vec<&str> = tail.iter().map(String::as_str).collect();
        let (argv, _env) = crate::db_repair::scoped_compose_argv(invocation, &refs);
        return Some(argv);
    }
    let exec_tail: Vec<String> = match first.as_str() {
        "artisan" | "art" => ["php", "artisan"]
            .into_iter()
            .map(String::from)
            .chain(tail[1..].iter().cloned())
            .collect(),
        "tinker" | "test" => ["php", "artisan"]
            .into_iter()
            .map(String::from)
            .chain(tail.iter().cloned())
            .collect(),
        _ => tail.to_vec(),
    };
    Some(compose_exec_argv(invocation, app_service, &exec_tail))
}

fn process_stop_argv(
    invocation: &ComposeInvocation,
    app_service: &str,
    def: &mast_laravel::processes::ProcessDef,
    container: Option<&str>,
) -> Vec<String> {
    let tail = vec!["sh".into(), "-c".into(), mast_laravel::processes::stop_script(def.pattern)];
    // Retain the observed container identity: the project may be moved or
    // removed while running, invalidating its cwd and all Compose file paths.
    if let Some(container) = container {
        let mut argv = vec!["docker".into(), "exec".into(), container.into()];
        argv.extend(tail);
        return argv;
    }
    compose_exec_argv(invocation, app_service, &tail)
}

/// How a stop that succeeded ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// The stop ran and left nothing of what it targets running.
    Done,
    /// The container the stop is pinned to is down — removed or stopped —
    /// and its processes went with it. Anything started after this lands in
    /// whichever container now serves the app, where this stop cannot reach.
    ContainerGone,
}

pub(crate) async fn run_process_stop(argv: &[String], dir: &Path) -> Result<Stopped, ErrorInfo> {
    let out = mast_docker::run_command(
        argv,
        dir.is_dir().then_some(dir),
        &[],
        Duration::from_secs(15),
        64 * 1024,
    )
    .await
    .map_err(internal_err)?;
    if !out.success() {
        // A stop pinned to a container that has since gone — a rebuild
        // recreates it — has nothing left to stop: its processes ended with
        // it. Reporting that as a failure would keep the cleanup remembered
        // and block every later Run behind a stop that can never succeed.
        if let Some(container) = exec_container(argv)
            && container_is_down(&argv[0], container).await
        {
            return Ok(Stopped::ContainerGone);
        }
        let detail = if out.stderr.trim().is_empty() {
            format!("exec exited with status {}", out.status)
        } else {
            out.stderr.trim().to_string()
        };
        return Err(ErrorInfo::Internal { message: format!("stop failed: {detail}") });
    }
    Ok(Stopped::Done)
}

/// The container a `docker exec [options] <container> …` argv targets.
fn exec_container(argv: &[String]) -> Option<&str> {
    let mut args = match argv {
        [docker, exec, rest @ ..]
            if exec == "exec"
                && Path::new(docker).file_stem().is_some_and(|stem| stem == "docker") =>
        {
            rest.iter()
        }
        _ => return None,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-u" | "--user" | "-e" | "--env" | "-w" | "--workdir" | "--env-file"
            | "--detach-keys" => {
                args.next();
            }
            option if option.starts_with('-') => {}
            container => return Some(container),
        }
    }
    None
}

/// Whether Docker positively reports the container — an id, as Mast records
/// it — as neither running nor paused: removed, or stopped. A Docker that
/// cannot answer says nothing, so an unreachable daemon is never taken for
/// a finished stop. Nor is a name: the `id` filter never matches one, so a
/// running container named in place of its id would look removed.
async fn container_is_down(docker: &str, container: &str) -> bool {
    if container.is_empty() || !container.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let argv: Vec<String> = vec![
        docker.into(),
        "ps".into(),
        "-q".into(),
        "--no-trunc".into(),
        "--filter".into(),
        format!("id={container}"),
    ];
    match mast_docker::run_command(&argv, None, &[], Duration::from_secs(10), 64 * 1024).await {
        Ok(out) => out.success() && out.stdout.trim().is_empty(),
        Err(_) => false,
    }
}

/// A Sail command's run id, registered for as long as the command runs (see
/// [`crate::inventory::Live`]).
pub(crate) struct CommandRunRegistration {
    engine: Engine,
    run: String,
}

impl CommandRunRegistration {
    fn new(engine: &Engine, run: &str, project: &ProjectId, name: &str) -> Self {
        engine
            .inner
            .command_runs
            .lock()
            .unwrap()
            .insert(run.to_string(), (project.0.clone(), name.to_string()));
        Self { engine: engine.clone(), run: run.to_string() }
    }
}

impl Drop for CommandRunRegistration {
    fn drop(&mut self) {
        self.engine.inner.command_runs.lock().unwrap().remove(&self.run);
    }
}

/// A saved command the engine is running, held for as long as its
/// operation's work runs (ADR-0013). Registering publishes the name in the
/// project's `running_commands`; dropping takes it out again — and only its
/// own entry, should a later run have taken the slot.
pub(crate) struct RunningCommand {
    engine: Engine,
    key: (String, String),
    op: OperationId,
}

impl RunningCommand {
    pub(crate) fn register(engine: &Engine, project: &ProjectId, name: &str, op: OperationId) -> Self {
        let key = (project.0.clone(), name.to_string());
        engine.inner.command_ops.lock().unwrap().insert(key.clone(), op);
        engine.publish_running_commands(&project.0);
        Self { engine: engine.clone(), key, op }
    }
}

impl Drop for RunningCommand {
    fn drop(&mut self) {
        {
            let mut ops = self.engine.inner.command_ops.lock().unwrap();
            if ops.get(&self.key) == Some(&self.op) {
                ops.remove(&self.key);
            }
        }
        self.engine.publish_running_commands(&self.key.0);
    }
}

impl Engine {
    /// Put the project's running command names into its summary, and tell
    /// every client when they changed.
    pub(crate) fn publish_running_commands(&self, project: &str) {
        let mut names: Vec<String> = self
            .inner
            .command_ops
            .lock()
            .unwrap()
            .keys()
            .filter(|(id, _)| id == project)
            .map(|(_, name)| name.clone())
            .collect();
        names.sort();
        self.with_state(|st, events| {
            if let Some(entry) = st.projects.get_mut(project)
                && entry.summary.running_commands != names
            {
                entry.summary.running_commands = names;
                events.push(PatchEvent::ProjectUpdated { project: entry.summary.clone() });
            }
        });
    }

    /// Stop one of the project's saved commands, whoever started it, and
    /// wait for it to end — cancelling its operation exactly as the client
    /// that started it would.
    pub(crate) async fn stop_project_command(
        &self,
        handle: &Arc<OpHandle>,
        op: OperationId,
        project: &ProjectId,
        name: &str,
    ) -> Result<(), ErrorInfo> {
        let key = (project.0.clone(), name.to_string());
        let running = self.inner.command_ops.lock().unwrap().get(&key).copied();
        let Some(target) = running.filter(|id| id.0 != u64::MAX) else {
            self.emit_op(
                handle,
                op,
                OperationEventKind::Output { line: format!("{name} is not running"), stderr: false },
            );
            return Ok(());
        };
        self.emit_op(
            handle,
            op,
            OperationEventKind::Output { line: format!("stopping {name}"), stderr: false },
        );
        // Gone already between the look and the cancel is as good as stopped.
        let _ = self.cancel(target);
        // A command gets ten seconds after TERM before it is killed; this
        // waits that out with room to spare.
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        while self.inner.command_ops.lock().unwrap().get(&key) == Some(&target) {
            if std::time::Instant::now() >= deadline {
                return Err(ErrorInfo::Internal {
                    message: format!("{name} did not stop within 45 seconds"),
                });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.emit_op(handle, op, OperationEventKind::Output { line: "stopped".into(), stderr: false });
        Ok(())
    }
}

/// `docker compose <files/profiles> exec -T <service> <tail…>` — the exact
/// resolved invocation, non-interactive.
pub(crate) fn compose_exec_argv(
    invocation: &ComposeInvocation,
    service: &str,
    tail: &[String],
) -> Vec<String> {
    let mut argv = vec!["docker".to_string(), "compose".to_string()];
    for file in &invocation.files {
        argv.push("-f".into());
        argv.push(file.path.to_string_lossy().into_owned());
    }
    for profile in &invocation.profiles {
        argv.push("--profile".into());
        argv.push(profile.clone());
    }
    argv.extend(["exec".to_string(), "-T".to_string(), service.to_string()]);
    argv.extend(tail.iter().cloned());
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_daemon_cleanup_blocks_start_and_is_retried_by_stop_and_removal() {
        use crate::custom_command::{CleanupTarget, FailedCleanup};
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::Ordering;

        let dir = tempfile::tempdir().unwrap();
        let project_dir = dir.path().join("project");
        std::fs::create_dir_all(project_dir.join("vendor/bin")).unwrap();
        std::fs::write(project_dir.join("compose.yaml"), "services: {}\n").unwrap();
        let sail = project_dir.join("vendor/bin/sail");
        std::fs::write(&sail, "#!/bin/sh\necho started >> starts\n").unwrap();
        std::fs::set_permissions(&sail, std::fs::Permissions::from_mode(0o755)).unwrap();
        let engine = Engine::new(
            crate::EngineConfig::default(),
            crate::EngineDeps {
                connector: Arc::new(crate::RealConnector),
                store: mast_project::MetadataStore::open(dir.path().join("meta")).unwrap(),
                process_env: Default::default(),
                runner: Arc::new(crate::RealLifecycleRunner),
                ownership: crate::acquire_ownership(Some(dir.path().join("lock"))),
            },
        );
        engine.import_project_at(project_dir).await.unwrap();
        let project = engine.snapshot().projects[0].id.clone();
        let path = {
            let mut state = engine.inner.state.lock().unwrap();
            let entry = state.projects.get_mut(&project.0).unwrap();
            entry.invocation = Some(mast_compose::resolve_invocation(&entry.record.path, &Default::default()).unwrap());
            entry.record.path.clone()
        };
        let (old_op, old_handle) = engine.new_operation();
        let pending = FailedCleanup {
            argv: ["sh", "-c", "if [ -f allow-cleanup ]; then echo process >> cleanups; else echo 'old daemon still running' >&2; exit 1; fi"]
                .map(String::from).to_vec(),
            dir: path.clone(), operation: old_op,
        };
        assert!(run_process_stop(&pending.argv, &pending.dir).await.is_err());
        old_handle.cancel_failed.store(true, Ordering::Relaxed);
        let process_key = (project.0.clone(), CleanupTarget::Process("queue".into()));
        let command_key = (project.0.clone(), CleanupTarget::Command("queue".into()));
        let (command_op, _) = engine.new_operation();
        {
            let mut failed = engine.inner.failed_cleanup.lock().unwrap();
            failed.insert(process_key.clone(), pending.clone());
            failed.insert(command_key.clone(), FailedCleanup {
                argv: ["sh", "-c", "echo command >> cleanups"].map(String::from).to_vec(),
                dir: path.clone(), operation: command_op,
            });
        }
        let (op, handle) = engine.new_operation();
        let error = engine.start_process(&handle, op, &project, "queue").await.unwrap_err();
        assert!(error.to_string().contains("old daemon still running"), "{error}");
        assert!(!path.join("starts").exists(), "failed cleanup must block a new daemon");
        assert!(engine.inner.failed_cleanup.lock().unwrap().contains_key(&process_key));

        std::fs::write(path.join("allow-cleanup"), "").unwrap();
        let (op, handle) = engine.new_operation();
        engine.start_process(&handle, op, &project, "queue").await.unwrap();
        assert_eq!(std::fs::read_to_string(path.join("starts")).unwrap(), "started\n");
        assert!(!old_handle.cancel_failed.load(Ordering::Relaxed));
        assert!(!engine.inner.failed_cleanup.lock().unwrap().contains_key(&process_key));
        assert!(engine.inner.failed_cleanup.lock().unwrap().contains_key(&command_key));

        // Stop can use remembered container cleanup even after the current
        // project can no longer resolve (for example, after a directory move).
        engine.inner.failed_cleanup.lock().unwrap().insert(process_key.clone(), pending.clone());
        engine.inner.state.lock().unwrap().projects.get_mut(&project.0).unwrap().invocation = None;
        let (op, handle) = engine.new_operation();
        engine.stop_process(&handle, op, &project, "queue").await.unwrap();
        assert!(!engine.inner.failed_cleanup.lock().unwrap().contains_key(&process_key));

        // Removing a project retries both namespaces, including a command
        // whose name happens to be the same as a built-in process.
        engine.inner.failed_cleanup.lock().unwrap().insert(process_key, pending);
        let (op, _) = engine.new_operation();
        engine.remove_projects(&[project], op).await.unwrap();
        assert!(engine.inner.failed_cleanup.lock().unwrap().is_empty());
        assert!(engine.snapshot().projects.is_empty());
        let cleanups = std::fs::read_to_string(path.join("cleanups")).unwrap();
        assert_eq!(cleanups.lines().filter(|line| *line == "process").count(), 3);
        assert_eq!(cleanups.lines().filter(|line| *line == "command").count(), 1);
    }

    #[test]
    fn exec_container_skips_options_and_ignores_compose_exec() {
        let argv = |args: &[&str]| args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(exec_container(&argv(&["docker", "exec", "abc", "sh"])), Some("abc"));
        assert_eq!(
            exec_container(&argv(&["/usr/bin/docker", "exec", "-u", "sail", "-i", "abc", "sh"])),
            Some("abc")
        );
        assert_eq!(exec_container(&argv(&["docker", "compose", "exec", "-T", "app"])), None);
        assert_eq!(exec_container(&argv(&["sh", "exec", "abc"])), None);
        assert_eq!(exec_container(&argv(&["docker", "exec", "-u", "sail"])), None);
    }

    /// A rebuild replaces the container a stop was pinned to. The processes
    /// went with it, so the stop is done — not a failure that blocks the
    /// next Run forever. A container still up, a Docker that cannot say, or
    /// a container named rather than identified keeps the original error.
    #[cfg(unix)]
    #[tokio::test]
    async fn stop_pinned_to_a_removed_container_succeeds() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let docker = dir.path().join("docker");
        std::fs::write(
            &docker,
            "#!/bin/sh\nhere=$(dirname \"$0\")\ncase \"$1\" in\n\
             exec) echo 'Error response from daemon: No such container: c0ffee' >&2; exit 1 ;;\n\
             ps) [ -f \"$here/daemon-down\" ] && { echo 'Cannot connect to the Docker daemon' >&2; exit 1; }\n\
                 cat \"$here/running\" 2>/dev/null; exit 0 ;;\n\
             esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
        let pinned_to = |container: &str| -> Vec<String> {
            [docker.to_str().unwrap(), "exec", "-u", "sail", container, "sh", "-c", "true"]
                .map(String::from)
                .to_vec()
        };
        let stop = pinned_to("c0ffee");

        assert_eq!(run_process_stop(&stop, dir.path()).await.unwrap(), Stopped::ContainerGone);

        std::fs::write(dir.path().join("running"), "c0ffee\n").unwrap();
        let error = run_process_stop(&stop, dir.path()).await.unwrap_err();
        assert!(error.to_string().contains("No such container"), "{error}");

        std::fs::remove_file(dir.path().join("running")).unwrap();
        assert!(run_process_stop(&pinned_to("app-1"), dir.path()).await.is_err());

        std::fs::write(dir.path().join("daemon-down"), "").unwrap();
        assert!(run_process_stop(&stop, dir.path()).await.is_err());
    }

    /// The bug end to end, against a real Docker. A Sail command's stop is
    /// pinned to the container it started in, and a rebuild removes that
    /// container while the command runs, so the stop that follows meets
    /// "No such container". That failure used to be remembered as a cleanup
    /// that every later Run retried first and could never finish. Now: the
    /// Run ends on the command's own exit and leaves nothing remembered; a
    /// cleanup an earlier failure left behind is finished by the next Run;
    /// and an auto-restarting command ends instead of restarting in a
    /// container its stop cannot reach.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_container_a_rebuild_removed_never_blocks_the_next_run() {
        use crate::custom_command::{CleanupTarget, FailedCleanup};
        use crate::test_docker::docker_usable;

        if !docker_usable().await {
            eprintln!("skipping: no usable docker daemon");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let project_dir = dir.path().join("project");
        std::fs::create_dir_all(project_dir.join("vendor/bin")).unwrap();
        std::fs::write(project_dir.join("compose.yaml"), "services: {}\n").unwrap();
        // A numeric user needs no passwd entry in the stand-in container.
        std::fs::write(project_dir.join(".env"), "APP_USER=1000\n").unwrap();
        let engine = Engine::new(
            crate::EngineConfig::default(),
            crate::EngineDeps {
                connector: Arc::new(crate::RealConnector),
                store: mast_project::MetadataStore::open(dir.path().join("meta")).unwrap(),
                process_env: Default::default(),
                runner: Arc::new(crate::RealLifecycleRunner),
                ownership: crate::acquire_ownership(Some(dir.path().join("lock"))),
            },
        );
        engine.import_project_at(project_dir).await.unwrap();
        let project = engine.snapshot().projects[0].id.clone();
        let path = engine.inner.state.lock().unwrap().projects[&project.0].record.path.clone();
        let runs = || std::fs::read_to_string(path.join("runs")).unwrap_or_default().lines().count();
        let remembered = || engine.inner.failed_cleanup.lock().unwrap().len();

        let first = run_in_a_container_a_rebuild_removes(&engine, &project, false).await;
        let error = first.result.unwrap_err();
        assert!(error.to_string().contains("exited with status 137"), "{error}");
        assert_eq!(runs(), 1);
        assert_eq!(remembered(), 0, "a stop pinned to a removed container must not be remembered");

        // What that stop met, and what an earlier Mast remembered because of it.
        let stop_argv = crate::custom_command::prepare(
            &path, None, "laravel.test", Some(&first.container), "dev",
            &["npm".to_string(), "run".into(), "dev".into()], OperationId(1),
        )
        .unwrap()
        .unwrap()
        .stop_argv;
        let raw = mast_docker::run_command(&stop_argv, None, &[], Duration::from_secs(15), 64 * 1024)
            .await
            .unwrap();
        assert!(!raw.success() && raw.stderr.contains("No such container"), "{}", raw.stderr);
        let (old_op, _) = engine.new_operation();
        engine.inner.failed_cleanup.lock().unwrap().insert(
            (project.0.clone(), CleanupTarget::Command("dev".into())),
            FailedCleanup { argv: stop_argv, dir: path.clone(), operation: old_op },
        );
        let second = run_in_a_container_a_rebuild_removes(&engine, &project, false).await;
        assert!(second.result.unwrap_err().to_string().contains("exited with status 137"));
        assert_eq!(runs(), 2, "the remembered cleanup must not block the next Run");
        assert_eq!(remembered(), 0);

        let third = run_in_a_container_a_rebuild_removes(&engine, &project, true).await;
        let error = third.result.unwrap_err();
        assert!(error.to_string().contains("was not restarted"), "{error}");
        assert_eq!(runs(), 3, "auto-restart must not start where no Stop can reach");
        assert_eq!(remembered(), 0);
    }

    #[cfg(unix)]
    struct RebuiltRun {
        result: Result<(), ErrorInfo>,
        container: String,
    }

    /// Run `sail npm run dev` pinned to a fresh container — as a rebuild
    /// leaves it — through a stand-in Sail that removes that container
    /// partway, as the next rebuild does, and exits as `docker exec` then
    /// does.
    #[cfg(unix)]
    async fn run_in_a_container_a_rebuild_removes(
        engine: &Engine,
        project: &ProjectId,
        auto_restart: bool,
    ) -> RebuiltRun {
        use crate::test_docker::{alpine, docker};
        use std::os::unix::fs::PermissionsExt;

        let (name, _remove) = alpine().await;
        let id = docker(&["inspect", "-f", "{{.Id}}", &name]).await.stdout.trim().to_string();
        let path = {
            let mut state = engine.inner.state.lock().unwrap();
            let entry = state.projects.get_mut(&project.0).unwrap();
            entry.summary.services = vec![mast_contract::ServiceState {
                name: "laravel.test".into(),
                container_id: Some(id.clone()),
                state: Some(mast_contract::ContainerState::Running),
                health: mast_contract::ServiceHealth::Unknown,
                ui_url: None,
                db_port: None,
                orphaned: false,
                data_volumes: vec![],
            }];
            entry.summary.commands = vec![mast_contract::ProjectCommand {
                name: "dev".into(),
                command: "sail npm run dev".into(),
                auto_start: false,
                cwd: None,
                after: None,
                ready_when: None,
                auto_restart,
                restart_when_changed: vec![],
                from_manifest: false,
            }];
            entry.record.path.clone()
        };
        let sail = path.join("vendor/bin/sail");
        std::fs::write(
            &sail,
            format!("#!/bin/sh\necho run >> runs\ndocker rm -f {name} >/dev/null 2>&1\nexit 137\n"),
        )
        .unwrap();
        std::fs::set_permissions(&sail, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (op, handle) = engine.new_operation();
        let result = engine.run_project_command(&handle, op, project, "dev").await;
        RebuiltRun { result, container: id }
    }

    #[test]
    fn daemon_shutdown_keeps_container_identity_when_project_moves() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("compose.yaml"), "services: {}\n").unwrap();
        let invocation = mast_compose::resolve_invocation(dir.path(), &Default::default()).unwrap();
        let argv = process_stop_argv(
            &invocation,
            "app",
            &mast_laravel::processes::PROCESSES[0],
            Some("original-container"),
        );
        assert_eq!(&argv[..5], ["docker", "exec", "original-container", "sh", "-c"]);
        assert!(!argv.iter().any(|arg| arg.contains("compose.yaml")));
    }

    #[test]
    fn app_service_comes_from_env_with_sail_default() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(app_service_of(tmp.path()), "laravel.test");
        std::fs::write(tmp.path().join(".env"), "APP_SERVICE=api\n").unwrap();
        assert_eq!(app_service_of(tmp.path()), "api");
    }

    #[test]
    fn compose_exec_argv_carries_files_profiles_and_tty_off() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("compose.yaml"), "services: {}\n").unwrap();
        std::fs::write(tmp.path().join(".env"), "COMPOSE_PROFILES=debug\n").unwrap();
        let inv =
            mast_compose::resolve_invocation(tmp.path(), &std::collections::HashMap::new())
                .unwrap();
        let argv = compose_exec_argv(&inv, "app", &["php".into(), "artisan".into()]);
        assert_eq!(argv[..2], ["docker", "compose"]);
        assert!(argv.contains(&"--profile".to_string()));
        let exec_at = argv.iter().position(|a| a == "exec").unwrap();
        assert_eq!(&argv[exec_at..], ["exec", "-T", "app", "php", "artisan"]);
    }

    /// The wizard's URL/port decision table, exactly as field-tested: honor
    /// the installer's URL, follow a pinned APP_PORT, touch nothing that
    /// already agrees.
    #[test]
    fn bootstrap_reconciles_url_and_port_in_the_right_direction() {
        let case = |env: &str| {
            let mut f = mast_laravel::EnvFile::parse(env);
            let change = reconcile_bootstrap_url(&mut f).unwrap();
            (change, f.to_string())
        };
        // Installer wrote :8000, APP_PORT absent → publish where it points.
        let (change, out) = case("APP_URL=http://localhost:8000\n");
        assert!(change.unwrap().contains("APP_PORT=8000"), "{out}");
        assert!(out.contains("APP_PORT=8000"), "{out}");
        // APP_PORT pinned elsewhere → the URL follows the port.
        let (change, out) = case("APP_URL=http://localhost:8000\nAPP_PORT=8082\n");
        assert!(change.unwrap().contains("APP_URL=http://localhost:8082"), "{out}");
        // Agreement or no pinned URL port → untouched.
        assert!(case("APP_URL=http://localhost:8000\nAPP_PORT=8000\n").0.is_none());
        assert!(case("APP_URL=http://localhost\n").0.is_none());
    }

    /// The Windows stand-in for the sail wrapper: compose verbs pass
    /// through, artisan sugar becomes `php artisan`, everything else execs
    /// in the app service.
    #[test]
    fn sail_fallback_maps_the_wrapper_dispatch() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("compose.yaml"), "services: {}\n").unwrap();
        let inv =
            mast_compose::resolve_invocation(tmp.path(), &std::collections::HashMap::new())
                .unwrap();
        let strings = |words: &[&str]| words.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        let argv = sail_fallback_argv(&inv, "app", &strings(&["up", "-d"])).unwrap();
        assert_eq!(&argv[argv.len() - 2..], ["up", "-d"]);
        assert_eq!(argv[..2], ["docker", "compose"]);

        let argv = sail_fallback_argv(&inv, "app", &strings(&["artisan", "migrate"])).unwrap();
        let exec_at = argv.iter().position(|a| a == "exec").unwrap();
        assert_eq!(&argv[exec_at..], ["exec", "-T", "app", "php", "artisan", "migrate"]);

        let argv = sail_fallback_argv(&inv, "app", &strings(&["npm", "run", "dev"])).unwrap();
        let exec_at = argv.iter().position(|a| a == "exec").unwrap();
        assert_eq!(&argv[exec_at..], ["exec", "-T", "app", "npm", "run", "dev"]);

        assert!(sail_fallback_argv(&inv, "app", &[]).is_none());
    }

    /// Effect history records argv verbatim, forever — an http(s) token in
    /// the URL must be refused, while SSH user parts (an account name, not a
    /// secret) and local paths pass.
    #[test]
    fn clone_urls_with_embedded_credentials_are_refused() {
        let refusal = clone_url_problem("https://x-token:ghp_abc@github.com/acme/shop.git");
        assert!(refusal.unwrap().contains("credential"));
        assert!(clone_url_problem("").is_some());
        assert!(clone_url_problem("https://github .com/x").is_some());
        assert!(clone_url_problem("git@github.com:acme/shop.git").is_none());
        assert!(clone_url_problem("https://github.com/acme/shop.git").is_none());
        assert!(clone_url_problem("ssh://git@host/acme/shop.git").is_none());
        assert!(clone_url_problem("/home/dev/bare-repo").is_none());
    }
}
