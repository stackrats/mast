# Guide

What Mast does, page by page. New here? Start with the [README](../README.md).

- [Find your projects](#find-your-projects)
- [The project page](#the-project-page)
- [Workspaces](#workspaces)
- [Processes and commands](#processes-and-commands)
- [Logs](#logs)
- [Diagnose](#diagnose)
- [Local HTTPS](#local-https)
- [Public sharing](#public-sharing)
- [Add services](#add-services)
- [Data snapshots](#data-snapshots)
- [PHP and Node versions](#php-and-node-versions)
- [Environment editor](#environment-editor)
- [Resource use](#resource-use)
- [Coding agents](#coding-agents)
- [Laravel Rust and Go](#laravel-rust-and-go)
- [New projects](#new-projects)
- [Keyboard, sidebar and tray](#keyboard-sidebar-and-tray)

## Find your projects

<img src="media/home.webp" alt="The Home page: totals, every running project with its CPU and memory, and recent workspaces" width="100%">

Choose the folders Mast should watch, from **Home** or **Settings**. Mast finds the Laravel Sail, Docker Compose, Laravel Rust and Laravel Go projects in them, and you import the ones you want.

Removing a watched folder also removes its projects from Mast, unless another watched folder covers them. Commands Mast was running for them stop first. Your files are never touched.

If a project's folder moves or goes missing, Mast shows a path error until it is back or you import it from its new place.

## The project page

<img src="media/project-dark.webp" alt="A project page with a database selected and its connection details in the side panel" width="100%">

A project page lists its services, processes, saved commands and configuration. Each row has its own start, stop and restart.

The icons under the project's name open the site, your editor, a terminal, Tinker and the project folder. The ones after them open the environment editor, HTTPS, sharing, the app log, resource use and Diagnose. Tinker opens in the app container, so you don't need PHP on your machine.

Select a row to see its details in the side panel, which you can drag wider:

- **A database** shows its host, port, name, user and password, read fresh from `.env`. Copy any of them, copy a connection URL, or choose **Open in database client** to hand it to TablePlus, DBeaver or whichever app opens those links.
- **Mailpit, Meilisearch, MinIO** and others with a web page open in your browser, on whatever port they use.
- **Every service** has its logs, a shell, and **Capture logs**. Services that keep data also have [**Snapshots**](#data-snapshots).

## Workspaces

<img src="media/workspace-dark.webp" alt="Starting a workspace of four projects in three steps" width="100%">

A workspace is a group of projects that start together. Say which projects need which, and Mast works out the steps. Each step waits until the one before it is ready.

Projects in the same step start side by side, up to three at a time. If one fails, only the projects that need it are skipped. The rest still start.

The **Map** shows the steps from left to right, and **List** shows the same as rows. The side panel shows what the workspace costs, the network its projects share, and its recent activity.

Create a workspace with the **+** beside **Workspaces** in the sidebar.

## Processes and commands

Mast runs Reverb, Horizon, queue workers and the scheduler for each project, and shows whether they are up. When your code or configuration changes, it restarts the ones it started. It waits for the old process to stop before starting the new one. Changes to dependencies, caches and logs don't cause a restart.

**Commands** are your own: `sail npm run dev`, a test run, anything. A command can:

- start with the project, by itself or after another command is up
- count as ready once it prints a certain text
- restart if it dies, with a growing delay, and give up if it keeps crashing
- restart when files matching a pattern change, such as `app/** config/**`
- run in another folder, such as `../frontend`, so a separate frontend sits with its backend

### Share commands with your team

Put commands in a `mast.yml` at the root of the project, and everyone who clones it gets the same ones:

```yaml
commands:
  vite:
    command: sail npm run dev
    auto_start: true
    ready_when: "ready in"
  queue:
    command: sail artisan queue:work
    auto_start: true
    after: vite
    auto_restart: true
    restart_when_changed:
      - app/**
      - config/**
```

**Share via mast.yml** writes your saved commands to the file for you. A command you save under the same name replaces the shared one on your machine only. A mistake in the file shows as a warning on the project, and the project still loads.

## Logs

The logs drawer at the bottom of the window has a tab for each kind:

- **Logs** follows one service.
- **App log** reads `storage/logs/laravel.log`.
- **Output** shows what starts, stops and commands print.
- **History** lists every command Mast ran and every file it changed.
- **Captures** keeps the last output of containers that went down.
- **Resources** ranks everything that is running. See [Resource use](#resource-use).

### App log

<img src="media/app-log.webp" alt="The app log with one error open, showing its stack trace with links to each file" width="100%">

Each error and its stack trace is one entry, with filters for warnings and errors. Files named in a trace are links: select one, and your editor opens it at that line. **Clear** empties the file.

### Captures

<img src="media/captures-dark.webp" alt="The Captures tab showing the final log lines of a container that ran out of memory" width="100%">

A container's log stream ends when the container does, and recreating the container throws its old log away. So Mast saves the last minute of output:

- before it stops, restarts or rebuilds a container
- when a container exits or turns unhealthy, even if Mast was closed at the time
- when a workspace gives up waiting for a project to be ready
- when you choose **Capture logs**

Captures are saved to disk, so they survive a restart. Values that look like secrets in your `.env` are removed first.

## Diagnose

<img src="media/diagnose-dark.webp" alt="The Diagnose page with a selected warning, showing the .env file before and after the repair" width="100%">

Diagnose checks one project or all of them, and your machine. Findings are grouped by how much they matter. Each one says what Mast saw and, where there is a repair, how risky it is and exactly what it will change. After a repair Mast checks again.

Some of what it catches:

- The database refuses the login after you changed `.env`. Mast updates the live server and leaves your data alone.
- You moved a database to a version that can't read its data. Mast refuses the change, because the container would only crash, and explains the safe way.
- An `.env` edit did nothing. Mast points to the cached config, or to the containers that need recreating.
- Breakpoints never hit. The Xdebug check says which link in the chain is broken.
- Pages lost their CSS and rebuilding doesn't help. A dead Vite server left a file behind, and Mast can remove it.
- The project still uses MailHog, or root owns files in `storage/`.

When a start or a command fails, Mast also reads its output for known causes. If there is a repair, the failure has its own **Fix** button.

## Local HTTPS

<img src="media/https.webp" alt="The Local HTTPS dialog with storefront.test enabled" width="640">

Give a project a `.test` domain, and Mast serves it at `https://myapp.test` with a certificate your browser trusts. The certificate authority exists only on your machine. The address stays the same when ports move, and secure cookies, service workers and OAuth callbacks work.

Two steps need your permission, once: a line in your hosts file, and trusting the certificate authority. Each has a **Fix** button that shows what will change. To do them yourself, copy the hosts line and the certificate from the same dialog.

**Reverb** uses the same address. WebSocket connections to `wss://myapp.test/app` go to Reverb, and ordinary pages under `/app/…` still reach your app. Sail doesn't publish Reverb's port by default, and Mast tells you when it is missing.

**A separate frontend** can have a domain too. Any command that runs on your machine, such as `vp dev`, can claim one from this dialog. Mast follows the port the command prints, even if Vite picks another. Use names that share a parent, like `api.myapp.test` and `web.myapp.test`, or the browser won't send session cookies between them. Mast warns you if they don't.

Once a domain is on, Mast loads it and reports what is in the way, such as a dev server that refuses the name, or a `SESSION_DOMAIN` or `SANCTUM_STATEFUL_DOMAINS` that still names the old address.

## Public sharing

<img src="media/share.webp" alt="The Share dialog with a public address and a QR code" width="640">

**Share** runs `sail share` for you. It publishes the running app at a temporary public URL, with a QR code to open it on your phone.

Before it starts, Mast shows what will be shared and warns you if a running Vite server would break the page's assets. If the dashboard port is taken, it picks a free one. **Stop sharing** ends the tunnel.

## Add services

<img src="media/services.webp" alt="The Services dialog with installed services, and others to add" width="640">

**Add service** puts Redis, Mailpit, Meilisearch, MinIO, PostgreSQL, MariaDB, MySQL, Typesense or RustFS in your Compose file, and removes them again. You can also add a custom service from any image. Mast recognises the services you already have and, where it can, offers other versions.

## Data snapshots

<img src="media/snapshots.webp" alt="The snapshots dialog for a MariaDB service with two snapshots" width="640">

Take a snapshot before a risky migration. Any service with named volumes has them: databases, Redis, Meilisearch. Mast stops the container briefly, copies its volumes, and starts it again.

Restoring asks you to confirm, and takes a snapshot of the current data first unless you turn that off. Snapshots are ordinary Docker volumes labelled `mast.*`. They stay on your machine and survive reinstalling Mast.

You can also [take one from the command line](cli.md#data-snapshots).

## PHP and Node versions

Open **Configuration** on the project page and choose the PHP or Node row to switch version. Mast updates the build and the image tag together, rebuilds without cache, and recreates the container if it was running. Then it runs `php -v` or `node -v` inside to check. Versions that can't work are refused before anything changes.

**Extensions and limits**, under PHP, shows the loaded extensions and settings like `memory_limit`, read from the running container. Open its `php.ini` or `Dockerfile` in your editor, then choose **Rebuild to apply**.

## Environment editor

<img src="media/env.webp" alt="The environment editor with secrets hidden" width="640">

Edit `.env` without leaving Mast. Secrets are hidden until you show them, the rest of the file stays as it was, and Mast lists the keys that are in `.env.example` but missing from `.env`, ready to add.

## Resource use

<img src="media/resources.webp" alt="The Resources tab, with every running service ordered by CPU" width="100%">

Mast shows CPU and memory for each service, project and workspace. The **Resources** tab lists every running service, busiest first, so the top row is the one to stop.

- **CPU is in cores**, not a percentage. `2.3 of 8 cores` is clearer than `230%`.
- **Memory leaves out the page cache**, like `docker stats`. The bar shows how close a service is to its limit, or its share of the machine if it has none.

Mast measures only while its window is visible.

## Coding agents

<img src="media/agents.webp" alt="The Agents page with two sessions, a leftover process and two worktrees" width="100%">

Agents like Claude Code and Codex start dev servers, browsers and whole Sail stacks, often in their own git worktrees. Those can keep running long after the session ends. The **Agents** page shows all of it:

- **Sessions** working now, and what each one has running
- **Left running**: processes whose session has ended, with the memory they hold
- **Worktrees**, wherever they are, with their branch, uncommitted changes, unmerged commits and containers

Stop anything on its own, or use **Clean up** to review every leftover at once. What nothing is using is already ticked. Clean up never removes a worktree.

Removing a worktree stops what runs in it and removes its containers. Its branch is kept, and Mast asks again before it discards uncommitted changes. It refuses while an agent is still working there.

The project page has the same list for that project. Processes on your machine are watched on Linux only. Worktrees and their containers are shown everywhere.

Agents can use Mast themselves. See [the MCP server](cli.md#coding-agents-mcp).

## Laravel Rust and Go

Mast builds and runs [Laravel Rust](https://github.com/laravel/rust/tree/0.x) and [Laravel Go](https://github.com/laravel/go/tree/0.x) apps directly on your machine. You need Git, the toolchain named in the project's `Cargo.toml` or `go.mod`, and Node.js with npm for the frontend.

**New Laravel project…** creates one from the official 0.x starter, and offers to start PostgreSQL and Redis in Docker and run the first migrations. You can also import a project you already have. One with its own Compose file keeps using it. If that file only runs databases and the like, stop the project and choose **Run app on host**.

1. Open **Setup, database & idle suspension** and choose **Set up dependencies**. This creates `.env` if it is missing, fills in an empty app key, and installs the Rust or Go and npm packages. Only do this for projects you trust.
2. Set `DATABASE_URL` and `REDIS_URL`, or let Mast create the services. It writes a new `compose.yaml` and updates `.env`, and leaves a Compose file of your own alone. Both starters use PostgreSQL. To use MySQL, turn on its driver in your app first.
3. Choose **Start**. Mast serves the app on `SERVER_PORT`, or on 8000. If that port is busy it picks a free one and shows the address.
4. Run **Test**, **Routes**, **Migration status**, **Migrate** and **Seed** with their buttons. Start queue workers, the scheduler, Reverb and Vite under **Processes**.

Mast rebuilds the app and restarts its workers when the source or `.env` changes. During a long rebuild, requests can get an HTTP 503 with a time to try again. **Builds & logs** keeps recent output and the last three builds.

After 15 minutes without a request the app goes to sleep, and the next request wakes it. Choose **Never** if it has queues or scheduled work to do. **Stop** also stops its services and keeps their data.

To work in a git worktree, import it as its own project and create its services there. It gets its own databases and ports. If you set the database URLs yourself, make sure they don't point at the original.

### LaraNative

Add the phone preview to `mast.yml`:

```yaml
commands:
  Phone preview:
    command: laranative dev --no-open
```

Start it, open the console address it prints, and scan **Connect** with LaraNative Dev on your phone.

## New projects

**New Laravel project…** in the **App** menu creates a Sail project in containers, so you don't need PHP on your machine.

It can also clone one from a git URL. Mast then does what a fresh clone needs, which is `composer install`, `.env` and an app key, and imports it with the commands from its `mast.yml`. Anything still missing shows in Diagnose. A URL with a password or token in it is refused, because Mast keeps a history of the commands it runs.

### Open in Mast links

Put a link in your project's README, and a teammate can clone it from the browser:

```text
mast://clone?url=git%40github.com%3Aacme%2Fshop.git
```

`mast://project/<name>` opens a project, and `mast://agents` opens the Agents page. A link only opens or fills in a page. It never clones, starts or stops anything by itself.

## Keyboard, sidebar and tray

<img src="media/palette.webp" alt="The command palette filtered to one project" width="560">

`Ctrl+K` opens the command palette, which can do almost anything in Mast. `Ctrl+1` to `Ctrl+9` jump to a project, `Ctrl+B` hides the sidebar, and `?` lists every shortcut. On a Mac, use `Cmd`.

In the sidebar, right-click a project or workspace to start, stop or open it. Drag rows to reorder them, or drop a project on a workspace to add it.

You can close the window and use the tray icon to start and stop projects and workspaces.

<img src="media/tray.png" alt="The tray menu with workspaces and projects" width="400">
