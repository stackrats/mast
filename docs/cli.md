# Command line and coding agents

`mast` controls the same projects as the desktop app. [Install it](install.md#command-line-only) on its own or next to the app.

## Projects

```sh
mast status                      # every project and what is running
mast start <project>
mast stop <project>
mast restart <project>
mast rebuild <project>           # rebuild images and recreate containers
mast start <project> --service <name>
mast diagnose
mast history                     # what Mast ran
```

Name a project by its name or part of its path.

`mast status --json` prints everything as JSON, for scripts and widgets like the [Omarchy bar plugin](https://github.com/stackrats/omarchy-mast).

## Workspaces and commands

```sh
mast workspace start <workspace>       # its projects, in the right order
mast workspace stop <workspace>
mast start <project> --command dev     # a saved command
mast stop <project> --command dev      # whoever started it
```

A saved command keeps running after `mast` exits, so the desktop app or `mast-daemon` has to be running. The app shows it and can stop it.

## Data snapshots

```sh
mast snapshot <project> <service>
mast snapshots <project>
```

You can only restore one in the app.

## Agents

```sh
mast agents                            # sessions, leftovers and worktrees
mast agents <project> --stop <pid>
mast agents --clean-up                 # stop what nothing is using
```

## Laravel Rust and Go

```sh
mast task <project> migration-status
mast test <project>
```

The tasks are `setup`, `postgres`, `mysql`, `migrate`, `migration-status`, `seed`, `routes` and `test`. Keep the desktop app or `mast-daemon` running so the server stays up.

## With and without the app

If the app or `mast-daemon` is running, `mast` connects to it. If not, it does the work itself. When another Mast process is in charge and `mast` can't reach it, `mast` can only read.

`mast-daemon` gives you the same engine without the window.

## Coding agents (MCP)

Mast has an MCP server, so an agent can see and control your projects without guessing at `docker compose`. Add this command to your agent's MCP settings as a stdio server:

```sh
mast mcp
```

| Tools                                            | What the agent can do                             |
| ------------------------------------------------ | ------------------------------------------------- |
| `mast_status`, `mast_wait`                       | See projects, health and ports, and wait for them |
| `mast_logs`, `mast_laravel_log`, `mast_captures` | Read service logs, app errors and captures        |
| `mast_diagnose`, `mast_history`                  | Find problems and see what ran                    |
| `mast_run_command`                               | Run your saved commands, and only those           |
| `mast_test`                                      | Run the tests of a Laravel Rust or Go app         |
| `mast_agents`                                    | See what other agents left running                |

It can also start, stop, restart and rebuild projects, and take data snapshots. Restoring a snapshot and cleaning up after other agents stay with you, in the app.
