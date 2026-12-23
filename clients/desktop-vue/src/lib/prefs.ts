// Purely-visual preferences: persisted in localStorage (not the engine's
// settings store — they never affect behavior outside this window).

export type Theme = "system" | "light" | "dark";

const THEME_KEY = "mast.theme";
const SIDEBAR_KEY = "mast.sidebarWidth";
const LOGS_HEIGHT_KEY = "mast.logsHeight";
const LOGS_WRAP_KEY = "mast.logsWrap";
const LOGS_OPEN_KEY = "mast.logsOpen";
const CAPTURES_SEEN_KEY = "mast.capturesSeen";

// Guarded like `media` below. The engine store reads a preference while its
// state is being built, and the store's unit tests run without a DOM — with no
// storage, every preference falls back to its default rather than throwing.
const local = typeof localStorage === "undefined" ? null : localStorage;

export function loadTheme(): Theme {
  const raw = local?.getItem(THEME_KEY);
  return raw === "light" || raw === "dark" ? raw : "system";
}

export function saveTheme(theme: Theme): void {
  local?.setItem(THEME_KEY, theme);
}

// Guarded so the module loads in non-browser test environments.
const media =
  typeof window === "undefined" ? null : window.matchMedia("(prefers-color-scheme: dark)");
let current: Theme = "system";

function sync(): void {
  const dark = current === "dark" || (current === "system" && (media?.matches ?? false));
  document.documentElement.classList.toggle("dark", dark);
}

/** Apply and remember a theme; "system" follows the OS live. */
export function applyTheme(theme: Theme): void {
  current = theme;
  sync();
}

media?.addEventListener("change", sync);

// Native-notification categories (M8). Defaults: all on — each is gated on
// the window being hidden anyway, so they only fire when Mast is in the tray.
export interface NotificationPrefs {
  /** A project turned unhealthy/failed, or recovered. */
  health: boolean;
  /** Docker connection lost or restored. */
  docker: boolean;
  /** A lifecycle operation failed. */
  operations: boolean;
}

const NOTIFY_KEY = "mast.notifications";

export function loadNotificationPrefs(): NotificationPrefs {
  try {
    const raw = JSON.parse(local?.getItem(NOTIFY_KEY) ?? "{}") as Partial<NotificationPrefs>;
    return {
      health: raw.health ?? true,
      docker: raw.docker ?? true,
      operations: raw.operations ?? true,
    };
  } catch {
    return { health: true, docker: true, operations: true };
  }
}

export function saveNotificationPrefs(prefs: NotificationPrefs): void {
  local?.setItem(NOTIFY_KEY, JSON.stringify(prefs));
}

// Recently started workspaces (dashboard quick-start), newest first.
const RECENT_WS_KEY = "mast.recentWorkspaces";
const RECENT_WS_CAP = 4;

export function loadRecentWorkspaces(): string[] {
  try {
    const raw = JSON.parse(local?.getItem(RECENT_WS_KEY) ?? "[]");
    return Array.isArray(raw) ? raw.filter((id) => typeof id === "string") : [];
  } catch {
    return [];
  }
}

export function recordWorkspaceStart(id: string): void {
  const next = [id, ...loadRecentWorkspaces().filter((known) => known !== id)];
  local?.setItem(RECENT_WS_KEY, JSON.stringify(next.slice(0, RECENT_WS_CAP)));
}

export const SIDEBAR_MIN_WIDTH = 180;
export const SIDEBAR_MAX_WIDTH = 480;
export const SIDEBAR_DEFAULT_WIDTH = 240;

export function loadSidebarWidth(): number {
  const raw = Number(local?.getItem(SIDEBAR_KEY));
  return Number.isFinite(raw) && raw >= SIDEBAR_MIN_WIDTH && raw <= SIDEBAR_MAX_WIDTH
    ? raw
    : SIDEBAR_DEFAULT_WIDTH;
}

export function saveSidebarWidth(width: number): void {
  local?.setItem(SIDEBAR_KEY, String(width));
}

// The details panel on a page's right side, dragged by its edge like the
// sidebar is by its own.
const SIDE_PANEL_KEY = "mast.sidePanelWidth";
export const SIDE_PANEL_MIN_WIDTH = 260;
export const SIDE_PANEL_MAX_WIDTH = 720;
export const SIDE_PANEL_DEFAULT_WIDTH = 320;

export function loadSidePanelWidth(): number {
  const raw = Number(local?.getItem(SIDE_PANEL_KEY));
  return Number.isFinite(raw) && raw >= SIDE_PANEL_MIN_WIDTH && raw <= SIDE_PANEL_MAX_WIDTH
    ? raw
    : SIDE_PANEL_DEFAULT_WIDTH;
}

export function saveSidePanelWidth(width: number): void {
  local?.setItem(SIDE_PANEL_KEY, String(Math.round(width)));
}

// Whether the sidebar is docked open. Open until the user shuts it, and only
// the user shuts it — a window too narrow to dock one floats it instead
// (lib/layout's overlay mode) without touching this, so a tiled window does
// not quietly rewrite what the next full-size one shows.
const SIDEBAR_OPEN_KEY = "mast.sidebarOpen";

export function loadSidebarOpen(): boolean {
  return local?.getItem(SIDEBAR_OPEN_KEY) !== "false";
}

export function saveSidebarOpen(open: boolean): void {
  local?.setItem(SIDEBAR_OPEN_KEY, String(open));
}

// UI scale, as a webview zoom factor. Stored only once the user has chosen
// one: the absence of a value is meaningful, because it lets the default
// follow the session (a tiling compositor starts smaller — see lib/scale).
// Writing a default in on first run would freeze whichever machine happened
// to launch first.
const SCALE_KEY = "mast.uiScale";

// 50%, not the 25% first shipped. WebKit clamps page zoom below half, so the
// slider's lower quarter moved a number that changed nothing on screen —
// which is worse than a shorter range, because it reads as the setting being
// broken rather than as the range ending.
export const SCALE_MIN = 0.5;
export const SCALE_MAX = 2;

export function loadScale(): number | null {
  const raw = Number(local?.getItem(SCALE_KEY));
  return Number.isFinite(raw) && raw >= SCALE_MIN && raw <= SCALE_MAX ? raw : null;
}

export function saveScale(scale: number): void {
  local?.setItem(SCALE_KEY, String(scale));
}

export function clearScale(): void {
  local?.removeItem(SCALE_KEY);
}

// Sidebar rows folded shut, keyed "group:workspaces" / "group:projects" /
// "ws:<id>". Only `true` entries are kept — everything starts open, and a
// removed workspace's stale key costs nothing.
const SIDEBAR_COLLAPSED_KEY = "mast.sidebarCollapsed";

export function loadSidebarCollapsed(): Record<string, boolean> {
  try {
    const raw = JSON.parse(local?.getItem(SIDEBAR_COLLAPSED_KEY) ?? "{}");
    if (raw == null || typeof raw !== "object" || Array.isArray(raw)) return {};
    return Object.fromEntries(
      Object.entries(raw).filter(([, folded]) => folded === true),
    ) as Record<string, boolean>;
  } catch {
    return {};
  }
}

export function saveSidebarCollapsed(collapsed: Record<string, boolean>): void {
  local?.setItem(
    SIDEBAR_COLLAPSED_KEY,
    JSON.stringify(Object.fromEntries(Object.entries(collapsed).filter(([, f]) => f))),
  );
}

// Outline sections folded or unfolded by hand, keyed by section id
// ("services", "config", …). Both values are kept: sections differ in whether
// they start open, so only an explicit choice may override that default.
const OUTLINE_FOLDED_KEY = "mast.outlineFolded";

export function loadOutlineFolded(): Record<string, boolean> {
  try {
    const raw = JSON.parse(local?.getItem(OUTLINE_FOLDED_KEY) ?? "{}");
    if (raw == null || typeof raw !== "object" || Array.isArray(raw)) return {};
    return Object.fromEntries(
      Object.entries(raw).filter(([, folded]) => typeof folded === "boolean"),
    ) as Record<string, boolean>;
  } catch {
    return {};
  }
}

export function saveOutlineFolded(folded: Record<string, boolean>): void {
  local?.setItem(OUTLINE_FOLDED_KEY, JSON.stringify(folded));
}

const WORKSPACE_VIEW_KEY = "mast.workspaceLayout";

/** A workspace drawn as its dependency map, or as the plain start order. */
export type WorkspaceView = "map" | "list";

/** The map unless the list was picked: a workspace is its dependencies. */
export function loadWorkspaceView(): WorkspaceView {
  return local?.getItem(WORKSPACE_VIEW_KEY) === "list" ? "list" : "map";
}

export function saveWorkspaceView(view: WorkspaceView): void {
  local?.setItem(WORKSPACE_VIEW_KEY, view);
}

export const LOGS_MIN_HEIGHT = 96;
export const LOGS_MAX_HEIGHT = 800;

export function loadLogsHeight(): number {
  const raw = Number(local?.getItem(LOGS_HEIGHT_KEY));
  return Number.isFinite(raw) && raw >= LOGS_MIN_HEIGHT && raw <= LOGS_MAX_HEIGHT ? raw : 224;
}

export function saveLogsHeight(height: number): void {
  local?.setItem(LOGS_HEIGHT_KEY, String(height));
}

/** Off by default: compose output is column-aligned, and wrapping it turns a
 * readable table into a wall. The panel scrolls sideways instead. */
export function loadLogsWrap(): boolean {
  return local?.getItem(LOGS_WRAP_KEY) === "true";
}

export function saveLogsWrap(wrap: boolean): void {
  local?.setItem(LOGS_WRAP_KEY, String(wrap));
}

/** Whether the logs panel is showing. Closed until the user opens it, and
 * nothing but the user opens or closes it after that. */
export function loadLogsOpen(): boolean {
  return local?.getItem(LOGS_OPEN_KEY) === "true";
}

export function saveLogsOpen(open: boolean): void {
  local?.setItem(LOGS_OPEN_KEY, String(open));
}

/** Highest log-capture id the user has looked at. Persisted because captures
 * outlive the process: without it, every restart would re-badge captures the
 * user already read. */
export function loadCapturesSeen(): number {
  const raw = Number(local?.getItem(CAPTURES_SEEN_KEY));
  return Number.isFinite(raw) && raw > 0 ? raw : 0;
}

export function saveCapturesSeen(id: number): void {
  local?.setItem(CAPTURES_SEEN_KEY, String(id));
}
