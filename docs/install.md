# Install

Get the desktop app from the [latest release](https://github.com/stackrats/mast/releases/latest). You need Docker, with Compose v2 (`docker compose`), and a user that can reach it.

- [Linux](#linux)
- [macOS](#macos)
- [Windows](#windows)
- [Command line only](#command-line-only)

After the first start, choose the folders your projects live in and import what Mast finds.

## Linux

Linux is where Mast is developed and tested most. There are builds for x86_64 and ARM.

**Debian and Ubuntu**

```sh
sudo apt install ./Mast_<version>_<architecture>.deb
```

**Fedora**

```sh
sudo dnf install ./Mast-<version>-1.<architecture>.rpm
```

**AppImage**, for everything else

```sh
chmod +x Mast_<version>_<architecture>.AppImage
./Mast_<version>_<architecture>.AppImage
```

**Omarchy**

Use the AppImage, install the [command line](#command-line-only), then add the bar widget. It shows how many projects are running, with a panel to start, stop, restart and open them.

```sh
omarchy plugin add https://github.com/stackrats/omarchy-mast.git --enable
```

## macOS

Download the `.dmg` for Apple Silicon (`aarch64`) or Intel (`x64`), open it, and drag **Mast** to **Applications**.

The build is unsigned, so macOS blocks it the first time:

1. Open Mast. macOS says it can't verify the app.
2. Open **System Settings → Privacy & Security**, scroll to the note about Mast, and choose **Open Anyway**.

macOS remembers this. Mast works with Docker Desktop, OrbStack and colima.

## Windows

Download and run `Mast_<version>_x64-setup.exe`. The installer is unsigned, so SmartScreen warns you the first time. Choose **More info**, then **Run anyway**.

- Use **Docker Desktop** with the WSL2 backend. The `sail` script can't run on Windows, so Mast does the same work with `docker compose`, including for your own `sail …` commands.
- Keep projects in a plain local folder like `C:\dev\myapp`. Folders synced by OneDrive cause trouble, and projects inside WSL2 (`\\wsl$\…`) aren't supported yet.
- Projects created in Mast are set up for Windows. For others, run **Diagnose**. It knows the problems that only happen on Windows and can fix them.

## Command line only

Every release includes `mast` and `mast-daemon`. On Linux and macOS:

```sh
curl -fsSL https://mast.sh/install | sh
```

They go in `~/.local/bin`, without `sudo`. To choose a version or a folder:

```sh
curl -fsSL https://mast.sh/install | sh -s -- --version v0.10.0
curl -fsSL https://mast.sh/install | sh -s -- --dir /usr/local/bin
```

On Windows, in PowerShell:

```powershell
irm https://mast.sh/install.ps1 | iex
```

This installs to `%LOCALAPPDATA%\Programs\Mast\bin` and adds it to your PATH, without administrator rights. To choose a version:

```powershell
& ([scriptblock]::Create((irm https://mast.sh/install.ps1))) -Version v0.10.0
```

There are builds for Linux and macOS on x86_64 and ARM, and for Windows on x86_64. Windows on ARM runs the x86_64 build.

### Keep the versions together

The command line and the app share one engine, so their versions have to match. If the app is installed, the installer picks the same version for you. Versions that differ only in the last number work together. If they don't match, `mast` stops and tells you which one to update.
