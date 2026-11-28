#!/usr/bin/env bash
#
# fix-appimage-wayland.sh — remove host-coupled Wayland libraries from a built
# AppImage and repack it.
#
# Why this exists
# ---------------
# linuxdeploy-plugin-gtk, which Tauri's AppImage bundler invokes, copies the
# build machine's libwayland-* into the AppDir. AppRun then puts
# <AppDir>/usr/lib ahead of the system libraries.
#
# On any host whose Mesa is not the build machine's, that breaks. Mesa provides
# EGL and links the *system* libwayland-client, while the app has loaded the
# bundled one. Two libwayland instances in one process means wl_proxy objects
# neither side recognises, and eglGetPlatformDisplay fails:
#
#     Could not create default EGL display: EGL_BAD_PARAMETER. Aborting...
#
# The app dies before drawing a window. Reproduced on Arch (Omarchy 4.0.3,
# Hyprland 0.56.2, Mesa 26.2.2) against Mast 0.7.0; removing exactly these four
# files makes it launch and render correctly. libepoxy, libgdk-3 and libgtk-3
# were each tested and are NOT implicated — they stay bundled.
#
# libwayland-client.so.0 is already on the upstream AppImage excludelist that
# linuxdeploy honours, so the GTK plugin is re-adding it after the excludelist
# has been applied. If that is fixed upstream this script turns into a no-op,
# says so, and can be deleted.
#
# The same plugin also writes an AppRun hook that exports GDK_BACKEND=x11,
# putting the app on XWayland under every Wayland desktop. It cites a Tauri
# crash (tauri-apps/tauri#8541): a GSettings schema mismatch on Tauri 1.5 with
# an AppImage built on Ubuntu 20.04, which the X11 backend sidestepped because
# it reads Xsettings rather than GSettings. That does not apply to a 24.04
# build. What XWayland costs on Hyprland is real, though: toggling a window
# between tiled and floating displays the buffer at the wrong size until the
# next real resize. The hook is rewritten to prefer Wayland and fall back to
# X11, and to let a GDK_BACKEND the user has already exported win.
#
# Tauri's CLI now ships its own copy of the plugin (tauri-apps/tauri#16062),
# whose hook carries the line commented out — `# export GDK_BACKEND=x11`. Only
# an active export forces X11, so only that is rewritten; a hook that leaves
# GDK_BACKEND unset already gets GTK's own Wayland-then-X11 choice.
#
# Usage:
#   scripts/fix-appimage-wayland.sh <AppImage> [more...]   strip and repack
#   scripts/fix-appimage-wayland.sh --strip-only <AppDir>  strip in place
#
# --strip-only exists so the removal logic can be tested without appimagetool
# or a real AppImage; see scripts/test-fix-appimage-wayland.sh.
#
set -euo pipefail

# Anything that has to agree with the host's graphics stack. Everything above
# that line — WebKit, GTK, ICU, appindicator — is safe to bundle.
STRIP_LIBS=(
  libwayland-client.so.0
  libwayland-cursor.so.0
  libwayland-egl.so.1
  libwayland-server.so.0
)

# The hook the GTK plugin writes, and the line in it that forces X11: an
# active export, not the same text inside a comment.
GTK_HOOK=apprun-hooks/linuxdeploy-plugin-gtk.sh
GDK_FORCED_X11='^[[:space:]]*export[[:space:]]+GDK_BACKEND=x11([[:space:]]|$)'
GDK_PREFER_WAYLAND='export GDK_BACKEND="${GDK_BACKEND:-wayland,x11}" # rewritten by fix-appimage-wayland.sh: native Wayland where it exists, X11 otherwise, and an exported value wins'

info() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m!!\033[0m  %s\n' "$*"; }
die()  { printf '\033[1;31mxx\033[0m  %s\n' "$*" >&2; exit 1; }

# Removes the listed libraries anywhere under an AppDir. Echoes how many files
# it deleted; the GTK plugin has used both usr/lib and usr/lib/<triplet> over
# time, so this does not assume a location.
strip_appdir() {
  local appdir="$1" lib found removed=0
  [[ -d "$appdir" ]] || { printf '0'; return 1; }
  for lib in "${STRIP_LIBS[@]}"; do
    while IFS= read -r found; do
      [[ -n "$found" ]] || continue
      rm -f "$found"
      printf '    removed %s\n' "${found#"$appdir"/}" >&2
      removed=$((removed + 1))
    done < <(find "$appdir" -type f -name "$lib" 2>/dev/null)
  done
  printf '%s' "$removed"
}

# Rewrites the GTK hook's forced-X11 line, if present. Echoes 1 if it changed
# the file, 0 if there was nothing to change (already rewritten, or no hook).
prefer_wayland() {
  local hook="$1/$GTK_HOOK"
  [[ -f "$hook" ]] || { printf '0'; return 0; }
  if grep -qE "$GDK_FORCED_X11" "$hook"; then
    # Whole-line replacement of the export, via awk rather than sed so the
    # replacement's $ and " need no escaping.
    awk -v from="$GDK_FORCED_X11" -v to="$GDK_PREFER_WAYLAND" \
      '$0 ~ from { print to; next } { print }' "$hook" > "$hook.tmp" \
      && mv "$hook.tmp" "$hook"
    printf '    rewrote %s\n' "$GTK_HOOK" >&2
    printf '1'
  else
    printf '0'
  fi
}

# --------------------------------------------------------------- modes -----
if [[ "${1:-}" == "--strip-only" ]]; then
  [[ -n "${2:-}" ]] || die "usage: $0 --strip-only <AppDir>"
  [[ -d "$2" ]] || die "Not a directory: $2"
  n=$(strip_appdir "$2") || die "strip failed"
  h=$(prefer_wayland "$2")
  info "Removed $n file(s) from $2; hook rewritten: $h"
  exit 0
fi

(( $# )) || die "usage: $0 <AppImage> [more...]  |  $0 --strip-only <AppDir>"

# ---------------------------------------------------------- appimagetool ----
# CI runners have no libfuse2, so AppImages are invoked with
# --appimage-extract-and-run throughout.
find_appimagetool() {
  local candidate arch dest url
  for candidate in \
      "${APPIMAGETOOL:-}" \
      "$(command -v appimagetool 2>/dev/null || true)" \
      "$HOME/.cache/tauri/appimagetool-$(uname -m).AppImage" \
      "$HOME/.cache/tauri/appimagetool.AppImage"; do
    [[ -n "$candidate" && -x "$candidate" ]] && { printf '%s' "$candidate"; return 0; }
  done

  arch=$(uname -m)
  dest="${TMPDIR:-/tmp}/appimagetool-${arch}.AppImage"
  if [[ ! -x "$dest" ]]; then
    info "Downloading appimagetool for $arch" >&2
    for url in \
      "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${arch}.AppImage" \
      "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-${arch}.AppImage"
    do
      curl -fsSL --retry 3 -o "$dest" "$url" && { chmod +x "$dest"; break; }
    done
    [[ -x "$dest" ]] || return 1
  fi
  printf '%s' "$dest"
}

APPIMAGETOOL=$(find_appimagetool) || die "Could not obtain appimagetool.
     Set APPIMAGETOOL=/path/to/appimagetool to use your own."
info "appimagetool: $APPIMAGETOOL"

for IMG in "$@"; do
  [[ -f "$IMG" ]] || die "Not a file: $IMG"
  IMG=$(readlink -f "$IMG")
  info "Processing $(basename "$IMG")"

  WORK=$(mktemp -d)
  trap 'rm -rf "$WORK"' EXIT

  ( cd "$WORK" && "$IMG" --appimage-extract >/dev/null ) || die "Could not extract $IMG"
  AD="$WORK/squashfs-root"
  [[ -d "$AD" ]] || die "No squashfs-root after extracting $IMG"

  removed=$(strip_appdir "$AD")
  rewrote=$(prefer_wayland "$AD")
  if (( removed == 0 && rewrote == 0 )); then
    warn "  none of the target libraries were present — nothing to do."
    warn "  Either upstream fixed this, or the bundle layout changed."
    warn "  Verify before assuming the workaround is still needed."
    rm -rf "$WORK"; trap - EXIT
    continue
  fi

  # The bundle's directories are 0700 (0.9.0's AppImage shipped them that
  # way), and appimagetool's continuous build of 2026-11-06 refuses an
  # AppDir whose directories others cannot read and enter. Open them up as
  # its own hint says; files keep their execute bits.
  chmod -R a+rX "$AD"

  # Repack over the original path so downstream upload globs are unaffected.
  # Its output stays out of the log unless it fails, and then says why.
  info "  repacking"
  if ! ARCH="${ARCH:-$(uname -m)}" "$APPIMAGETOOL" --appimage-extract-and-run \
      "$AD" "$IMG" >"$WORK/appimagetool.log" 2>&1; then
    grep -v '^[[:space:]]*$' "$WORK/appimagetool.log" | tail -n 30 >&2
    die "appimagetool failed to repack $IMG"
  fi
  chmod +x "$IMG"

  # Prove it rather than trusting an exit code.
  VERIFY="$WORK/verify"; mkdir -p "$VERIFY"
  ( cd "$VERIFY" && "$IMG" --appimage-extract >/dev/null ) \
    || die "Repacked AppImage will not extract — it is broken."
  for lib in "${STRIP_LIBS[@]}"; do
    find "$VERIFY/squashfs-root" -type f -name "$lib" | grep -q . \
      && die "$lib survived the repack."
  done
  find "$VERIFY/squashfs-root" -name 'libwebkit2gtk-4.1.so.0' | grep -q . \
    || die "libwebkit2gtk missing from the repacked AppImage — bad repack."
  if [[ -f "$VERIFY/squashfs-root/$GTK_HOOK" ]]; then
    grep -qE "$GDK_FORCED_X11" "$VERIFY/squashfs-root/$GTK_HOOK" \
      && die "the GTK hook still forces GDK_BACKEND=x11 after the repack."
  fi

  info "  verified: $removed removed, hook rewritten: $rewrote, WebKit intact, $(stat -c %s "$IMG") bytes"
  rm -rf "$WORK"; trap - EXIT
done

info "Done."
