<div align="center">

<a href="https://mast.sh">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/logo-dark.svg">
    <img src="docs/media/logo-light.svg" alt="Mast" width="300">
  </picture>
</a>

### Keep Sail. Lose the juggling.

A desktop app that runs all your Laravel Sail projects from one window.<br>
Free and open source, for Linux, macOS and Windows.

[**Download**](../../releases/latest) · [**Website**](https://mast.sh) · [**Guide**](docs/guide.md)

[![Latest release](https://img.shields.io/github/v/release/stackrats/mast?style=flat-square&color=10b981&label=release)](../../releases/latest)
[![License: MIT](https://img.shields.io/github/license/stackrats/mast?style=flat-square&color=10b981)](LICENSE)

<br>

<a href="docs/guide.md#workspaces">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/workspace-dark.webp">
    <img src="docs/media/workspace-light.webp" alt="Starting a workspace of four projects: each step waits until the one before it is ready" width="100%">
  </picture>
</a>

<sub>One click starts four projects in the right order. Each step waits until the one before it is ready.</sub>

</div>

## Every project on one page

Start, stop and restart anything, see what it costs in CPU and memory, and open its site, editor, shell or logs. Select a database to copy its credentials or open it in your database client.

<a href="docs/guide.md#the-project-page">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/project-dark.webp">
    <img src="docs/media/project-light.webp" alt="A project page listing its services, processes and commands, with a database's connection details beside them" width="100%">
  </picture>
</a>

## Problems found, and fixed

Diagnose runs more than 40 checks for the things that eat afternoons: a password that no longer matches the database, a cached config, a dead port, files owned by root. You see exactly what a repair will change before it runs.

<a href="docs/guide.md#diagnose">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/diagnose-dark.webp">
    <img src="docs/media/diagnose-light.webp" alt="The Diagnose page with a selected warning, showing the .env file before and after the repair" width="100%">
  </picture>
</a>

## Logs that outlive the container

When a container stops or crashes, Docker's log stream ends with it. Mast keeps the last minute of output, so you can still read why it went down.

<a href="docs/guide.md#captures">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/captures-dark.webp">
    <img src="docs/media/captures-light.webp" alt="The Captures tab showing the final log lines of a search container that ran out of memory" width="100%">
  </picture>
</a>

## And the rest

| Feature                                                       | What it does                                                                   |
| ------------------------------------------------------------- | ------------------------------------------------------------------------------ |
| [**Local HTTPS**](docs/guide.md#local-https)                  | Open `https://myapp.test` with a certificate your browser trusts               |
| [**Public sharing**](docs/guide.md#public-sharing)            | Get a temporary public URL and a QR code for your phone                        |
| [**Processes**](docs/guide.md#processes-and-commands)         | Run Horizon, Reverb, queues and your own commands, restarted when code changes |
| [**Team setup**](docs/guide.md#share-commands-with-your-team) | Commit your commands in `mast.yml` so everyone gets the same ones              |
| [**Data snapshots**](docs/guide.md#data-snapshots)            | Copy a database before a risky migration, and restore it after                 |
| [**PHP and Node**](docs/guide.md#php-and-node-versions)       | Switch versions; Mast rebuilds the container and checks the result             |
| [**Services**](docs/guide.md#add-services)                    | Add Redis, Mailpit, Meilisearch and more to your Compose file                  |
| [**Coding agents**](docs/guide.md#coding-agents)              | See what agents are running, clean up after them, and let them use Mast by MCP |
| [**Laravel Rust and Go**](docs/guide.md#laravel-rust-and-go)  | Build and run them next to your Sail projects                                  |

## Install

You need Docker with Compose v2.

| Platform    | Download from the [latest release](../../releases/latest) |
| ----------- | --------------------------------------------------------- |
| **Linux**   | `.deb`, `.rpm` or AppImage                                |
| **macOS**   | `.dmg`, for Apple Silicon (`aarch64`) or Intel (`x64`)    |
| **Windows** | `x64-setup.exe`, with Docker Desktop                      |

The macOS and Windows builds are unsigned, so [the first launch takes an extra step](docs/install.md). Once Mast is open, choose the folders your projects live in and import what it finds.

### Command line

The `mast` command controls the same projects as the app. On Linux or macOS:

```sh
curl -fsSL https://mast.sh/install | sh
```

Then, for example:

```sh
mast status
mast workspace start acme
mast diagnose
```

It also has an MCP server for coding agents, `mast mcp`. See [the command line guide](docs/cli.md), or [the install notes](docs/install.md) for Windows.

## Your projects stay yours

Mast works on top of Sail and Docker Compose. It doesn't replace them.

- **It runs the commands you would.** Every one is listed in the app with its output.
- **Docker is the source of truth.** Changes you make in a terminal show up in Mast.
- **Your files stay standard.** Close Mast and `sail up` works as it always did.

## Contributing

Issues and pull requests are welcome. If Mast misreads your Sail or Compose setup, open an issue with the configuration and what you expected.

Mast is built with Rust, Tauri and Vue. [The development guide](docs/development.md) covers building and testing it, and [the decision records](docs/adr) explain why it works the way it does.

[MIT licensed](LICENSE).
