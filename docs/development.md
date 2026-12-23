# Development

Mast is a Rust engine with a Tauri 2 and Vue 3 desktop app.

```text
Desktop app ─┐
Tray ────────┼─ MastClient ── mast-engine ── Docker, Compose, Laravel
mast ────────┘
```

One engine owns all the state, and every client uses the same `MastClient` trait. Whichever process holds the engine serves a socket, so the others connect to it instead of starting their own. `mast-daemon` serves the same socket without a window.

- `engine/` has the engine and its crates
- `clients/desktop-vue/` has the desktop app
- `clients/mast-cli/` has the command line and the MCP server
- [`docs/adr/`](adr) has the design decisions and why they were made

## Set up

On Debian or Ubuntu, install the system packages:

```sh
sudo apt install build-essential curl libwebkit2gtk-4.1-dev libssl-dev \
  libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev
```

Then install Rust, Vite+ and the Tauri command. Open a new terminal before the last one:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
curl -fsSL https://vite.plus | bash
cargo install tauri-cli --version '^2.0.0' --locked
```

## Run

```sh
git clone https://github.com/stackrats/mast.git
cd mast
vp install
cargo tauri dev
```

Run `vp install` again after pulling changes. `cargo tauri dev` also starts the frontend, on port 1420. To run the frontend alone, use `vp dev` in `clients/desktop-vue`, not in the root of the repo.

## Test

```sh
cargo test --workspace
vp check
cd clients/desktop-vue && vp test run
```

Tests that need Docker are skipped if it isn't there. Don't reformat anything in `fixtures/`. Its odd formatting is there to prove that Mast's edits leave the rest of a file alone.

## Build

```sh
cargo tauri build                    # .deb, .rpm and AppImage on Linux
cargo tauri build --bundles deb      # only the .deb
cargo build --release -p mast-cli    # the command line
```

Packages go to `target/release/bundle/`, and `mast` to `target/release/`. The packages contain only the desktop app. To build for ARM, build on an ARM machine.

## Common problems

**"Can't detect any appindicator library"** means the development package is missing. The runtime library isn't enough:

```sh
sudo apt install libayatana-appindicator3-dev
```

**"Waiting for your frontend dev server"** that never ends means an old process is holding port 1420. Stop it, then run `cargo tauri dev` again:

```sh
pkill -f vite-plus-core
```
