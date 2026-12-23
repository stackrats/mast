//! Native project setup is always explicit. Discovery never executes a
//! project's toolchain, generates keys, or changes a database.
use crate::{
    Engine, OpHandle, Redactor,
    host::{argv, invalid},
    internal_err,
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use mast_contract::{ErrorInfo, Framework, HostTask, OperationId, ProjectId};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

fn tool_paths() -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect();
    if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        let home = PathBuf::from(home);
        for sub in [".local/share/mise/shims", ".asdf/shims", ".cargo/bin", "go/bin", ".local/bin"]
        {
            let path = home.join(sub);
            if path.is_dir() && !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    for path in
        ["/usr/local/go/bin", "/usr/local/bin", "/opt/homebrew/bin", r"C:\Program Files\Go\bin"]
    {
        if Path::new(path).is_dir() {
            paths.push(PathBuf::from(path));
        }
    }
    paths
}

pub(crate) fn tool_env() -> Vec<(String, String)> {
    std::env::join_paths(tool_paths())
        .ok()
        .map(|v| vec![("PATH".into(), v.to_string_lossy().into_owned())])
        .unwrap_or_default()
}

pub(crate) fn issues(
    dir: &Path,
    framework: Option<Framework>,
    env: &HashMap<String, String>,
) -> Vec<String> {
    let mut issues = Vec::new();
    let tool = match framework {
        Some(Framework::LaravelGo) => "go",
        Some(Framework::LaravelRust) => "cargo",
        _ => return issues,
    };
    let paths = tool_paths();
    for binary in [tool, "node", "npm"] {
        if binary != tool && !dir.join("package.json").is_file() {
            continue;
        }
        if !paths.iter().any(|p| {
            p.join(format!("{binary}{}", std::env::consts::EXE_SUFFIX)).is_file()
                || cfg!(windows) && p.join(format!("{binary}.cmd")).is_file()
        }) {
            issues.push(format!(
                "{binary} is missing from the desktop PATH. Install it and restart Mast."
            ));
        }
    }
    if !dir.join(".env").is_file() || env.get("APP_KEY").is_none_or(|s| s.trim().is_empty()) {
        issues.push("Run Setup to create .env and generate a missing APP_KEY.".into());
    }
    if env.get("DATABASE_URL").is_none_or(|v| v.trim().is_empty()) {
        issues.push("Set DATABASE_URL or provision a local database.".into());
    }
    if dir.join("package.json").is_file() && !dir.join("node_modules").is_dir() {
        issues.push("Frontend dependencies are missing. Run Setup before starting Vite.".into());
    }
    if let Err(e) = ensure_checkout(dir, env) {
        issues.push(e.to_string());
    }
    issues
}

fn stack_name(dir: &Path) -> String {
    format!("mast-{}", mast_project::project_id(dir))
}

/// A copied worktree may include the parent's .env and Compose file.
/// Do not let lifecycle actions or migrations target its volumes.
pub(crate) fn ensure_checkout(dir: &Path, vars: &HashMap<String, String>) -> Result<(), ErrorInfo> {
    if vars.contains_key("MAST_STACK_NAME") || managed_stack(dir) {
        let expected = stack_name(dir);
        if vars.get("MAST_STACK_NAME") != Some(&expected)
            || vars.get("COMPOSE_PROJECT_NAME") != Some(&expected)
        {
            return Err(invalid(
                "Provision services for this checkout before using its database. The current configuration belongs to another checkout or is incomplete.",
            ));
        }
        if std::env::var("COMPOSE_PROJECT_NAME").is_ok_and(|name| name != expected) {
            return Err(invalid(
                "Unset the COMPOSE_PROJECT_NAME override before using this checkout's database.",
            ));
        }
    }
    Ok(())
}

fn random_secret() -> Result<[u8; 32], ErrorInfo> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(internal_err)?;
    Ok(bytes)
}

const POSTGRES: &str = r#"  pgsql:
    image: postgres:17-alpine
    environment:
      POSTGRES_DB: laravel
      POSTGRES_USER: laravel
      POSTGRES_PASSWORD: "${MAST_DB_PASSWORD:?Run Mast database setup}"
    ports: ["127.0.0.1:${MAST_DB_PORT:?Run Mast database setup}:5432"]
    volumes: ["database:/var/lib/postgresql/data"]
    healthcheck:
      test: ["CMD", "pg_isready", "-U", "laravel"]
      interval: 2s
      timeout: 3s
      retries: 30
"#;
const MYSQL: &str = r#"  mysql:
    image: mysql:8.4
    environment:
      MYSQL_DATABASE: laravel
      MYSQL_USER: laravel
      MYSQL_PASSWORD: "${MAST_DB_PASSWORD:?Run Mast database setup}"
      MYSQL_RANDOM_ROOT_PASSWORD: "yes"
    ports: ["127.0.0.1:${MAST_DB_PORT:?Run Mast database setup}:3306"]
    volumes: ["database:/var/lib/mysql"]
    configs:
      - source: test-databases
        target: /docker-entrypoint-initdb.d/10-laravel-tests.sql
    healthcheck:
      test: ["CMD", "mysqladmin", "ping", "-h", "127.0.0.1"]
      interval: 2s
      timeout: 3s
      retries: 40
"#;

// Laravel's parallel test runners create sibling databases. Limit privileges
// to that family. The app keeps its normal non-root user for the test run.
const MYSQL_TEST_DATABASES: &str = r#"configs:
  test-databases:
    content: |
      GRANT ALL ON `laravel\_test`.* TO 'laravel'@'%';
      GRANT ALL ON `laravel\_test\_%`.* TO 'laravel'@'%';
"#;

fn compose(mysql: bool) -> String {
    let db = if mysql { MYSQL } else { POSTGRES };
    let header = r#"# Laravel host services managed by Mast
services:
"#;
    let redis = r#"  redis:
    image: redis:7-alpine
    ports: ["127.0.0.1:${MAST_REDIS_PORT:?Run Mast database setup}:6379"]
    volumes: ["cache:/data"]
volumes:
  database:
  cache:
"#;
    let grants = if mysql { MYSQL_TEST_DATABASES } else { "" };
    [header, db, redis, grants].concat()
}

pub(crate) fn managed_stack(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("compose.yaml"))
        .is_ok_and(|src| src == compose(false) || src == compose(true))
}

/// A unique Compose name isolates both volumes even for two worktrees
/// with the same folder name. Never replace a team's Compose file.
fn provision(
    dir: &Path,
    backups: &Path,
    framework: Framework,
    mysql: bool,
) -> Result<(), ErrorInfo> {
    use std::io::Write;
    let file = dir.join("compose.yaml");
    let yaml = compose(mysql);
    let create = !mast_project::has_compose_file(dir);
    if !create
        && (file.is_symlink() || std::fs::read_to_string(&file).as_deref().ok() != Some(&yaml))
    {
        return Err(invalid(
            "a Compose file already exists. Configure its published ports in DATABASE_URL and REDIS_URL, or use its existing database type.",
        ));
    }
    let path = dir.join(".env");
    let vars = mast_compose::parse_env_file(&path);
    let stack = stack_name(dir);
    if !create && vars.get("MAST_STACK_NAME") == Some(&stack) {
        return Err(invalid(
            "services are already configured for this checkout. Start the project to bring them up.",
        ));
    }
    if std::env::var("COMPOSE_PROJECT_NAME").is_ok_and(|name| name != stack) {
        return Err(invalid(
            "Unset the COMPOSE_PROJECT_NAME override before provisioning services.",
        ));
    }
    bootstrap_env(dir, backups)?;
    let bind = || std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(internal_err);
    let db = bind()?;
    let cache = bind()?;
    let db_port = db.local_addr().map_err(internal_err)?.port();
    let redis_port = cache.local_addr().map_err(internal_err)?.port();
    let password = URL_SAFE_NO_PAD.encode(random_secret()?);
    let scheme = if mysql { "mysql" } else { "postgres" };
    if create {
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(internal_err)?;
        tmp.write_all(yaml.as_bytes()).map_err(internal_err)?;
        tmp.persist_noclobber(&file).map_err(internal_err)?;
    }
    mast_laravel::edit_env_file(&path, Some(backups), |env| {
        env.set("COMPOSE_PROJECT_NAME", &stack)?;
        env.set("MAST_STACK_NAME", &stack)?;
        env.set("MAST_DB_PASSWORD", &password)?;
        env.set("MAST_DB_PORT", &db_port.to_string())?;
        env.set("MAST_REDIS_PORT", &redis_port.to_string())?;
        if framework == Framework::LaravelRust {
            env.set("DB_CONNECTION", scheme)?;
        } else {
            // Go's DB_CONNECTION selects a named connection in application
            // code. The default connection is inferred from DATABASE_URL.
            env.remove("DB_CONNECTION")?;
        }
        env.set(
            "DATABASE_URL",
            &format!("{scheme}://laravel:{password}@127.0.0.1:{db_port}/laravel"),
        )?;
        env.set("REDIS_URL", &format!("redis://127.0.0.1:{redis_port}/0"))
    })
    .map_err(crate::env_write_error)?;
    Ok(())
}

fn bootstrap_env(dir: &Path, backups: &Path) -> Result<(), ErrorInfo> {
    let path = dir.join(".env");
    if path.is_symlink() {
        return Err(invalid("refusing to edit a symlinked .env"));
    }
    let example = dir.join(".env.example");
    if !path.exists() && example.is_file() {
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(internal_err)?;
        std::io::copy(&mut std::fs::File::open(example).map_err(internal_err)?, &mut tmp)
            .map_err(internal_err)?;
        tmp.persist_noclobber(&path).map_err(internal_err)?;
    }
    let vars = mast_compose::parse_env_file(&path);
    let mut keys = Vec::new();
    if vars.get("APP_KEY").is_none_or(|s| s.trim().is_empty()) {
        keys.push(("APP_KEY", format!("base64:{}", STANDARD.encode(random_secret()?))));
    }
    // Only initialize an empty Reverb configuration from the starter.
    let reverb = ["REVERB_APP_ID", "REVERB_APP_KEY", "REVERB_APP_SECRET"];
    if reverb.iter().all(|k| vars.get(*k).is_some_and(String::is_empty)) {
        keys.push(("REVERB_APP_ID", mast_project::project_id(dir)));
        for k in &reverb[1..] {
            keys.push((*k, URL_SAFE_NO_PAD.encode(random_secret()?)));
        }
    }
    if !keys.is_empty() {
        mast_laravel::edit_env_file(&path, Some(backups), |env| {
            for (key, value) in keys {
                env.set(key, &value)?;
            }
            Ok(())
        })
        .map_err(crate::env_write_error)?;
    }
    Ok(())
}

impl Engine {
    pub(crate) fn native_project(&self, id: &ProjectId) -> Result<(Framework, PathBuf), ErrorInfo> {
        let state = self.inner.state.lock().unwrap();
        let e = state.projects.get(&id.0).ok_or_else(|| invalid("project removed"))?;
        let f = e
            .summary
            .framework
            .filter(|f| f.uses_host())
            .ok_or_else(|| invalid("select a Laravel Rust or Go app"))?;
        Ok((f, e.record.path.clone()))
    }

    pub(crate) async fn run_host_task(
        &self,
        h: &Arc<OpHandle>,
        op: OperationId,
        id: &ProjectId,
        task: HostTask,
    ) -> Result<(), ErrorInfo> {
        let (framework, dir) = self.native_project(id)?;
        let setup = matches!(task, HostTask::Setup | HostTask::Postgres | HostTask::Mysql);
        if setup && self.inner.host_runs.lock().unwrap().contains_key(&id.0) {
            return Err(invalid("stop the app before configuring it"));
        }
        if !self.inner.busy_projects.lock().unwrap().insert(id.0.clone()) {
            return Err(invalid("another project operation is in progress"));
        }
        let result = self.host_task_in(h, op, &dir, framework, task).await;
        self.inner.busy_projects.lock().unwrap().remove(&id.0);
        self.hint();
        result
    }

    async fn host_task_in(
        &self,
        h: &Arc<OpHandle>,
        op: OperationId,
        dir: &Path,
        framework: Framework,
        task: HostTask,
    ) -> Result<(), ErrorInfo> {
        let long = Duration::from_secs(3600);
        let mut env = tool_env();
        if !matches!(task, HostTask::Setup | HostTask::Postgres | HostTask::Mysql) {
            ensure_checkout(dir, &mast_compose::parse_env_file(&dir.join(".env")))?;
        }
        let args = match task {
            HostTask::Setup | HostTask::Postgres | HostTask::Mysql => {
                let backups =
                    self.inner.deps.store.backups_dir().join(mast_project::project_id(dir));
                if task != HostTask::Setup {
                    provision(dir, &backups, framework, task == HostTask::Mysql)?;
                    self.record_config_write(
                        &dir.join(".env"),
                        vec!["Configured isolated database and Redis URLs".into()],
                        &Ok::<_, ErrorInfo>(()),
                    );
                    self.hint();
                    let compose = ["docker", "compose", "-f", "compose.yaml", "up", "-d", "--wait"]
                        .map(String::from);
                    let filter = Redactor::from_env_file(&dir.join(".env"));
                    self.run_streamed_command_env(h, op, &compose, Some(dir), &env, &filter, long)
                        .await?;
                    return Ok(());
                }
                bootstrap_env(dir, &backups)?;
                self.hint();
                if dir.join("package.json").is_file() {
                    let install = ["npm", "install"].map(String::from);
                    let filter = Redactor::from_env_file(&dir.join(".env"));
                    self.run_streamed_command_env(h, op, &install, Some(dir), &env, &filter, long)
                        .await?;
                }
                if framework == Framework::LaravelGo {
                    vec!["go".into(), "mod".into(), "download".into()]
                } else {
                    vec!["cargo".into(), "fetch".into()]
                }
            }
            HostTask::Test => argv(framework, "test"),
            HostTask::Migrate => argv(framework, "migrate"),
            HostTask::MigrationStatus => argv(framework, "migrate:status"),
            HostTask::Seed => argv(framework, "db:seed"),
            HostTask::Routes => argv(framework, "route:list"),
        };
        let filter = Redactor::from_env_file(&dir.join(".env"));
        env.push(("NO_COLOR".into(), "1".into()));
        self.run_streamed_command_env(h, op, &args, Some(dir), &env, &filter, long).await
    }

    pub(crate) async fn create_host(
        &self,
        h: &Arc<OpHandle>,
        op: OperationId,
        parent: &str,
        name: &str,
        framework: Framework,
        provision_db: bool,
    ) -> Result<(), ErrorInfo> {
        let repo = match framework {
            Framework::LaravelRust => "https://github.com/laravel/rust.git",
            Framework::LaravelGo => "https://github.com/laravel/go.git",
            _ => return Err(invalid("use the Sail wizard for PHP")),
        };
        let dir = crate::project_ops::new_project_target(parent, name)?;
        // A private staging folder keeps partial clones out of discovery.
        let temp = tempfile::tempdir_in(parent).map_err(internal_err)?;
        let src = temp.path().join("starter");
        let clone =
            ["git", "clone", "--depth", "1", "--branch", "0.x", repo, "starter"].map(String::from);
        self.run_streamed_command(
            h,
            op,
            &clone,
            Some(temp.path()),
            &Redactor::default(),
            Duration::from_secs(900),
        )
        .await?;
        if mast_project::framework(&src) != Some(framework) {
            return Err(invalid("the starter is missing the expected Laravel dependency"));
        }
        std::fs::remove_dir_all(src.join(".git")).map_err(internal_err)?;
        if dir.exists() {
            return Err(invalid("the destination was created while downloading the starter"));
        }
        std::fs::rename(src, &dir).map_err(internal_err)?;
        self.import_project_at(dir.clone()).await?;
        self.host_task_in(h, op, &dir, framework, HostTask::Setup).await?;
        if provision_db {
            self.host_task_in(h, op, &dir, framework, HostTask::Postgres).await?;
            self.host_task_in(h, op, &dir, framework, HostTask::Migrate).await?;
        }
        self.hint();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn setup_preserves_keys_and_uses_the_frameworks_connection_format() {
        for framework in [Framework::LaravelGo, Framework::LaravelRust] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            let backups = dir.join("backups");
            fs::write(dir.join(".env.example"), "APP_KEY=\nREVERB_APP_ID=\nREVERB_APP_KEY=\nREVERB_APP_SECRET=\nDB_CONNECTION=old\n").unwrap();
            bootstrap_env(dir, &backups).unwrap();
            let path = dir.join(".env");
            let first = mast_compose::parse_env_file(&path);
            assert_eq!(
                STANDARD.decode(first["APP_KEY"].strip_prefix("base64:").unwrap()).unwrap().len(),
                32
            );
            assert!(!first["REVERB_APP_SECRET"].is_empty());
            provision(dir, &backups, framework, false).unwrap();
            let env = mast_compose::parse_env_file(&path);
            assert_eq!(env["APP_KEY"], first["APP_KEY"]);
            assert_eq!(env["REVERB_APP_SECRET"], first["REVERB_APP_SECRET"]);
            if framework == Framework::LaravelGo {
                assert!(!env.contains_key("DB_CONNECTION"));
            } else {
                assert_eq!(env["DB_CONNECTION"], "postgres");
            }
            assert!(env["DATABASE_URL"].starts_with("postgres://laravel:"));
            assert_ne!(env["MAST_DB_PORT"], env["MAST_REDIS_PORT"]);
            assert!(managed_stack(dir));
            assert!(
                !fs::read_to_string(dir.join("compose.yaml"))
                    .unwrap()
                    .contains(&env["MAST_DB_PASSWORD"])
            );
            assert!(provision(dir, &backups, framework, false).is_err());
            assert_eq!(mast_compose::parse_env_file(&path), env);
        }
    }

    #[test]
    fn only_mysql_grants_the_app_user_access_to_sibling_test_databases() {
        let mysql = compose(true);
        assert!(mysql.contains("/docker-entrypoint-initdb.d/10-laravel-tests.sql"));
        assert!(mysql.contains(r"GRANT ALL ON `laravel\_test\_%`.* TO 'laravel'@'%'"));
        assert!(!mysql.contains("GRANT ALL ON *.*"));
        assert!(!compose(false).contains("GRANT"));
    }

    #[test]
    fn copied_stacks_need_their_own_volumes_before_use() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("main/app");
        let b = root.path().join("feature/app");
        let backups = root.path().join("backups");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        provision(&a, &backups, Framework::LaravelRust, true).unwrap();
        for file in [".env", "compose.yaml"] {
            fs::copy(a.join(file), b.join(file)).unwrap();
        }
        let first = mast_compose::parse_env_file(&a.join(".env"));
        assert!(ensure_checkout(&b, &first).is_err());
        provision(&b, &backups, Framework::LaravelRust, true).unwrap();
        let second = mast_compose::parse_env_file(&b.join(".env"));
        ensure_checkout(&b, &second).unwrap();
        assert_eq!(second["DB_CONNECTION"], "mysql");
        assert_ne!(first["COMPOSE_PROJECT_NAME"], second["COMPOSE_PROJECT_NAME"]);
        assert_ne!(first["MAST_DB_PASSWORD"], second["MAST_DB_PASSWORD"]);
        assert_eq!(first, mast_compose::parse_env_file(&a.join(".env")));
    }

    #[test]
    fn custom_compose_is_untouched_even_without_dotenv() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        fs::write(dir.join("docker-compose.yml"), "services: {}").unwrap();
        assert!(provision(dir, &dir.join("backups"), Framework::LaravelGo, false).is_err());
        assert!(!dir.join(".env").exists());
        assert!(!dir.join("compose.yaml").exists());
        assert_eq!(fs::read_to_string(dir.join("docker-compose.yml")).unwrap(), "services: {}");
    }
}
