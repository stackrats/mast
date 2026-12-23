<script setup lang="ts">
import { computed, ref, watch } from "vue";
import {
  Activity,
  Archive,
  ArrowLeft,
  Bot,
  Box,
  Boxes,
  Brush,
  Camera,
  ChartColumn,
  Check,
  ChevronDown,
  CircleStop,
  Clock,
  Copy,
  Database,
  Ellipsis,
  FileCog,
  Globe,
  Hammer,
  Loader2,
  Lock,
  Moon,
  Mail,
  Plus,
  FolderOpen,
  HardDrive,
  Info,
  ListOrdered,
  GitBranch,
  Pencil,
  Play,
  Puzzle,
  RotateCw,
  ScrollText,
  Search,
  Server,
  Share2,
  SquareCode,
  SquareTerminal,
  Stethoscope,
  Terminal,
  Trash2,
  TriangleAlert,
  Wrench,
  X,
  Zap,
} from "lucide-vue-next";
import { useQRCode } from "@vueuse/integrations/useQRCode";
import {
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuPortal,
  DropdownMenuRoot,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "reka-ui";

import type {
  PhpRuntimeReport,
  ProcessState,
  ProjectCommand,
  ProjectSummary,
  ServiceState,
} from "../bindings";
import { cleanupPlan, hasAgentWork } from "../lib/agents";
import { isHostCommand } from "../lib/localDomains";
import { iconButtonClass, menuContentClass, menuItemClass, menuSeparatorClass } from "../lib/menu";
import { formatBytes, formatCores, rollupByProject, series } from "../lib/usage";
import { nativeLabel, processStatus, statusDot } from "../lib/status";
import { stripAnsi } from "../lib/ansi";
import { formatElapsed, useElapsed } from "../lib/elapsed";
import { envReport, phpRuntime } from "../lib/transport";
import {
  commandDomainKey,
  commandKey,
  processKey,
  shareKey,
  useEngineStore,
} from "../stores/engine";
import Advisories from "./Advisories.vue";
import AgentsCleanupDialog from "./AgentsCleanupDialog.vue";
import CatalogDialog from "./CatalogDialog.vue";
import ContainerRuns from "./ContainerRuns.vue";
import DataSnapshotsDialog from "./DataSnapshotsDialog.vue";
import EnvPanel from "./EnvPanel.vue";
import LocalHttpsDialog from "./LocalHttpsDialog.vue";
import ProjectAgents from "./ProjectAgents.vue";
import AnsiText from "./ui/AnsiText.vue";
import Badge from "./ui/Badge.vue";
import Button from "./ui/Button.vue";
import Checkbox from "./ui/Checkbox.vue";
import FixButton from "./ui/FixButton.vue";
import Sparkline from "./ui/Sparkline.vue";
import Tooltip from "./ui/Tooltip.vue";
import Input from "./ui/Input.vue";
import HostAppControls from "./HostAppControls.vue";
import RecentActivity from "./RecentActivity.vue";
import OutlineRow from "./ui/OutlineRow.vue";
import OutlineSection from "./ui/OutlineSection.vue";
import Modal from "./ui/Modal.vue";
import Select from "./ui/Select.vue";

const { project } = defineProps<{ project: ProjectSummary }>();
const emit = defineEmits<{ diagnose: [] }>();
const store = useEngineStore();

const op = computed(() => store.operations[project.id]);
const processes = computed(() => project.processes ?? []);
const hostOnly = computed(() => project.hostApp && project.composeProjectName == null);
const opRunning = computed(() => op.value != null && op.value.terminal === null);

/** What the header's dot means, for its tooltip. */
const statusText = computed(() => {
  if (opRunning.value) return op.value?.cancelling ? "Cancelling…" : `${op.value?.label ?? ""}…`;
  const word = project.hostApp?.phase ?? project.status;
  return word.charAt(0).toUpperCase() + word.slice(1);
});
const hasRepairs = computed(() =>
  store.failedProjectOperations(project.id).some(([, operation]) => operation.fixes.length > 0),
);

/** Nothing that changes this project may be touched while an operation is in
 * flight. Two reasons, and the second is the sharp one: the store keys one
 * operation per project, so a second dispatch silently supersedes the first
 * in the UI while its docker command keeps running unwatched — and compose
 * itself will not thank you for a `stop` landing mid-`up`. Folded into the
 * same guard as read-only so every control asks the question once. */
const locked = computed(() => store.readOnly || opRunning.value);

/** Tinker execs into the app container, so it needs one to exist. */
const tinkerReady = computed(() => project.status === "running" || project.status === "degraded");

const elapsed = useElapsed(
  computed(() => (opRunning.value ? (op.value?.startedAt ?? null) : null)),
);

/** The operation's most recent word, for the card's one-line progress. A
 * build spends minutes inside a single step; without this the card says
 * "running…" for twenty minutes and the only way to tell a working build
 * from a wedged one is to open the panel. */
const lastLine = computed(() => {
  const lines = op.value?.lines;
  if (!lines) return null;
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = stripAnsi(lines[i].line).trim();
    if (line) return line;
  }
  return null;
});

/** This project's share of the machine, or null when nothing of it is running
 * — which the template shows as a dash rather than a confident zero. */
const usage = computed(() => {
  const sample = store.latestUsage;
  if (!sample || !sample.services.some((s) => s.project === project.id)) return null;
  return rollupByProject(sample, project.id);
});
const hostCores = computed(() => store.latestUsage?.hostCores ?? 0);
/** Scaling a per-project strip to the whole machine flattens it — a typical
 * project sits well under a core, and every bar lands on the minimum height.
 * A quarter-core floor keeps small numbers looking small while leaving the
 * shape readable. */
const SPARKLINE_FLOOR_CORES = 0.25;
const cpuHistory = computed(() =>
  series(store.usage, (sample) =>
    sample.services.filter((s) => s.project === project.id).reduce((sum, s) => sum + s.cpuCores, 0),
  ),
);
const showEnv = ref(false);

const serviceCounts = computed(() => ({
  total: project.services.length,
  running: project.services.filter((s) => s.state === "running").length,
  unhealthy: project.services.filter((s) => s.health === "unhealthy").length,
}));

/** What kind of thing a service is, from what it exposes and what it is
 * called: compose files do not say, and the name is how people tell. */
function serviceIcon(service: ServiceState) {
  const name = service.name.toLowerCase();
  if (service.dbPort != null || /mysql|maria|postgres|pgsql|mongo/.test(name)) return Database;
  if (/redis|valkey|memcache|dragonfly/.test(name)) return Zap;
  if (/mail|smtp/.test(name)) return Mail;
  if (/meili|typesense|elastic|opensearch|search/.test(name)) return Search;
  if (/minio|s3|storage/.test(name)) return HardDrive;
  if (/laravel|app|web|php|nginx|caddy|octane/.test(name)) return Server;
  return Box;
}

const healthWord: Partial<Record<ServiceState["health"], string>> = {
  healthy: "healthy",
  unhealthy: "unhealthy",
  starting: "health check pending",
};

/** The tile's second line: state, health, and what it offers. */
function serviceSummary(service: ServiceState): string {
  const parts: string[] = [service.state ?? "not created"];
  const health = healthWord[service.health];
  if (health && service.state === "running") parts.push(health);
  if (service.dbPort != null) parts.push(`port ${service.dbPort}`);
  if (service.uiUrl) parts.push("web UI");
  if (service.orphaned) parts.push("leftover");
  return parts.join(" · ");
}

function serviceDot(service: ServiceState): string {
  if (service.health === "unhealthy") return "bg-red-500";
  if (service.state === "running")
    return service.health === "starting" ? "bg-amber-400" : "bg-emerald-500";
  if (service.state === "restarting" || service.state === "paused") return "bg-amber-400";
  if (service.state == null) return "bg-slate-300";
  return "bg-slate-400";
}

// --- the inspector: whatever the outline has selected, or the project ---
type Inspected = { kind: "service" | "process" | "command"; name: string };
const inspected = ref<Inspected | null>(null);

/** Select a row for the inspector; selecting it again goes back to the
 * project overview. */
function inspect(kind: Inspected["kind"], name: string) {
  const current = inspected.value;
  inspected.value = current?.kind === kind && current.name === name ? null : { kind, name };
}
function isInspected(kind: Inspected["kind"], name: string): boolean {
  return inspected.value?.kind === kind && inspected.value.name === name;
}

// Each resolves against the live project, so a row that disappears (a
// service dropped from compose, a command deleted) falls back to the overview.
const inspectedService = computed(() =>
  inspected.value?.kind === "service"
    ? (project.services.find((s) => s.name === inspected.value!.name) ?? null)
    : null,
);
const inspectedProcess = computed(() =>
  inspected.value?.kind === "process"
    ? (processes.value.find((p) => p.id === inspected.value!.name) ?? null)
    : null,
);
const inspectedCommand = computed(() =>
  inspected.value?.kind === "command"
    ? (commands.value.find((c) => c.name === inspected.value!.name) ?? null)
    : null,
);
const inspecting = computed(
  () =>
    inspectedService.value != null ||
    inspectedProcess.value != null ||
    inspectedCommand.value != null,
);

/** Arrow keys walk the outline's rows; Escape puts the overview back. */
function onOutlineKeydown(event: KeyboardEvent) {
  if (event.key === "Escape" && inspected.value) {
    inspected.value = null;
    return;
  }
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  const target = event.target as HTMLElement;
  if (!target.matches("[data-outline-row]")) return;
  const rows = [
    ...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>("[data-outline-row]"),
  ];
  const next = rows[rows.indexOf(target) + (event.key === "ArrowDown" ? 1 : -1)];
  if (next) {
    event.preventDefault();
    next.focus();
  }
}

/** One service's share of the machine, or null when it is not running. */
function serviceUsage(name: string) {
  return (
    store.latestUsage?.services.find((s) => s.project === project.id && s.service === name) ?? null
  );
}
function serviceCpuHistory(name: string): number[] {
  return series(
    store.usage,
    (sample) =>
      sample.services.find((s) => s.project === project.id && s.service === name)?.cpuCores ?? 0,
  );
}

/** Per-row Start only while the project is up: on a stopped project every
 * row would offer it, and the header's Start is the one that means it. */
const projectUp = computed(() => project.status === "running" || project.status === "degraded");

function processIcon(id: string) {
  if (/queue|horizon|work/.test(id)) return ListOrdered;
  if (/schedul|cron/.test(id)) return Clock;
  if (/vite|dev/.test(id)) return Zap;
  return Activity;
}

/** The newest lines of an operation, for the inspector's recent output. */
function tail(lines: { line: string; stderr: boolean }[] | undefined, n = 8) {
  return (lines ?? []).slice(-n);
}

const servicesSummary = computed(() => {
  const { total, running, unhealthy } = serviceCounts.value;
  if (total === 0) return "none defined";
  const parts = [running === total ? `${total} running` : `${running} of ${total} running`];
  if (unhealthy) parts.push(`${unhealthy} unhealthy`);
  return parts.join(" · ");
});

const processesSummary = computed(() => {
  const list = processes.value;
  const stopped = list.filter((p) => !processView(p).active).map((p) => p.title);
  const running = list.length - stopped.length;
  const head =
    running === list.length ? `${running} running` : `${running} of ${list.length} running`;
  return stopped.length > 0 && stopped.length <= 2
    ? `${head} · ${stopped.join(", ")} stopped`
    : head;
});

const commandsSummary = computed(() => {
  const list = commands.value;
  if (list.length === 0) return "none yet";
  const running = list.filter((c) => commandRunning(c.name)).map((c) => c.name);
  if (running.length === 0) return `${list.length} saved`;
  const rest = list.length - running.length;
  return `${running.join(", ")} running${rest > 0 ? ` · ${rest} more` : ""}`;
});

const configSummary = computed(() => {
  const parts = [".env", servedDomains.value.length > 0 ? "HTTPS on" : "HTTPS off"];
  if (project.php) {
    parts.push(`PHP ${project.php.current}`);
    if (project.php.node) parts.push(`Node ${project.php.node}`);
  }
  if (!project.hostApp) parts.push(sharing.value ? "sharing" : "share off");
  return parts.join(" · ");
});

const agentsSummary = computed(() => {
  const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
  const parts: string[] = [];
  const sessions = project.agentSessions?.length ?? 0;
  const trees = project.worktrees?.length ?? 0;
  const runs = project.hostRuns?.length ?? 0;
  if (sessions) parts.push(`${plural(sessions, "agent")} working`);
  if (trees) parts.push(plural(trees, "worktree"));
  if (runs)
    parts.push(`${plural(runs, "process")} on this machine`.replace("processs", "processes"));
  return parts.join(" · ");
});

const runningProcesses = computed(
  () => processes.value.filter((p) => processView(p).active).length,
);
const runningCommands = computed(() => commands.value.filter((c) => commandRunning(c.name)).length);

/** The workspaces this project belongs to, linked under its name. */
const homes = computed(() =>
  store.workspaces.filter((ws) => ws.members.some((m) => m.project === project.id)),
);

function lifecycle(
  label: string,
  type: "startProject" | "stopProject" | "restartProject" | "rebuildProject",
) {
  void store.runLifecycle(project.id, label, { type, id: project.id });
}

function serviceVerb(
  service: string,
  label: string,
  type: "startService" | "stopService" | "restartService" | "rebuildService",
) {
  void store.runLifecycle(project.id, `${label} ${service}`, {
    type,
    id: project.id,
    service,
  });
}

// Each daemon has its own slot: its launch remains active while it runs and
// must not keep the project header spinning or lock every lifecycle button.
function processVerb(process: string, title: string, type: "startProcess" | "stopProcess") {
  const key = processKey(project.id, process);
  if (locked.value || (type === "startProcess" && store.hasRunningOp(key))) return;
  void store.runLifecycle(key, `${type === "startProcess" ? "start" : "stop"} ${title}`, {
    type,
    id: project.id,
    process,
  });
}

function processView(process: ProcessState) {
  const operation = store.operations[processKey(project.id, process.id)];
  const status = processStatus(process.running, operation);
  const pending = status === "starting" || status === "stopping";
  return {
    operation,
    status,
    pending,
    active: process.running || operation?.terminal === null,
    dot: pending ? undefined : statusDot[status],
    error: operation?.terminal === "failed" ? operation.error : null,
  };
}

// What agents have going in this project beyond its app container, which
// the row above lists already (ADR-0012).
const agentWork = computed(() => hasAgentWork(project));
const agentCleanupOpen = ref(false);
const agentCleanable = computed(() => cleanupPlan([project], Date.now()).length > 0);

const processHints: Record<string, string> = {
  reverb: "Laravel's WebSocket server (php artisan reverb:start).",
  horizon: "Queue supervisor with a dashboard (php artisan horizon).",
  queue: "Works queued jobs (php artisan queue:work).",
  schedule: "Runs scheduled tasks every minute (php artisan schedule:work).",
};

// --- sail share: the tunnel as a streamed op, URL + QR once expose reports
// it, and the tunnel's own output in view — the debuggability sail lacks ---
const shareOpen = ref(false);
const shareOp = computed(() => store.operations[shareKey(project.id)]);
const sharing = computed(() => shareOp.value != null && shareOp.value.terminal === null);
const shareQr = useQRCode(computed(() => project.shareUrl ?? ""));
const shareCopied = ref(false);

/** The effective SAIL_SHARE_* settings (sail's own defaults filled in), so
 * the dialog says exactly what would be shared BEFORE anything starts. */
const shareSettings = ref<
  { label: string; value: string; key: string; isDefault: boolean }[] | null
>(null);
watch(shareOpen, async (open) => {
  if (!open) return;
  shareSettings.value = null;
  try {
    const report = await envReport(project.id);
    const env = (key: string) => report.entries.find((e) => e.key === key)?.value?.trim() || null;
    // Every knob the sail script reads, with its default — set ones stand
    // out, defaults stay dim, so "what exactly am I sharing" has one answer.
    const row = (label: string, key: string, set: string | null, fallback: string) => ({
      label,
      key,
      value: set ?? fallback,
      isDefault: set == null,
    });
    const serverHost = env("SAIL_SHARE_SERVER_HOST");
    const token = env("SAIL_SHARE_TOKEN");
    shareSettings.value = [
      row(
        "Forwards",
        "APP_PORT",
        env("APP_PORT") && `localhost:${env("APP_PORT")}`,
        "localhost:80",
      ),
      row("Subdomain", "SAIL_SHARE_SUBDOMAIN", env("SAIL_SHARE_SUBDOMAIN"), "(random)"),
      row("Server host", "SAIL_SHARE_SERVER_HOST", serverHost, "laravel-sail.site"),
      row("Server port", "SAIL_SHARE_SERVER_PORT", env("SAIL_SHARE_SERVER_PORT"), "8080"),
      row(
        "Domain",
        "SAIL_SHARE_DOMAIN",
        env("SAIL_SHARE_DOMAIN"),
        serverHost ?? "laravel-sail.site",
      ),
      row("Server", "SAIL_SHARE_SERVER", env("SAIL_SHARE_SERVER"), "(relay default)"),
      row("Auth token", "SAIL_SHARE_TOKEN", token && "•••", "(none)"),
      row(
        "Dashboard",
        "SAIL_SHARE_DASHBOARD",
        env("SAIL_SHARE_DASHBOARD") && `localhost:${env("SAIL_SHARE_DASHBOARD")}`,
        "localhost:4040",
      ),
    ];
  } catch {
    shareSettings.value = null; // no .env yet — the op will say so
  }
});
function startShare() {
  void store.runLifecycle(shareKey(project.id), "share", {
    type: "shareProject",
    id: project.id,
  });
}
function stopShare() {
  void store.cancelLifecycle(shareKey(project.id));
}
// --- local HTTPS: the app's domain and its dev servers', in one dialog
// (LocalHttpsDialog), opened from the HTTPS button or a command's chip ---
const httpsOpen = ref(false);
/** The command whose row the dialog opens on, when a chip opened it. */
const httpsFocus = ref<string | null>(null);
function openHttps(command: string | null = null) {
  httpsFocus.value = command;
  httpsOpen.value = true;
}
const servedDomains = computed(() =>
  [project.localDomain, ...(project.commandDomains ?? []).map((c) => c.domain)].filter(
    (d): d is string => !!d,
  ),
);
function commandDomain(name: string) {
  return project.commandDomains?.find((c) => c.command === name) ?? null;
}

// --- DB connection card: host/port from the resolved model, credentials
// from .env — everything a GUI client asks for, without grepping compose
// files. Fetched on open so it is never stale. ---
/** The database service on show in the inspector, whose connection details
 * are fetched while it stays there. */
const connService = computed(() =>
  inspectedService.value?.dbPort != null ? inspectedService.value : null,
);
/** The service whose data-snapshots dialog is open, or null. */
const snapshotsService = ref<ServiceState | null>(null);
const snapshotsOpen = computed({
  get: () => snapshotsService.value != null,
  set: (value: boolean) => {
    if (!value) snapshotsService.value = null;
  },
});
const connRows = ref<{ label: string; value: string; mask?: boolean }[] | null>(null);
const connUri = ref<string | null>(null);
const connCopied = ref<string | null>(null);
// Keyed on the service and its port, not the object: every project patch
// brings new service objects, and .env should not be re-read for each.
watch(
  () => (connService.value ? `${connService.value.name}:${connService.value.dbPort}` : null),
  async (key) => {
    const service = connService.value;
    if (!key || !service || service.dbPort == null) return;
    connRows.value = null;
    connUri.value = null;
    try {
      const report = await envReport(project.id);
      const env = (key: string) => report.entries.find((e) => e.key === key)?.value?.trim() || null;
      const port = String(service.dbPort);
      const database = env("DB_DATABASE") ?? "laravel";
      const username = env("DB_USERNAME") ?? "sail";
      const password = env("DB_PASSWORD") ?? "password";
      connRows.value = [
        { label: "Host", value: "127.0.0.1" },
        { label: "Port", value: port },
        { label: "Database", value: database },
        { label: "Username", value: username },
        { label: "Password", value: password, mask: true },
      ];
      const scheme = env("DB_CONNECTION") === "pgsql" ? "postgresql" : "mysql";
      connUri.value = `${scheme}://${encodeURIComponent(username)}:${encodeURIComponent(password)}@127.0.0.1:${port}/${database}`;
    } catch {
      connRows.value = [];
    }
  },
  { immediate: true },
);
async function copyConn(label: string, value: string) {
  await navigator.clipboard.writeText(value);
  connCopied.value = label;
  setTimeout(() => (connCopied.value = null), 1500);
}

async function copyShareUrl() {
  if (!project.shareUrl) return;
  await navigator.clipboard.writeText(project.shareUrl);
  shareCopied.value = true;
  setTimeout(() => (shareCopied.value = false), 1500);
}

// --- PHP version switch: context + image tag + no-cache rebuild + recreate
// as ONE operation (the four steps laravel/sail#442 victims half-do) ---
const phpChoices = computed(() =>
  (project.php?.available ?? []).filter((s) => s !== project.php?.current),
);
const pendingPhp = ref<string | null>(null);
const phpConfirmOpen = computed({
  get: () => pendingPhp.value != null,
  set: (value: boolean) => {
    if (!value) pendingPhp.value = null;
  },
});
function switchPhp() {
  const php = project.php;
  const series = pendingPhp.value;
  if (!php || !series) return;
  pendingPhp.value = null;
  void store.runLifecycle(project.id, `switch to PHP ${series}`, {
    type: "setPhpVersion",
    id: project.id,
    service: php.service,
    series,
  });
}

/** Why a runtime picker is unavailable right now — the fallback chip's
 * tooltip must state the real reason, not a guess. */
function runtimeLockReason(choices: number, noneMessage: string): string {
  if (store.readOnly) return "Read-only — the controlling Mast window can switch versions.";
  if (opRunning.value) return "Unavailable while an operation is running on this project.";
  if (choices === 0) return noneMessage;
  return noneMessage;
}

// --- Node switch: same verified rebuild as PHP, pinning build.args ---
const nodeChoices = computed(() =>
  (project.php?.nodeAvailable ?? []).filter((m) => m !== project.php?.node),
);
const pendingNode = ref<string | null>(null);
const nodeConfirmOpen = computed({
  get: () => pendingNode.value != null,
  set: (value: boolean) => {
    if (!value) pendingNode.value = null;
  },
});
function switchNode() {
  const php = project.php;
  const major = pendingNode.value;
  if (!php || !major) return;
  pendingNode.value = null;
  void store.runLifecycle(project.id, `switch to Node ${major}`, {
    type: "setNodeVersion",
    id: project.id,
    service: php.service,
    major,
  });
}

// --- user-defined commands, shown as chips like services/processes ---
const commands = computed(() => project.commands ?? []);
const commandDialogOpen = ref(false);
/** The name of the command being edited, or null when adding a new one. Held
 * as the ORIGINAL name, since the form may be renaming it. */
const editingCommand = ref<string | null>(null);
const catalogOpen = ref(false);
const newName = ref("");
const newCommand = ref("");
const newAuto = ref(false);
const newCwd = ref("");
/** "no dependency" needs a real value: a Select treats the empty string as
 * "nothing selected" and renders its placeholder, so the default option was
 * invisible and the field looked broken. Mapped back to null on save. */
const WITH_PROJECT = "with-project";

const newAfter = ref(WITH_PROJECT);
const newReadyWhen = ref("");
const newAutoRestart = ref(false);
const newRestartGlobs = ref("");

function openCommandDialog(cmd?: ProjectCommand) {
  editingCommand.value = cmd?.name ?? null;
  newName.value = cmd?.name ?? "";
  newCommand.value = cmd?.command ?? "";
  newAuto.value = cmd?.autoStart ?? false;
  newCwd.value = cmd?.cwd ?? "";
  newAfter.value = cmd?.after ?? WITH_PROJECT;
  newReadyWhen.value = cmd?.readyWhen ?? "";
  newAutoRestart.value = cmd?.autoRestart ?? false;
  newRestartGlobs.value = (cmd?.restartWhenChanged ?? []).join(" ");
  commandDialogOpen.value = true;
}

// --- the committed manifest (mast.yml): shared commands ride the repo ---
const hasManifestCommands = computed(() => commands.value.some((c) => c.fromManifest));
const exportOpen = ref(false);
async function exportManifest() {
  await store.run({ type: "exportProjectManifest", id: project.id });
  if (!store.error) exportOpen.value = false;
}

/** Waiting on a command that never starts is the one way to configure this
 * that fails silently: the chip just stays grey. Say so in the dialog, where
 * the mistake is still cheap to undo. */
const afterNotAuto = computed(() => {
  const after = newAfter.value === WITH_PROJECT ? "" : newAfter.value.trim();
  if (!after || !newAuto.value) return false;
  return commands.value.some((c) => c.name === after && !c.autoStart);
});

/** Commands this one could wait for — itself excluded (a command that waits
 * for itself never starts), and only those that auto-start, since nothing
 * else will ever be running to wait on. */
const waitableCommands = computed(() =>
  commands.value.filter((c) => c.name !== editingCommand.value),
);

const afterOptions = computed(() => [
  { value: WITH_PROJECT, label: "start with the project" },
  ...waitableCommands.value.map((c) => ({ value: c.name, label: `after ${c.name}` })),
]);

/** Why the form cannot be submitted yet, or null when it can. Names are the
 * identity Mast runs and streams output under, so a collision would silently
 * merge two commands into one. */
const commandFormError = computed<string | null>(() => {
  const name = newName.value.trim();
  if (!name || !newCommand.value.trim()) return null; // nothing typed yet
  const clash = commands.value.some((c) => c.name === name && c.name !== editingCommand.value);
  return clash ? `A command named "${name}" already exists.` : null;
});

function commandOp(name: string) {
  return store.operations[commandKey(project.id, name)];
}
/** Running from this window, or by the engine for someone else — the CLI,
 * the bar, an agent (ADR-0013). */
function commandRunning(name: string): boolean {
  const view = commandOp(name);
  return (view != null && view.terminal === null) || commandElsewhere(name);
}
function commandElsewhere(name: string): boolean {
  return store.commandRunningElsewhere(project.id, name);
}
function commandPending(name: string): boolean {
  if (store.stoppingCommands[commandKey(project.id, name)]) return true;
  const view = commandOp(name);
  return !!view && (!!view.cancelling || !!view.restarting || (!view.terminal && view.id < 0));
}
function commandDot(name: string): string | undefined {
  if (commandPending(name)) return undefined;
  if (commandRunning(name)) return "bg-emerald-500";
  return commandOp(name)?.terminal === "failed" ? "bg-red-500" : "bg-slate-300 dark:bg-slate-600";
}
function runCommand(cmd: ProjectCommand) {
  if (locked.value || commandRunning(cmd.name) || commandPending(cmd.name)) return;
  void store.runLifecycle(commandKey(project.id, cmd.name), cmd.name, {
    type: "runProjectCommand",
    id: project.id,
    name: cmd.name,
  });
}
function stopCommand(cmd: ProjectCommand) {
  void store.stopCommand(project.id, cmd.name);
}
function restartCommand(cmd: ProjectCommand) {
  void store.restartCommand(project.id, cmd.name);
}
async function saveCommands(list: ProjectCommand[]) {
  await store.run({ type: "setProjectCommands", id: project.id, commands: list });
}
async function saveCommandForm() {
  const name = newName.value.trim();
  const command = newCommand.value.trim();
  if (!name || !command || commandFormError.value) return;
  const edited: ProjectCommand = {
    name,
    command,
    autoStart: newAuto.value,
    cwd: newCwd.value.trim() || null,
    after: (newAuto.value && newAfter.value !== WITH_PROJECT && newAfter.value) || null,
    readyWhen: newReadyWhen.value.trim() || null,
    autoRestart: newAutoRestart.value,
    restartWhenChanged: newRestartGlobs.value.trim().split(/\s+/).filter(Boolean),
    fromManifest: false,
  };
  const original = editingCommand.value;
  const claim = original === null ? null : commandDomain(original);
  // Edited in place rather than removed and appended: the chip row is in list
  // order, and a command should not jump to the end because its cwd changed.
  await saveCommands(
    original === null
      ? [...commands.value, edited]
      : commands.value.map((c) => (c.name === original ? edited : c)),
  );
  if (store.error) return;
  commandDialogOpen.value = false;
  // A domain is claimed by command name. Renamed, the old name's claim is
  // stranded — claiming its domain for the new name moves it, pin and all.
  if (claim && name !== original && isHostCommand(edited)) {
    void store.runLifecycle(commandDomainKey(project.id, name), `Move https://${claim.domain}`, {
      type: "setCommandDomain",
      id: project.id,
      command: name,
      domain: claim.domain,
      port: claim.pinned ? claim.port : null,
    });
  }
}

// --- PHP runtime viewer: php -m and the classic ini limits from the LIVE
// container, because what the runtime loaded beats what any file promises ---
const extOpen = ref(false);
const phpRt = ref<PhpRuntimeReport | null>(null);
const extError = ref<string | null>(null);
watch(extOpen, async (open) => {
  if (!open) return;
  phpRt.value = null;
  extError.value = null;
  try {
    phpRt.value = await phpRuntime(project.id);
  } catch (e) {
    extError.value = String(e);
  }
});
function editRuntimeFile(file: string) {
  void store.run({ type: "openProjectFile", id: project.id, file });
}

// --- Extensions Sail can install for us (build.args.PHP_EXTENSIONS). Only
// the ones WE pin are editable here; the runtime's base set is not ours to
// remove, which is why this list starts from `managed` and not `extensions`.
const managedExts = ref<string[]>([]);
const newExt = ref("");
const extAddError = ref<string | null>(null);
// The same alphabet the engine enforces. Checked here too so a typo is a
// message under the field rather than a failed operation.
const EXT_NAME = /^[a-z0-9][a-z0-9.+-]*$/;
watch(phpRt, (report) => {
  managedExts.value = [...(report?.managed ?? [])];
  newExt.value = "";
  extAddError.value = null;
});
const extsDirty = computed(
  () => managedExts.value.join(" ") !== (phpRt.value?.managed ?? []).join(" "),
);
function addExt() {
  const name = newExt.value.trim().toLowerCase();
  if (!name) return;
  if (!EXT_NAME.test(name)) {
    extAddError.value = `"${name}" is not a package name — lowercase letters, digits, . + - only`;
    return;
  }
  if (managedExts.value.includes(name)) {
    extAddError.value = `${name} is already in the list`;
    return;
  }
  managedExts.value.push(name);
  newExt.value = "";
  extAddError.value = null;
}
function removeExt(name: string) {
  managedExts.value = managedExts.value.filter((e) => e !== name);
  extAddError.value = null;
}
async function applyExtensions() {
  if (!project.php) return;
  extOpen.value = false;
  await store.run({
    type: "setPhpExtensions",
    id: project.id,
    service: project.php.service,
    extensions: [...managedExts.value],
  });
}
</script>

<template>
  <!-- A workbench: the project's outline on the left, whatever is selected in
       it on the right (the project itself when nothing is), and its output in
       the logs panel underneath. Each side scrolls on its own; in a narrow
       window they stack, and a selection takes the whole width. -->
  <div class="@container flex min-h-0 flex-1 flex-col">
    <header
      class="flex flex-wrap items-start justify-between gap-x-4 gap-y-2 border-b border-slate-200 px-5 pt-4 pb-3 dark:border-slate-800"
    >
      <!-- Wraps. With `flex-wrap` and a minimum basis the title column claims
           the whole first row when it cannot share one with the buttons. -->
      <div class="min-w-0 flex-1 basis-80">
        <!-- nowrap + truncating title: late-arriving badges (git info lands
             after the first reconcile) may shorten the name but never re-wrap
             the header, so nothing below jumps. -->
        <div class="flex items-center gap-2 overflow-hidden">
          <!-- A dot, not a chip: the header has little room. Mid-operation the
               stored status describes where the project is coming from
               ("stopped" all through a rebuild), so the dot spins and the
               tooltip says what is happening instead. -->
          <Tooltip :text="statusText">
            <span
              class="flex w-3 shrink-0 items-center justify-center"
              role="img"
              :aria-label="statusText"
            >
              <Loader2
                v-if="opRunning || project.status === 'starting'"
                class="h-3 w-3 animate-spin text-amber-500"
              />
              <Moon
                v-else-if="project.hostApp?.phase === 'sleeping'"
                class="h-3 w-3 text-sky-500"
              />
              <span v-else class="h-2 w-2 rounded-full" :class="statusDot[project.status]" />
            </span>
          </Tooltip>
          <h1 class="truncate text-lg font-bold tracking-tight text-slate-900 dark:text-slate-100">
            {{ project.name }}
          </h1>
          <Badge
            v-if="nativeLabel(project.framework)"
            variant="outline"
            class="shrink-0 normal-case"
          >
            {{ nativeLabel(project.framework) }}
          </Badge>
          <Tooltip
            v-if="project.isSail"
            text="Runs through Laravel Sail (vendor/bin/sail) — exactly what your terminal would do."
          >
            <Badge variant="outline" class="shrink-0">Sail</Badge>
          </Tooltip>
          <Tooltip
            v-if="project.gitBranch"
            :text="project.gitDirty ? 'Uncommitted changes' : 'Working tree clean'"
          >
            <!-- The one chip allowed to shrink: long branch names ellipsize
                 instead of being clipped by the row's overflow-hidden. -->
            <Badge variant="outline" class="min-w-0 normal-case">
              <GitBranch class="h-3 w-3 shrink-0" />
              <span class="truncate">{{ project.gitBranch }}</span>
              <span
                v-if="project.gitDirty"
                class="h-1.5 w-1.5 shrink-0 rounded-full bg-amber-500"
              />
            </Badge>
          </Tooltip>
        </div>
        <!-- Where it answers, then where it lives. The path is clipped at the
             start: its tail names the project, and the head is the part
             everyone's paths share. `dir="rtl"` puts the ellipsis there,
             `text-left` keeps the text where a path belongs, and `bdi` stops
             the punctuation being reordered. -->
        <div class="mt-1 flex min-w-0 items-center gap-1.5 text-xs text-slate-400">
          <Tooltip v-if="project.appUrl" :text="`Open ${project.appUrl} in your browser.`">
            <button
              type="button"
              class="flex shrink-0 items-center gap-1 rounded font-medium text-slate-700 hover:underline focus-visible:outline-2 focus-visible:outline-slate-400 dark:text-slate-200"
              @click="store.run({ type: 'openInBrowser', id: project.id })"
            >
              <Lock
                v-if="project.appUrl.startsWith('https:')"
                class="h-3 w-3 text-emerald-600 dark:text-emerald-400"
              />
              <Globe v-else class="h-3 w-3" />
              {{ project.appUrl }}
            </button>
          </Tooltip>
          <span v-if="project.appUrl" aria-hidden="true">·</span>
          <!-- The workspaces it starts with, one click back to each. -->
          <template v-for="ws in homes" :key="ws.id">
            <button
              type="button"
              class="flex shrink-0 items-center gap-1 rounded hover:text-slate-700 focus-visible:outline-2 focus-visible:outline-slate-400 dark:hover:text-slate-200"
              @click="store.selection = { kind: 'workspace', id: ws.id }"
            >
              <Boxes class="h-3 w-3" /> {{ ws.name }}
            </button>
            <span aria-hidden="true">·</span>
          </template>
          <p class="min-w-0 truncate text-left font-mono" dir="rtl" :title="project.path">
            <bdi>{{ project.path }}</bdi>
          </p>
        </div>
        <!-- Everything to open, in one row under where it lives, so it can
             all be seen at once: icons, each named by its tooltip. Opening
             never changes the project, so these stay usable read-only and
             mid-operation. -->
        <div
          class="mt-2 -ml-1.5 flex flex-wrap items-center gap-x-3"
          role="toolbar"
          aria-label="Open"
        >
          <div class="flex items-center">
            <Tooltip v-if="project.appUrl" :text="`Open ${project.appUrl} in your browser.`">
              <Button
                variant="ghost"
                size="icon"
                aria-label="Open app"
                @click="store.run({ type: 'openInBrowser', id: project.id })"
              >
                <Globe
                  class="h-3.5 w-3.5"
                  :class="projectUp ? 'text-emerald-600 dark:text-emerald-400' : ''"
                />
              </Button>
            </Tooltip>
            <Tooltip text="Open the project in your editor (configure in Settings).">
              <Button
                variant="ghost"
                size="icon"
                aria-label="Open in editor"
                @click="store.run({ type: 'openInEditor', id: project.id })"
              >
                <Pencil class="h-3.5 w-3.5" />
              </Button>
            </Tooltip>
            <Tooltip text="Open a terminal at the project root.">
              <Button
                variant="ghost"
                size="icon"
                aria-label="Open a terminal"
                @click="store.run({ type: 'openTerminal', id: project.id })"
              >
                <SquareTerminal class="h-3.5 w-3.5" />
              </Button>
            </Tooltip>
            <!-- The REPL one click away, nothing needed on the host. Only for
                 projects with an app container to exec into. -->
            <Tooltip
              v-if="project.isSail"
              :text="
                tinkerReady
                  ? 'Open a terminal running artisan tinker in the app container.'
                  : 'artisan tinker needs the app container — start the project first.'
              "
            >
              <Button
                variant="ghost"
                size="icon"
                aria-label="Open tinker"
                :disabled="!tinkerReady"
                @click="store.run({ type: 'openTinker', id: project.id })"
              >
                <SquareCode class="h-3.5 w-3.5" />
              </Button>
            </Tooltip>
            <Tooltip text="Reveal the project in your file manager.">
              <Button
                variant="ghost"
                size="icon"
                aria-label="Show in file manager"
                @click="store.run({ type: 'revealInFileManager', id: project.id })"
              >
                <FolderOpen class="h-3.5 w-3.5" />
              </Button>
            </Tooltip>
          </div>
          <div class="flex items-center">
            <Tooltip
              text="Environment: .env with validation, secret masking and the .env.example diff."
            >
              <Button variant="ghost" size="icon" aria-label="Environment" @click="showEnv = true">
                <FileCog class="h-3.5 w-3.5" />
              </Button>
            </Tooltip>
            <Tooltip
              :text="
                servedDomains.length > 0
                  ? `HTTPS & domains: ${servedDomains.map((d) => `https://${d}`).join(', ')}`
                  : 'HTTPS & domains: serve the app at a trusted https://….test address.'
              "
            >
              <Button
                variant="ghost"
                size="icon"
                class="relative"
                aria-label="HTTPS and domains"
                @click="openHttps()"
              >
                <Lock class="h-3.5 w-3.5" />
                <span
                  v-if="servedDomains.length > 0"
                  class="absolute top-1 right-1 h-1.5 w-1.5 rounded-full bg-emerald-500"
                />
              </Button>
            </Tooltip>
            <Tooltip
              v-if="!project.hostApp"
              :text="
                sharing
                  ? `Shared at ${project.shareUrl ?? '…'}`
                  : 'Share: publish the running app at a temporary public URL.'
              "
            >
              <Button
                variant="ghost"
                size="icon"
                class="relative"
                aria-label="Share"
                @click="shareOpen = true"
              >
                <Share2 class="h-3.5 w-3.5" />
                <span
                  v-if="sharing"
                  class="absolute top-1 right-1 h-1.5 w-1.5 rounded-full bg-emerald-500"
                />
              </Button>
            </Tooltip>
            <Tooltip
              v-if="!project.hostApp"
              text="App log: storage/logs/laravel.log, in the panel below."
            >
              <Button variant="ghost" size="icon" aria-label="App log" @click="store.showAppLog()">
                <ScrollText class="h-3.5 w-3.5" />
              </Button>
            </Tooltip>
            <Tooltip text="Usage: CPU and memory by service, in the panel below.">
              <Button
                variant="ghost"
                size="icon"
                aria-label="Usage breakdown"
                @click="store.showResources()"
              >
                <ChartColumn class="h-3.5 w-3.5" />
              </Button>
            </Tooltip>
          </div>
          <div class="flex items-center">
            <Tooltip
              :text="
                hasRepairs
                  ? 'A one-click fix for the last failure is waiting in Diagnose.'
                  : 'Run the diagnostic checks scoped to this project.'
              "
            >
              <Button
                variant="ghost"
                size="icon"
                class="relative"
                aria-label="Diagnose"
                @click="emit('diagnose')"
              >
                <Stethoscope class="h-3.5 w-3.5" />
                <span
                  v-if="hasRepairs"
                  class="absolute top-1 right-1 h-1.5 w-1.5 rounded-full bg-amber-500"
                />
              </Button>
            </Tooltip>
          </div>
        </div>
      </div>

      <div class="flex shrink-0 flex-wrap items-center gap-1.5">
        <template v-if="opRunning">
          <Button
            variant="destructive"
            size="sm"
            :disabled="op?.cancelling"
            @click="store.cancelLifecycle(project.id)"
          >
            <X class="h-3.5 w-3.5" /> {{ op?.cancelling ? "Cancelling…" : "Cancel" }}
          </Button>
        </template>
        <template v-else-if="!store.readOnly">
          <!-- Icons, like the workspace header: the name needs the room.
               The tooltip says what each one does. -->
          <Tooltip
            v-if="project.status === 'stopped' || project.status === 'failed'"
            :text="
              project.resolutionError
                ? 'Fix the problem above before starting.'
                : project.hostApp?.phase === 'sleeping'
                  ? 'Wake'
                  : 'Start'
            "
          >
            <Button
              variant="outline"
              size="icon"
              :aria-label="project.hostApp?.phase === 'sleeping' ? 'Wake' : 'Start'"
              :disabled="project.resolutionError != null"
              @click="lifecycle('start', 'startProject')"
            >
              <Play class="h-3.5 w-3.5" />
            </Button>
          </Tooltip>
          <template
            v-if="
              project.status !== 'stopped' ||
              project.hostApp?.port ||
              (project.hostApp && project.services.some((s) => s.state === 'running'))
            "
          >
            <Tooltip text="Restart">
              <Button
                variant="outline"
                size="icon"
                aria-label="Restart"
                @click="lifecycle('restart', 'restartProject')"
              >
                <RotateCw class="h-3.5 w-3.5" />
              </Button>
            </Tooltip>
            <Tooltip text="Stop">
              <Button
                variant="outline"
                size="icon"
                aria-label="Stop"
                @click="lifecycle('stop', 'stopProject')"
              >
                <CircleStop class="h-3.5 w-3.5 text-red-600 dark:text-red-400" />
              </Button>
            </Tooltip>
          </template>
        </template>
        <!-- The rarer verbs, each with what it really does: a rebuild can
             run for half an hour, and removing never touches the files. -->
        <DropdownMenuRoot v-if="!store.readOnly">
          <DropdownMenuTrigger as-child>
            <Button variant="ghost" size="icon" aria-label="More actions">
              <Ellipsis class="h-4 w-4" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuPortal>
            <DropdownMenuContent :class="menuContentClass" :side-offset="4" align="end">
              <DropdownMenuItem
                v-if="!project.hostApp"
                :class="menuItemClass"
                class="items-start"
                :disabled="opRunning || project.resolutionError != null"
                @select="lifecycle('rebuild', 'rebuildProject')"
              >
                <Hammer class="mt-0.5 h-3.5 w-3.5 shrink-0 text-slate-400" />
                <span class="max-w-64">
                  Rebuild
                  <span class="block text-[11px] text-slate-400">
                    Rebuild images, pull newer ones and recreate every container, for when the
                    compose config changed underneath the project (e.g. after a git pull). A cold
                    build can take half an hour; the logs panel shows what it is doing.
                  </span>
                </span>
              </DropdownMenuItem>
              <DropdownMenuSeparator v-if="!project.hostApp" :class="menuSeparatorClass" />
              <DropdownMenuItem
                :class="menuItemClass"
                class="items-start"
                :disabled="opRunning"
                @select="store.run({ type: 'removeProject', id: project.id })"
              >
                <Trash2 class="mt-0.5 h-3.5 w-3.5 shrink-0 text-slate-400" />
                <span class="max-w-64">
                  Remove from Mast
                  <span class="block text-[11px] text-slate-400">
                    Mast stops tracking it. The files stay untouched.
                  </span>
                </span>
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenuPortal>
        </DropdownMenuRoot>
      </div>
    </header>

    <div class="flex min-h-0 flex-1 flex-col overflow-y-auto @3xl:flex-row @3xl:overflow-hidden">
      <!-- The outline. Hidden in a narrow window while something is open in
           the inspector, which then has the width to itself. -->
      <div
        class="@container/outline min-w-0 space-y-3 px-5 py-3 @3xl:flex-1 @3xl:overflow-y-auto"
        :class="inspecting ? 'hidden @3xl:block' : ''"
        @keydown="onOutlineKeydown"
      >
        <!-- What needs you, first: the operation in hand, what could not be
             resolved, and anything a click can fix. Each line is there only
             while it is true. -->
        <div
          v-if="op && (opRunning || op.terminal === 'failed' || op.terminal === 'cancelled')"
          class="rounded-lg px-3 py-2 text-xs"
          :class="
            op.terminal === 'failed'
              ? 'bg-red-50 text-red-800 dark:bg-red-950/40 dark:text-red-200'
              : 'bg-amber-50 text-amber-800 dark:bg-amber-950/40 dark:text-amber-200'
          "
        >
          <p class="flex items-start gap-2">
            <Loader2 v-if="opRunning" class="mt-0.5 h-3.5 w-3.5 shrink-0 animate-spin" />
            <TriangleAlert v-else class="mt-0.5 h-3.5 w-3.5 shrink-0" />
            <span class="min-w-0">
              <span class="font-medium">{{ op.label }}</span>
              <template v-if="opRunning">
                {{ op.cancelling ? "cancelling…" : "running…" }} {{ formatElapsed(elapsed) }}
              </template>
              <template v-else-if="op.terminal === 'cancelled'"> cancelled</template>
              <template v-else> failed: {{ op.error }}</template>
            </span>
          </p>
          <!-- One line, truncated: enough to tell a build that is working from
               one that has stopped. The whole of it is in the logs panel. -->
          <button
            v-if="opRunning && lastLine"
            type="button"
            class="mt-1 block w-full truncate pl-5.5 text-left font-mono text-[11px] opacity-70 hover:opacity-100"
            :title="lastLine"
            @click="store.showOutput()"
          >
            {{ lastLine }}
          </button>
          <!-- A failure is only actionable if you can see what was run. Matched
               fixes live in Diagnose, the one home for every repair. -->
          <div
            v-if="op.terminal === 'failed'"
            class="mt-1.5 flex flex-wrap items-center gap-1 pl-4"
          >
            <Button
              v-if="op.fixes.length > 0"
              variant="outline"
              size="sm"
              @click="emit('diagnose')"
            >
              <Wrench class="h-3.5 w-3.5 text-amber-500" />
              Fix available — open Diagnose
            </Button>
            <Button
              v-if="op.id >= 0"
              variant="ghost"
              size="sm"
              @click="store.showOperationCommand(op.id)"
            >
              <ScrollText class="h-3.5 w-3.5" />
              Show the command that failed
            </Button>
          </div>
        </div>

        <p
          v-if="project.resolutionError"
          class="flex items-start gap-2 rounded-lg bg-amber-50 px-3 py-2 text-xs text-amber-800 dark:bg-amber-950/40 dark:text-amber-200"
        >
          <TriangleAlert class="mt-0.5 h-3.5 w-3.5 shrink-0" />
          {{ project.resolutionError }}
        </p>
        <p
          v-for="warning in project.warnings"
          :key="warning"
          class="flex items-start gap-2 rounded-lg bg-amber-50 px-3 py-2 text-xs text-amber-800 dark:bg-amber-950/40 dark:text-amber-200"
        >
          <TriangleAlert class="mt-0.5 h-3.5 w-3.5 shrink-0" />
          {{ warning }}
        </p>
        <Advisories :project="project" />

        <!-- The containers this project is made of. A row opens a service in
             the inspector: connection details, logs, shell, lifecycle. -->
        <OutlineSection
          v-if="!hostOnly"
          id="services"
          title="Services"
          :summary="servicesSummary"
          hint="The containers this project is made of, coloured by live state: green running, amber starting, red unhealthy. Select one for its connection details, logs, a shell and its start/stop/restart."
        >
          <template #actions>
            <span class="hidden pr-6 text-[11px] text-slate-400 @xl/outline:block">
              port · cpu · memory
            </span>
          </template>
          <OutlineRow
            v-for="service in project.services"
            :key="service.name"
            :name="service.name"
            :sub="serviceSummary(service)"
            :selected="isInspected('service', service.name)"
            @select="inspect('service', service.name)"
          >
            <template #icon><component :is="serviceIcon(service)" class="h-3.5 w-3.5" /></template>
            <template #badges>
              <TriangleAlert v-if="service.orphaned" class="h-3 w-3 shrink-0 text-amber-500" />
            </template>
            <template #meta>
              <span
                class="hidden shrink-0 items-center gap-3 font-mono text-[11px] text-slate-500 tabular-nums @xl/outline:flex dark:text-slate-400"
              >
                <span class="w-12 text-right">{{
                  service.dbPort != null ? `:${service.dbPort}` : ""
                }}</span>
                <span class="w-10 text-right">{{
                  serviceUsage(service.name)
                    ? formatCores(serviceUsage(service.name)!.cpuCores)
                    : ""
                }}</span>
                <span class="w-16 text-right">{{
                  serviceUsage(service.name)
                    ? formatBytes(serviceUsage(service.name)!.memoryBytes)
                    : ""
                }}</span>
              </span>
            </template>
            <template v-if="projectUp && service.state !== 'running' && !service.orphaned" #actions>
              <Button
                variant="outline"
                size="sm"
                :disabled="locked"
                @click="serviceVerb(service.name, 'start', 'startService')"
              >
                <Play class="h-3 w-3" /> Start
              </Button>
            </template>
            <template #status>
              <span class="h-2 w-2 rounded-full" :class="serviceDot(service)" />
            </template>
          </OutlineRow>
          <Tooltip
            text="Add or remove a service (Redis, Mailpit, a database, …), or change an installed one's version — each as a previewed compose edit."
          >
            <button
              type="button"
              class="mt-0.5 flex w-full items-center gap-3 rounded-lg px-2.5 py-1.5 text-left text-xs text-slate-500 hover:bg-slate-100/60 hover:text-slate-800 focus-visible:outline-2 focus-visible:outline-slate-400 disabled:opacity-50 dark:text-slate-400 dark:hover:bg-slate-800/50 dark:hover:text-slate-200"
              :disabled="locked"
              @click="catalogOpen = true"
            >
              <span class="flex h-7 w-7 items-center justify-center"
                ><Plus class="h-3.5 w-3.5"
              /></span>
              Add service
            </button>
          </Tooltip>
        </OutlineSection>

        <OutlineSection
          v-if="nativeLabel(project.framework)"
          id="host-app"
          title="Host application"
          :summary="
            project.hostApp
              ? [project.hostApp.phase, project.hostApp.port ? `:${project.hostApp.port}` : '']
                  .filter(Boolean)
                  .join(' · ')
              : 'runs in Compose'
          "
        >
          <HostAppControls :project="project" :locked="locked" class="px-2.5" />
        </OutlineSection>

        <!-- Laravel daemons (Reverb/Horizon/…) in the app container, or the
             host app's workers. -->
        <OutlineSection
          v-if="processes.length > 0"
          id="processes"
          title="Processes"
          :summary="processesSummary"
          :hint="
            project.hostApp
              ? 'Workers and Vite on this machine. They restart with the server after code changes and pause when it sleeps.'
              : 'Laravel daemons inside the app container. Green means running, amber starting or stopping, red that the last attempt failed. Processes started here restart when application code changes.'
          "
        >
          <OutlineRow
            v-for="proc in processes"
            :key="proc.id"
            :name="proc.title"
            :selected="isInspected('process', proc.id)"
            @select="inspect('process', proc.id)"
          >
            <template #icon><component :is="processIcon(proc.id)" class="h-3.5 w-3.5" /></template>
            <template #badges>
              <span
                v-if="(proc.instances ?? 0) > 1"
                class="text-[10px] font-medium text-amber-600 dark:text-amber-400"
              >
                ×{{ proc.instances }}
              </span>
            </template>
            <template #sub>
              <span v-if="processView(proc).error" class="text-red-600 dark:text-red-400">
                {{ processView(proc).error }}
              </span>
              <template v-else>
                {{ processView(proc).status
                }}<template v-if="!project.hostApp && processHints[proc.id]">
                  · {{ processHints[proc.id] }}</template
                >
              </template>
            </template>
            <template
              v-if="processView(proc).pending || (!processView(proc).active && projectUp)"
              #actions
            >
              <Loader2
                v-if="processView(proc).pending"
                class="h-3.5 w-3.5 animate-spin text-amber-500"
              />
              <Button
                v-else
                variant="outline"
                size="sm"
                :disabled="locked || !tinkerReady"
                @click="processVerb(proc.id, proc.title, 'startProcess')"
              >
                <Play class="h-3 w-3" /> Start
              </Button>
            </template>
            <template #status>
              <span
                class="h-2 w-2 rounded-full"
                :class="
                  processView(proc).error
                    ? 'bg-red-500'
                    : (proc.instances ?? 0) > 1
                      ? 'bg-amber-500'
                      : (processView(proc).dot ?? 'bg-transparent')
                "
              />
            </template>
          </OutlineRow>
        </OutlineSection>

        <ContainerRuns :project="project" class="px-2.5" />

        <!-- The user's own commands (host, cwd = project dir). -->
        <OutlineSection
          id="commands"
          :title="hostOnly ? 'Host commands' : 'Commands'"
          :summary="commandsSummary"
          :hint="
            hostOnly
              ? 'Run Cargo, Go, LaraNative, and other tools from this project folder. Select one for what it runs and its output.'
              : 'Your own commands, run on your machine in the project directory — e.g. `sail npm run dev`. `auto` runs a command whenever the project comes up. Commands from a committed mast.yml are marked `shared` and edited in the file; a saved command of the same name overrides its shared twin.'
          "
        >
          <OutlineRow
            v-for="cmd in commands"
            :key="cmd.name"
            :name="cmd.name"
            :selected="isInspected('command', cmd.name)"
            @select="inspect('command', cmd.name)"
          >
            <template #icon><Terminal class="h-3.5 w-3.5" /></template>
            <template #badges>
              <Lock v-if="commandDomain(cmd.name)" class="h-3 w-3 shrink-0 text-emerald-500" />
              <span v-if="cmd.autoStart" class="text-[10px] font-normal text-slate-400">auto</span>
              <span v-if="cmd.fromManifest" class="text-[10px] font-normal text-slate-400">
                shared
              </span>
            </template>
            <template #sub>
              <span class="font-mono">{{ cmd.command }}</span>
            </template>
            <template #actions>
              <Loader2
                v-if="commandPending(cmd.name)"
                class="h-3.5 w-3.5 animate-spin text-amber-500"
              />
              <Button
                v-else-if="commandRunning(cmd.name)"
                variant="ghost"
                size="sm"
                :disabled="store.readOnly"
                @click="stopCommand(cmd)"
              >
                <CircleStop class="h-3 w-3 text-red-600 dark:text-red-400" /> Stop
              </Button>
              <Button v-else variant="ghost" size="sm" :disabled="locked" @click="runCommand(cmd)">
                <Play class="h-3 w-3" /> Run
              </Button>
            </template>
            <template #status>
              <span
                class="h-2 w-2 rounded-full"
                :class="commandDot(cmd.name) ?? 'bg-transparent'"
              />
            </template>
          </OutlineRow>
          <div class="mt-0.5 flex flex-wrap gap-1 px-1">
            <Button variant="ghost" size="sm" :disabled="locked" @click="openCommandDialog()">
              <Plus class="h-3.5 w-3.5" /> Add command
            </Button>
            <!-- Only while everything is still machine-local: once a mast.yml
                 exists, the file itself is where sharing happens. -->
            <Tooltip
              v-if="commands.length > 0 && !hasManifestCommands"
              text="Move these commands into a mast.yml committed with the repo, so teammates get them on import."
            >
              <Button variant="ghost" size="sm" :disabled="locked" @click="exportOpen = true">
                <Share2 class="h-3.5 w-3.5" /> Share via mast.yml
              </Button>
            </Tooltip>
          </div>
        </OutlineSection>

        <!-- How the project is set up, one row each: what it is now, and a
             click to change it. -->
        <OutlineSection id="config" title="Configuration" :summary="configSummary" default-folded>
          <OutlineRow
            name="Environment"
            sub=".env with validation, secret masking and the .env.example diff"
            @select="showEnv = true"
          >
            <template #icon><FileCog class="h-3.5 w-3.5" /></template>
          </OutlineRow>
          <OutlineRow
            name="HTTPS & domains"
            :sub="
              servedDomains.length > 0
                ? servedDomains.map((d) => `https://${d}`).join(' · ')
                : 'Serve the app and its dev servers at trusted https://….test addresses'
            "
            @select="openHttps()"
          >
            <template #icon><Lock class="h-3.5 w-3.5" /></template>
            <template #status>
              <span v-if="servedDomains.length > 0" class="h-2 w-2 rounded-full bg-emerald-500" />
            </template>
          </OutlineRow>
          <OutlineRow
            v-if="!project.hostApp"
            name="Share"
            :sub="
              sharing
                ? (project.shareUrl ?? 'Starting the tunnel…')
                : 'Publish the running app at a temporary public URL (sail share)'
            "
            @select="shareOpen = true"
          >
            <template #icon><Share2 class="h-3.5 w-3.5" /></template>
            <template #status>
              <span v-if="sharing" class="h-2 w-2 rounded-full bg-emerald-500" />
            </template>
          </OutlineRow>
          <!-- The Sail runtime: another version rewrites the compose file,
               rebuilds without cache, recreates the container and verifies
               the switch inside it, as one confirmed operation. -->
          <template v-if="project.php">
            <DropdownMenuRoot>
              <DropdownMenuTrigger as-child>
                <OutlineRow
                  :name="`PHP ${project.php.current}`"
                  :sub="`The ${project.php.service} runtime · switch version or manage extensions`"
                >
                  <template #icon><Server class="h-3.5 w-3.5" /></template>
                  <template #status><ChevronDown class="h-3 w-3 text-slate-400" /></template>
                </OutlineRow>
              </DropdownMenuTrigger>
              <DropdownMenuPortal>
                <DropdownMenuContent :class="menuContentClass" :side-offset="4" align="start">
                  <template v-if="phpChoices.length > 0 && !store.readOnly && !opRunning">
                    <DropdownMenuItem
                      v-for="choice in phpChoices"
                      :key="choice"
                      :class="menuItemClass"
                      @select="pendingPhp = choice"
                    >
                      Switch to PHP {{ choice }}
                    </DropdownMenuItem>
                    <DropdownMenuSeparator :class="menuSeparatorClass" />
                  </template>
                  <DropdownMenuItem :class="menuItemClass" @select="extOpen = true">
                    <Puzzle class="h-3.5 w-3.5 text-slate-400" /> Extensions and limits
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenuPortal>
            </DropdownMenuRoot>
            <template v-if="project.php.node">
              <DropdownMenuRoot v-if="nodeChoices.length > 0 && !store.readOnly && !opRunning">
                <DropdownMenuTrigger as-child>
                  <OutlineRow
                    :name="`Node ${project.php.node}`"
                    sub="Installed in the app container · switch version"
                  >
                    <template #icon><Box class="h-3.5 w-3.5" /></template>
                    <template #status><ChevronDown class="h-3 w-3 text-slate-400" /></template>
                  </OutlineRow>
                </DropdownMenuTrigger>
                <DropdownMenuPortal>
                  <DropdownMenuContent :class="menuContentClass" :side-offset="4" align="start">
                    <DropdownMenuItem
                      v-for="m in nodeChoices"
                      :key="m"
                      :class="menuItemClass"
                      @select="pendingNode = m"
                    >
                      Switch to Node {{ m }}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenuPortal>
              </DropdownMenuRoot>
              <OutlineRow
                v-else
                :name="`Node ${project.php.node}`"
                :sub="
                  runtimeLockReason(
                    nodeChoices.length,
                    'Pinned by the Sail runtime — this build shape cannot take an override.',
                  )
                "
              >
                <template #icon><Box class="h-3.5 w-3.5" /></template>
              </OutlineRow>
            </template>
          </template>
        </OutlineSection>

        <OutlineSection
          v-if="agentWork"
          id="agents"
          title="Agents & worktrees"
          :summary="agentsSummary"
          hint="Coding agents working in this project, what they have running on this machine and what they left running after their session ended, and the git worktrees they work in. Clean up lists every leftover, with what nothing is using already ticked."
          default-folded
        >
          <template #actions>
            <Button
              variant="ghost"
              size="sm"
              :disabled="store.readOnly || !agentCleanable"
              @click="agentCleanupOpen = true"
            >
              <Brush class="h-3.5 w-3.5" /> Clean up…
            </Button>
            <Button variant="ghost" size="sm" @click="store.selection = { kind: 'agents' }">
              <Bot class="h-3.5 w-3.5" /> All agents
            </Button>
          </template>
          <ProjectAgents :project="project" :container-runs="false" class="px-2.5" />
        </OutlineSection>
        <AgentsCleanupDialog v-model:open="agentCleanupOpen" :project="project.id" />
      </div>

      <!-- The inspector: the selected row, or the project as a whole. -->
      <aside
        class="shrink-0 space-y-4 border-t border-slate-200 bg-slate-50/70 p-4 text-xs @3xl:w-80 @3xl:overflow-y-auto @3xl:border-t-0 @3xl:border-l dark:border-slate-800 dark:bg-slate-900/40"
      >
        <button
          v-if="inspecting"
          type="button"
          class="flex items-center gap-1 text-slate-500 hover:text-slate-800 @3xl:hidden dark:text-slate-400 dark:hover:text-slate-200"
          @click="inspected = null"
        >
          <ArrowLeft class="h-3.5 w-3.5" /> Back to {{ project.name }}
        </button>

        <!-- A service: what it is, how to reach it, and what you can do to it. -->
        <template v-if="inspectedService">
          <div class="flex items-start gap-2.5">
            <span
              class="flex h-8 w-8 shrink-0 items-center justify-center rounded-md bg-white text-slate-500 shadow-xs dark:bg-slate-800 dark:text-slate-300"
            >
              <component :is="serviceIcon(inspectedService)" class="h-4 w-4" />
            </span>
            <div class="min-w-0 flex-1">
              <p class="truncate text-sm font-semibold text-slate-900 dark:text-slate-100">
                {{ inspectedService.name }}
              </p>
              <p class="flex items-center gap-1.5 text-slate-500 dark:text-slate-400">
                <span class="h-1.5 w-1.5 rounded-full" :class="serviceDot(inspectedService)" />
                {{ serviceSummary(inspectedService) }}
              </p>
            </div>
            <button
              type="button"
              :class="iconButtonClass"
              aria-label="Close"
              @click="inspected = null"
            >
              <X class="h-3.5 w-3.5" />
            </button>
          </div>

          <p
            v-if="inspectedService.orphaned"
            class="rounded-md bg-amber-50 px-2.5 py-2 text-amber-800 dark:bg-amber-950/40 dark:text-amber-200"
          >
            Leftover container from an earlier compose config — stop or remove it here, or Rebuild
            the project to replace the whole set.
          </p>

          <!-- Everything a database GUI asks for, with the host-vs-container
               caveat, because pointing .env at 127.0.0.1 is the classic
               follow-up mistake. -->
          <div v-if="inspectedService.dbPort != null" class="space-y-2">
            <p class="font-medium text-slate-500 dark:text-slate-400">Connection</p>
            <p v-if="connRows == null" class="text-slate-400">Reading .env…</p>
            <template v-else>
              <div class="grid grid-cols-[auto_minmax(0,1fr)] items-baseline gap-x-3 gap-y-1">
                <template v-for="row in connRows" :key="row.label">
                  <span class="text-slate-500 dark:text-slate-400">{{ row.label }}</span>
                  <span
                    class="flex min-w-0 items-baseline gap-1 font-mono text-slate-900 dark:text-slate-100"
                  >
                    <span class="truncate">{{ row.mask ? "••••••••" : row.value }}</span>
                    <Tooltip :text="`Copy the ${row.label.toLowerCase()}.`">
                      <button
                        :class="['shrink-0', iconButtonClass]"
                        @click="copyConn(row.label, row.value)"
                      >
                        <Check v-if="connCopied === row.label" class="h-3 w-3 text-emerald-600" />
                        <Copy v-else class="h-3 w-3" />
                      </button>
                    </Tooltip>
                  </span>
                </template>
              </div>
              <div
                v-if="connUri"
                class="flex items-center gap-1.5 rounded-md bg-white px-2 py-1.5 font-mono text-[11px] shadow-xs dark:bg-slate-950"
              >
                <span
                  class="min-w-0 flex-1 truncate"
                  :title="connUri.replace(/:[^/@:]*@/, ':••••@')"
                >
                  {{ connUri.replace(/:[^/@:]*@/, ":••••@") }}
                </span>
                <Tooltip text="Copy the URL (with the real password).">
                  <button :class="['shrink-0', iconButtonClass]" @click="copyConn('URL', connUri)">
                    <Check v-if="connCopied === 'URL'" class="h-3 w-3 text-emerald-600" />
                    <Copy v-else class="h-3 w-3" />
                  </button>
                </Tooltip>
              </div>
              <Tooltip
                v-if="connUri"
                text="Hands the URL to whatever database client registered this scheme with your desktop."
              >
                <Button
                  variant="outline"
                  size="sm"
                  class="w-full"
                  @click="store.run({ type: 'openDbUrl', url: connUri })"
                >
                  <Database class="h-3.5 w-3.5" /> Open in database client
                </Button>
              </Tooltip>
              <p class="text-[11px] text-slate-400">
                For programs on this machine. Inside the containers the app keeps using the service
                hostname — don't point <span class="font-mono">DB_HOST</span> at 127.0.0.1.
              </p>
            </template>
          </div>

          <div class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1.5">
            <template v-if="serviceUsage(inspectedService.name)">
              <span class="text-slate-500 dark:text-slate-400">CPU</span>
              <span class="flex items-center gap-2 font-mono">
                {{ formatCores(serviceUsage(inspectedService.name)!.cpuCores) }} cores
                <Sparkline
                  :values="serviceCpuHistory(inspectedService.name)"
                  :floor="SPARKLINE_FLOOR_CORES"
                />
              </span>
              <span class="text-slate-500 dark:text-slate-400">Memory</span>
              <span class="font-mono">
                {{ formatBytes(serviceUsage(inspectedService.name)!.memoryBytes) }}
              </span>
            </template>
            <template v-if="inspectedService.uiUrl">
              <span class="text-slate-500 dark:text-slate-400">Web UI</span>
              <span class="truncate font-mono">{{ inspectedService.uiUrl }}</span>
            </template>
            <template v-if="inspectedService.dataVolumes?.length">
              <span class="text-slate-500 dark:text-slate-400">Volumes</span>
              <span class="truncate font-mono">{{ inspectedService.dataVolumes.join(", ") }}</span>
            </template>
            <template v-if="inspectedService.containerId">
              <span class="text-slate-500 dark:text-slate-400">Container</span>
              <span class="truncate font-mono">{{
                inspectedService.containerId.slice(0, 12)
              }}</span>
            </template>
          </div>

          <div class="grid grid-cols-2 gap-1.5">
            <Button
              v-if="inspectedService.uiUrl"
              variant="outline"
              size="sm"
              :disabled="inspectedService.state !== 'running'"
              @click="store.run({ type: 'openUrl', url: inspectedService.uiUrl })"
            >
              <Globe class="h-3.5 w-3.5" /> Open UI
            </Button>
            <Button
              variant="outline"
              size="sm"
              :disabled="inspectedService.containerId == null"
              @click="store.openLogs(project.id, inspectedService.name)"
            >
              <ScrollText class="h-3.5 w-3.5" /> Logs
            </Button>
            <Button
              variant="outline"
              size="sm"
              :disabled="inspectedService.state !== 'running' || store.readOnly"
              @click="
                store.run({
                  type: 'shellIntoContainer',
                  id: project.id,
                  service: inspectedService.name,
                })
              "
            >
              <SquareTerminal class="h-3.5 w-3.5" /> Shell
            </Button>
            <Button
              variant="outline"
              size="sm"
              :disabled="inspectedService.containerId == null || store.readOnly"
              @click="store.captureServiceLogs(project.id, inspectedService.name)"
            >
              <Camera class="h-3.5 w-3.5" /> Capture logs
            </Button>
            <Button
              v-if="inspectedService.dataVolumes?.length"
              variant="outline"
              size="sm"
              @click="snapshotsService = inspectedService"
            >
              <Archive class="h-3.5 w-3.5" /> Snapshots
            </Button>
            <Button
              v-if="!project.hostApp && project.php?.service === inspectedService.name"
              variant="outline"
              size="sm"
              @click="store.showAppLog()"
            >
              <ScrollText class="h-3.5 w-3.5" /> App log
            </Button>
            <Button
              v-if="inspectedService.state !== 'running'"
              variant="outline"
              size="sm"
              :disabled="locked"
              @click="serviceVerb(inspectedService.name, 'start', 'startService')"
            >
              <Play class="h-3.5 w-3.5" /> Start
            </Button>
            <template v-else>
              <Button
                variant="outline"
                size="sm"
                :disabled="locked"
                @click="serviceVerb(inspectedService.name, 'restart', 'restartService')"
              >
                <RotateCw class="h-3.5 w-3.5" /> Restart
              </Button>
              <Button
                variant="outline"
                size="sm"
                :disabled="locked"
                @click="serviceVerb(inspectedService.name, 'stop', 'stopService')"
              >
                <CircleStop class="h-3.5 w-3.5 text-red-600 dark:text-red-400" /> Stop
              </Button>
            </template>
            <Button
              v-if="inspectedService.orphaned"
              variant="outline"
              size="sm"
              :disabled="locked"
              @click="
                store.runLifecycle(project.id, `remove ${inspectedService.name}`, {
                  type: 'removeOrphanContainer',
                  id: project.id,
                  service: inspectedService.name,
                })
              "
            >
              <Trash2 class="h-3.5 w-3.5" /> Remove container
            </Button>
          </div>
        </template>

        <!-- A daemon: what it does, whether it runs, and why not. -->
        <template v-else-if="inspectedProcess">
          <div class="flex items-start gap-2.5">
            <span
              class="flex h-8 w-8 shrink-0 items-center justify-center rounded-md bg-white text-slate-500 shadow-xs dark:bg-slate-800 dark:text-slate-300"
            >
              <component :is="processIcon(inspectedProcess.id)" class="h-4 w-4" />
            </span>
            <div class="min-w-0 flex-1">
              <p class="truncate text-sm font-semibold text-slate-900 dark:text-slate-100">
                {{ inspectedProcess.title }}
              </p>
              <p class="flex items-center gap-1.5 text-slate-500 dark:text-slate-400">
                <Loader2
                  v-if="processView(inspectedProcess).pending"
                  class="h-3 w-3 animate-spin text-amber-500"
                />
                <span
                  v-else
                  class="h-1.5 w-1.5 rounded-full"
                  :class="processView(inspectedProcess).dot ?? 'bg-slate-400'"
                />
                {{ processView(inspectedProcess).status }}
              </p>
            </div>
            <button
              type="button"
              :class="iconButtonClass"
              aria-label="Close"
              @click="inspected = null"
            >
              <X class="h-3.5 w-3.5" />
            </button>
          </div>
          <p class="text-slate-600 dark:text-slate-300">
            {{
              project.hostApp
                ? inspectedProcess.title
                : (processHints[inspectedProcess.id] ?? inspectedProcess.title)
            }}
          </p>
          <p
            v-if="(inspectedProcess.instances ?? 0) > 1"
            class="rounded-md bg-amber-50 px-2.5 py-2 text-amber-800 dark:bg-amber-950/40 dark:text-amber-200"
          >
            {{ inspectedProcess.instances }} copies are running in the app container. More than one
            is almost always a leftover — two would both do the same work.
          </p>
          <p
            v-if="processView(inspectedProcess).error"
            class="rounded-md bg-red-50 px-2.5 py-2 text-red-800 dark:bg-red-950/40 dark:text-red-200"
          >
            {{ processView(inspectedProcess).error }}
          </p>
          <div class="grid grid-cols-2 gap-1.5">
            <Button
              v-if="!processView(inspectedProcess).active"
              variant="outline"
              size="sm"
              :disabled="locked || !tinkerReady"
              @click="processVerb(inspectedProcess.id, inspectedProcess.title, 'startProcess')"
            >
              <Play class="h-3.5 w-3.5" /> Start
            </Button>
            <Button
              v-else
              variant="outline"
              size="sm"
              :disabled="locked || processView(inspectedProcess).status === 'stopping'"
              @click="processVerb(inspectedProcess.id, inspectedProcess.title, 'stopProcess')"
            >
              <CircleStop class="h-3.5 w-3.5 text-red-600 dark:text-red-400" />
              {{ processView(inspectedProcess).status === "stopping" ? "Stopping…" : "Stop" }}
            </Button>
            <Button
              v-if="processView(inspectedProcess).operation"
              variant="outline"
              size="sm"
              @click="store.showOutput()"
            >
              <ScrollText class="h-3.5 w-3.5" /> Output
            </Button>
            <Button
              v-if="
                processView(inspectedProcess).error &&
                processView(inspectedProcess).operation!.id >= 0
              "
              variant="outline"
              size="sm"
              class="col-span-2"
              @click="store.showOperationCommand(processView(inspectedProcess).operation!.id)"
            >
              <ScrollText class="h-3.5 w-3.5" /> Show the command that failed
            </Button>
            <Button
              v-if="
                processView(inspectedProcess).error &&
                processView(inspectedProcess).operation!.fixes.length
              "
              variant="outline"
              size="sm"
              class="col-span-2"
              @click="emit('diagnose')"
            >
              <Wrench class="h-3.5 w-3.5 text-amber-500" /> Fix available — open Diagnose
            </Button>
          </div>
          <p v-if="!tinkerReady && !processView(inspectedProcess).active" class="text-slate-400">
            Start the project first — processes run inside its app container.
          </p>
          <div v-if="tail(processView(inspectedProcess).operation?.lines).length" class="space-y-1">
            <p class="font-medium text-slate-500 dark:text-slate-400">Recent output</p>
            <div
              class="space-y-px rounded-md bg-white p-2 font-mono text-[11px] leading-snug shadow-xs dark:bg-slate-950"
            >
              <p
                v-for="(line, i) in tail(processView(inspectedProcess).operation?.lines)"
                :key="i"
                class="break-all"
                :class="line.stderr ? 'text-amber-700 dark:text-amber-400' : ''"
              >
                <AnsiText :text="line.line" />
              </p>
            </div>
          </div>
        </template>

        <!-- A command: exactly what runs, where, how it restarts, and its
             latest output. -->
        <template v-else-if="inspectedCommand">
          <div class="flex items-start gap-2.5">
            <span
              class="flex h-8 w-8 shrink-0 items-center justify-center rounded-md bg-white text-slate-500 shadow-xs dark:bg-slate-800 dark:text-slate-300"
            >
              <Terminal class="h-4 w-4" />
            </span>
            <div class="min-w-0 flex-1">
              <p class="truncate text-sm font-semibold text-slate-900 dark:text-slate-100">
                {{ inspectedCommand.name }}
              </p>
              <p class="flex items-center gap-1.5 text-slate-500 dark:text-slate-400">
                <Loader2
                  v-if="commandPending(inspectedCommand.name)"
                  class="h-3 w-3 animate-spin text-amber-500"
                />
                <span
                  v-else
                  class="h-1.5 w-1.5 rounded-full"
                  :class="commandDot(inspectedCommand.name)"
                />
                {{
                  commandRunning(inspectedCommand.name)
                    ? commandElsewhere(inspectedCommand.name)
                      ? "running, started outside this window"
                      : "running"
                    : commandOp(inspectedCommand.name)?.terminal === "failed"
                      ? "failed"
                      : "not running"
                }}
              </p>
            </div>
            <button
              type="button"
              :class="iconButtonClass"
              aria-label="Close"
              @click="inspected = null"
            >
              <X class="h-3.5 w-3.5" />
            </button>
          </div>
          <!-- The line that will actually be run. When a command misbehaves,
               the question is always what it expands to. -->
          <div class="rounded-md bg-white p-2 shadow-xs dark:bg-slate-950">
            <p class="font-mono text-[11px] break-all text-slate-700 dark:text-slate-200">
              {{ inspectedCommand.command }}
            </p>
            <p class="mt-1 text-[11px] text-slate-400">
              in {{ inspectedCommand.cwd || "the project directory" }}
            </p>
          </div>
          <ul class="space-y-0.5 text-slate-500 dark:text-slate-400">
            <li v-if="inspectedCommand.autoStart">
              Runs when the project starts<template v-if="inspectedCommand.after">
                , after {{ inspectedCommand.after }}</template
              >
            </li>
            <li v-if="inspectedCommand.readyWhen">
              Up once it prints
              <span class="font-mono">{{ inspectedCommand.readyWhen }}</span>
            </li>
            <li v-if="inspectedCommand.autoRestart">Restarts if it dies</li>
            <li v-if="inspectedCommand.restartWhenChanged?.length">
              Restarts when
              <span class="font-mono">{{ inspectedCommand.restartWhenChanged.join(" ") }}</span>
              change
            </li>
            <li v-if="inspectedCommand.fromManifest">Shared through the repo's mast.yml</li>
            <li v-if="commandDomain(inspectedCommand.name)">
              Served at https://{{ commandDomain(inspectedCommand.name)!.domain }}
            </li>
          </ul>
          <div class="grid grid-cols-2 gap-1.5">
            <Button
              v-if="!commandRunning(inspectedCommand.name)"
              variant="outline"
              size="sm"
              :disabled="locked || commandPending(inspectedCommand.name)"
              @click="runCommand(inspectedCommand)"
            >
              <Play class="h-3.5 w-3.5" /> Run
            </Button>
            <Button
              v-else
              variant="outline"
              size="sm"
              :disabled="
                store.readOnly ||
                commandOp(inspectedCommand.name)?.cancelling ||
                commandOp(inspectedCommand.name)?.restarting ||
                commandPending(inspectedCommand.name)
              "
              @click="stopCommand(inspectedCommand)"
            >
              <CircleStop class="h-3.5 w-3.5 text-red-600 dark:text-red-400" />
              {{
                commandOp(inspectedCommand.name)?.cancelling ||
                store.stoppingCommands[commandKey(project.id, inspectedCommand.name)]
                  ? "Stopping…"
                  : "Stop"
              }}
            </Button>
            <Button
              variant="outline"
              size="sm"
              :disabled="locked || commandPending(inspectedCommand.name)"
              @click="restartCommand(inspectedCommand)"
            >
              <RotateCw class="h-3.5 w-3.5" />
              {{ commandOp(inspectedCommand.name)?.restarting ? "Restarting…" : "Restart" }}
            </Button>
            <Button
              v-if="commandDomain(inspectedCommand.name)"
              variant="outline"
              size="sm"
              class="col-span-2"
              @click="
                store.run({
                  type: 'openUrl',
                  url: `https://${commandDomain(inspectedCommand.name)!.domain}`,
                })
              "
            >
              <Globe class="h-3.5 w-3.5" /> Open https://{{
                commandDomain(inspectedCommand.name)!.domain
              }}
            </Button>
            <!-- A domain is this machine's, not the command's definition, so a
                 mast.yml command can have one too. -->
            <Button
              v-if="isHostCommand(inspectedCommand)"
              variant="outline"
              size="sm"
              @click="openHttps(inspectedCommand.name)"
            >
              <Lock class="h-3.5 w-3.5" /> HTTPS…
            </Button>
            <Button
              v-if="inspectedCommand.fromManifest"
              variant="outline"
              size="sm"
              @click="store.run({ type: 'openProjectFile', id: project.id, file: 'mast.yml' })"
            >
              <Pencil class="h-3.5 w-3.5" /> Edit in mast.yml
            </Button>
            <template v-else>
              <!-- Not while it runs: the live process would keep the old line
                   either way, and a rename would strand its output under a key
                   nothing is listening to any more. -->
              <Button
                variant="outline"
                size="sm"
                :disabled="
                  locked ||
                  commandRunning(inspectedCommand.name) ||
                  commandPending(inspectedCommand.name)
                "
                @click="openCommandDialog(inspectedCommand)"
              >
                <Pencil class="h-3.5 w-3.5" /> Edit
              </Button>
              <Button
                variant="outline"
                size="sm"
                :disabled="locked"
                @click="
                  saveCommands(
                    commands.map((c) =>
                      c.name === inspectedCommand!.name ? { ...c, autoStart: !c.autoStart } : c,
                    ),
                  )
                "
              >
                {{ inspectedCommand.autoStart ? "Don't auto-start" : "Auto-start" }}
              </Button>
              <Button
                variant="outline"
                size="sm"
                :disabled="
                  locked ||
                  commandRunning(inspectedCommand.name) ||
                  commandPending(inspectedCommand.name)
                "
                @click="saveCommands(commands.filter((c) => c.name !== inspectedCommand!.name))"
              >
                <Trash2 class="h-3.5 w-3.5" /> Delete
              </Button>
            </template>
          </div>
          <div v-if="tail(commandOp(inspectedCommand.name)?.lines).length" class="space-y-1">
            <p class="flex items-center font-medium text-slate-500 dark:text-slate-400">
              Recent output
              <button
                type="button"
                class="ml-auto font-normal hover:text-slate-800 hover:underline dark:hover:text-slate-200"
                @click="store.showOutput()"
              >
                All output
              </button>
            </p>
            <div
              class="space-y-px rounded-md bg-white p-2 font-mono text-[11px] leading-snug shadow-xs dark:bg-slate-950"
            >
              <p
                v-for="(line, i) in tail(commandOp(inspectedCommand.name)?.lines)"
                :key="i"
                class="break-all"
                :class="line.stderr ? 'text-amber-700 dark:text-amber-400' : ''"
              >
                <AnsiText :text="line.line" />
              </p>
            </div>
          </div>
        </template>

        <!-- Nothing selected: the project as a whole, in figures, then what
             Mast last did to it. -->
        <template v-else>
          <p class="text-[11px] font-semibold tracking-wide text-slate-400 uppercase">Overview</p>
          <div class="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-2">
            <template v-if="hostOnly && project.hostApp">
              <span class="text-slate-500 dark:text-slate-400">Server</span>
              <span>
                <span class="capitalize">{{ project.hostApp.phase }}</span>
                <span class="text-slate-400">
                  ·
                  {{
                    project.hostApp.port ? `listening on :${project.hostApp.port}` : "not listening"
                  }}
                </span>
              </span>
            </template>
            <template v-else>
              <span class="text-slate-500 dark:text-slate-400">CPU</span>
              <Tooltip
                :text="
                  usage
                    ? `${formatCores(usage.cpuCores)} of this machine's ${hostCores} cores, across every container in this project. Click for the breakdown by service.`
                    : 'Nothing running to measure.'
                "
              >
                <button
                  type="button"
                  class="flex items-center gap-2 text-left font-mono disabled:cursor-default"
                  :disabled="!usage"
                  @click="store.showResources()"
                >
                  <template v-if="usage">
                    {{ formatCores(usage.cpuCores) }} cores
                    <Sparkline :values="cpuHistory" :floor="SPARKLINE_FLOOR_CORES" />
                  </template>
                  <span v-else class="font-sans text-slate-400">nothing running</span>
                </button>
              </Tooltip>
              <span class="text-slate-500 dark:text-slate-400">Memory</span>
              <button
                type="button"
                class="text-left font-mono disabled:cursor-default"
                :disabled="!usage"
                @click="store.showResources()"
              >
                <template v-if="usage">{{ formatBytes(usage.memoryBytes) }}</template>
                <span v-else class="font-sans text-slate-400">—</span>
              </button>
              <span class="text-slate-500 dark:text-slate-400">Services</span>
              <span>
                {{ serviceCounts.running }} of {{ serviceCounts.total }} running
                <span v-if="serviceCounts.unhealthy" class="text-red-600 dark:text-red-400">
                  · {{ serviceCounts.unhealthy }} unhealthy
                </span>
              </span>
            </template>
            <template v-if="processes.length">
              <span class="text-slate-500 dark:text-slate-400">Processes</span>
              <span>{{ runningProcesses }} of {{ processes.length }} running</span>
            </template>
            <template v-if="commands.length">
              <span class="text-slate-500 dark:text-slate-400">Commands</span>
              <span>{{ runningCommands }} of {{ commands.length }} running</span>
            </template>
            <template v-if="servedDomains.length">
              <span class="text-slate-500 dark:text-slate-400">HTTPS</span>
              <span class="truncate">{{ servedDomains.join(", ") }}</span>
            </template>
          </div>
          <RecentActivity :projects="[project.id]" :limit="6" bare />
          <p class="flex items-center gap-1.5 text-[11px] text-slate-400">
            <Info class="h-3 w-3" /> Select a service, process or command for its details.
          </p>
        </template>
      </aside>
    </div>

    <Modal v-model:open="exportOpen" title="Share commands via mast.yml">
      <div class="space-y-3">
        <p class="text-xs text-slate-500 dark:text-slate-400">
          Writes this project's {{ commands.length }} saved command{{
            commands.length === 1 ? "" : "s"
          }}
          to a new <span class="font-mono">mast.yml</span> in the project root and removes them from
          this machine's app data — from then on the file is their home. Commit it, and everyone who
          imports the project gets the same commands.
        </p>
        <p class="text-xs text-slate-500 dark:text-slate-400">
          A command you save later under the same name overrides its shared twin, locally only.
        </p>
        <div class="flex justify-end gap-2">
          <Button variant="outline" @click="exportOpen = false">Cancel</Button>
          <Button :disabled="locked" @click="exportManifest">
            <Share2 class="h-3.5 w-3.5" /> Write mast.yml
          </Button>
        </div>
      </div>
    </Modal>

    <CatalogDialog v-model:open="catalogOpen" :project="project.id" />

    <DataSnapshotsDialog
      v-model:open="snapshotsOpen"
      :project="project"
      :service="snapshotsService"
    />

    <Modal v-model:open="shareOpen" title="Share publicly" wide>
      <div class="space-y-3">
        <template v-if="!sharing">
          <p class="text-xs text-slate-500 dark:text-slate-400">
            Runs Sail's expose tunnel (<span class="font-mono">sail share</span>): the running app
            is published at a temporary public URL over plain HTTP. Anyone with the link reaches
            your machine while the tunnel is up.
          </p>
          <div
            v-if="shareSettings"
            class="rounded-md border border-slate-200 bg-slate-50 p-2 dark:border-slate-800 dark:bg-neutral-900"
          >
            <div
              v-for="setting in shareSettings"
              :key="setting.key"
              class="flex items-baseline gap-2 text-xs"
            >
              <span class="w-20 shrink-0 text-slate-400">{{ setting.label }}</span>
              <span
                class="font-mono"
                :class="setting.isDefault ? 'text-slate-400' : 'text-slate-700 dark:text-slate-200'"
                >{{ setting.value
                }}<span v-if="setting.isDefault" class="ml-1 text-[10px]">default</span></span
              >
              <span class="ml-auto font-mono text-[10px] text-slate-400">{{ setting.key }}</span>
            </div>
          </div>
          <!-- Outside the card: the card holds facts, the action stands on
               its own. -ml-2 lines the label up with the content edge, the
               same trick as the op panel's "Show the command" button. -->
          <div>
            <Button
              variant="ghost"
              size="sm"
              class="-ml-2"
              @click="
                shareOpen = false;
                showEnv = true;
              "
            >
              <FileCog class="h-3.5 w-3.5" /> Change these in the Env panel
            </Button>
          </div>
          <p
            v-if="project.status === 'stopped' || project.status === 'failed'"
            class="text-xs text-amber-700 dark:text-amber-300"
          >
            The tunnel forwards the running app — start the project first.
          </p>
          <p v-if="store.readOnly" class="text-xs text-amber-700 dark:text-amber-300">
            Read-only — the controlling Mast window can start a share.
          </p>
          <div class="flex justify-end">
            <Button
              :disabled="locked || project.status === 'stopped' || project.status === 'failed'"
              @click="startShare"
            >
              <Share2 class="h-3.5 w-3.5" /> Start sharing
            </Button>
          </div>
        </template>

        <template v-else>
          <div v-if="project.shareUrl" class="flex items-start gap-4">
            <!-- White backing keeps the code scannable in dark mode. -->
            <img
              v-if="shareQr"
              :src="shareQr"
              alt="QR code for the share URL"
              class="h-36 w-36 shrink-0 rounded-md bg-white p-2"
            />
            <div class="min-w-0 space-y-2">
              <p class="text-xs text-slate-500 dark:text-slate-400">Public URL (HTTP only):</p>
              <p
                class="flex items-baseline gap-1.5 font-mono text-sm break-all select-all text-slate-900 dark:text-slate-100"
              >
                {{ project.shareUrl }}
                <Tooltip text="Copy the URL.">
                  <button :class="['shrink-0', iconButtonClass]" @click="copyShareUrl">
                    <Check v-if="shareCopied" class="h-3.5 w-3.5 text-emerald-600" />
                    <Copy v-else class="h-3.5 w-3.5" />
                  </button>
                </Tooltip>
              </p>
              <div class="flex flex-wrap gap-2">
                <Button size="sm" @click="store.run({ type: 'openUrl', url: project.shareUrl! })">
                  <Globe class="h-3.5 w-3.5" /> Open
                </Button>
                <Button
                  v-if="project.shareDashboardUrl"
                  variant="outline"
                  size="sm"
                  @click="store.run({ type: 'openUrl', url: project.shareDashboardUrl! })"
                >
                  <ChartColumn class="h-3.5 w-3.5" /> Dashboard
                </Button>
              </div>
              <p class="text-xs text-slate-500 dark:text-slate-400">
                Scan the code to open it on your phone. The dashboard shows every request through
                the tunnel<template v-if="project.shareDashboardUrl">
                  ({{ project.shareDashboardUrl }})</template
                >.
              </p>
              <p class="text-xs text-slate-400">
                HTTPS is not available on the public
                <span class="font-mono">laravel-sail.site</span> relay — a known Sail limitation,
                use the HTTP link. For HTTPS, run your own expose server with TLS and point
                <span class="font-mono">SAIL_SHARE_SERVER_HOST</span> at it.
              </p>
            </div>
          </div>
          <p v-else class="text-xs text-slate-500 dark:text-slate-400">
            Starting the tunnel — the URL appears here as soon as expose reports it…
          </p>
          <div class="flex justify-end">
            <Button variant="outline" size="sm" @click="stopShare">
              <CircleStop class="h-3.5 w-3.5 text-red-600 dark:text-red-400" /> Stop sharing
            </Button>
          </div>
        </template>

        <!-- The tunnel's own output: where the classic failures (Vite dev
             server through the tunnel, auth, DNS) explain themselves. -->
        <div
          v-if="shareOp && shareOp.lines.length > 0"
          class="max-h-48 overflow-y-auto rounded-md border border-slate-200 bg-slate-50 p-2 font-mono text-[11px] leading-relaxed dark:border-slate-800 dark:bg-neutral-900"
        >
          <p
            v-for="(line, i) in shareOp.lines"
            :key="i"
            :class="
              line.stderr
                ? 'text-amber-700 dark:text-amber-300'
                : 'text-slate-600 dark:text-slate-300'
            "
          >
            {{ line.line }}
          </p>
        </div>
        <p
          v-if="shareOp && shareOp.terminal === 'failed'"
          class="text-xs text-red-700 dark:text-red-300"
        >
          Share failed: {{ shareOp.error }}
        </p>
        <FixButton
          v-for="f in shareOp && shareOp.terminal === 'failed' ? shareOp.fixes : []"
          :key="f.repair.id + (f.repair.arg ?? '')"
          :repair="f.repair"
          :project="f.project"
          @applied="store.dismissOperation(shareKey(project.id))"
        />
      </div>
    </Modal>

    <!-- What the LIVE app container says about itself — ini limits via
         ini_get and extensions via php -m — with the vendored runtime's own
         files one click from the editor, and a rebuild to apply them. -->
    <Modal v-model:open="extOpen" title="PHP runtime" wide>
      <p v-if="extError" class="text-sm text-slate-500 dark:text-slate-400">
        {{ extError }}
      </p>
      <p v-else-if="phpRt == null" class="text-sm text-slate-500 dark:text-slate-400">
        Asking the app container…
      </p>
      <template v-else>
        <p class="text-xs font-medium text-slate-600 dark:text-slate-300">Limits</p>
        <div class="mt-1.5 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-xs">
          <template v-for="row in phpRt.ini" :key="row.key">
            <span class="font-mono text-slate-500 dark:text-slate-400">{{ row.key }}</span>
            <span class="font-mono text-slate-900 dark:text-slate-100">
              {{ row.value || "(not set)" }}
            </span>
          </template>
        </div>
        <p class="mt-4 text-xs font-medium text-slate-600 dark:text-slate-300">
          Extensions ({{ phpRt.extensions.length }})
        </p>
        <div
          class="mt-1.5 grid max-h-[32vh] grid-cols-2 gap-x-3 gap-y-1 overflow-y-auto sm:grid-cols-3 lg:grid-cols-4"
        >
          <span
            v-for="ext in phpRt.extensions"
            :key="ext"
            class="truncate font-mono text-xs text-slate-700 dark:text-slate-200"
          >
            {{ ext }}
          </span>
        </div>
        <p class="mt-4 text-xs font-medium text-slate-600 dark:text-slate-300">Install</p>
        <p v-if="!phpRt.canManage" class="mt-1.5 text-xs text-slate-500 dark:text-slate-400">
          {{ phpRt.manageBlocked ?? "This project cannot install extensions from here." }}
        </p>
        <template v-else>
          <p class="mt-1 text-xs text-slate-500 dark:text-slate-400">
            Added to the runtime image as
            <span class="font-mono">php{{ project.php?.current }}-&lt;name&gt;</span> and installed
            on the next rebuild. The runtime's own extensions above stay either way.
          </p>
          <div v-if="managedExts.length > 0" class="mt-2 flex flex-wrap gap-1.5">
            <span
              v-for="ext in managedExts"
              :key="ext"
              class="inline-flex items-center gap-1 rounded-md border border-slate-200 bg-slate-50 px-2 py-0.5 font-mono text-xs text-slate-700 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
            >
              {{ ext }}
              <button
                type="button"
                class="text-slate-400 hover:text-slate-900 dark:hover:text-slate-100"
                :disabled="locked"
                :aria-label="`Remove ${ext}`"
                @click="removeExt(ext)"
              >
                <X class="h-3 w-3" />
              </button>
            </span>
          </div>
          <div class="mt-2 flex items-center gap-2">
            <Input
              v-model="newExt"
              placeholder="redis"
              class="max-w-[14rem] font-mono text-xs"
              :disabled="locked"
              @keydown.enter.prevent="addExt"
            />
            <Button
              variant="outline"
              size="sm"
              :disabled="locked || !newExt.trim()"
              @click="addExt"
            >
              Add
            </Button>
            <Button v-if="extsDirty" size="sm" :disabled="locked" @click="applyExtensions">
              <RotateCw class="h-3.5 w-3.5" /> Rebuild with these
            </Button>
          </div>
          <p v-if="extAddError" class="mt-1.5 text-xs text-amber-600 dark:text-amber-400">
            {{ extAddError }}
          </p>
        </template>

        <div class="mt-4 flex flex-wrap items-center gap-2">
          <Button
            v-if="phpRt.iniFile"
            variant="outline"
            size="sm"
            @click="editRuntimeFile(phpRt.iniFile)"
          >
            <Pencil class="h-3.5 w-3.5" /> Edit php.ini
          </Button>
          <Button
            v-if="phpRt.dockerfile"
            variant="outline"
            size="sm"
            @click="editRuntimeFile(phpRt.dockerfile)"
          >
            <Pencil class="h-3.5 w-3.5" /> Edit Dockerfile
          </Button>
          <Button
            variant="outline"
            size="sm"
            :disabled="locked || !project.php"
            @click="
              extOpen = false;
              serviceVerb(project.php!.service, 'rebuild', 'rebuildService');
            "
          >
            <RotateCw class="h-3.5 w-3.5" /> Rebuild to apply
          </Button>
        </div>
        <p class="mt-2 text-xs text-slate-400">
          Limits live in the runtime's <span class="font-mono">php.ini</span>; extensions are
          installed by its <span class="font-mono">Dockerfile</span>. Both are copied into the
          <span class="font-mono">sail-{{ project.php?.current }}/app</span> image when it builds,
          so edits take effect after a rebuild of
          <span class="font-mono">{{ project.php?.service ?? "the app service" }}</span
          >.
        </p>
      </template>
    </Modal>

    <LocalHttpsDialog
      v-model:open="httpsOpen"
      :project="project"
      :locked="locked"
      :focus="httpsFocus"
    />

    <Modal v-model:open="phpConfirmOpen" title="Switch PHP version">
      <div class="space-y-3">
        <p class="text-xs text-slate-500 dark:text-slate-400">
          Rebuilds <span class="font-mono">{{ project.php?.service }}</span> from the PHP
          {{ pendingPhp }} runtime: the build context and
          <span class="font-mono">sail-{{ pendingPhp }}/app</span> image tag move together, the
          image rebuilds without cache (several minutes on a first build), and the container is
          recreated if the project is running — then <span class="font-mono">php -v</span> is
          checked inside it.
        </p>
        <div class="flex justify-end gap-2">
          <Button variant="outline" @click="pendingPhp = null">Cancel</Button>
          <Button @click="switchPhp">Switch to PHP {{ pendingPhp }}</Button>
        </div>
      </div>
    </Modal>

    <Modal v-model:open="nodeConfirmOpen" title="Switch Node version">
      <div class="space-y-3">
        <p class="text-xs text-slate-500 dark:text-slate-400">
          Pins <span class="font-mono">NODE_VERSION: '{{ pendingNode }}'</span> in the compose build
          args (Sail's documented override), rebuilds
          <span class="font-mono">{{ project.php?.service }}</span> without cache — several minutes
          on a first build — and recreates the container if the project is running, then checks
          <span class="font-mono">node -v</span> inside it.
        </p>
        <div class="flex justify-end gap-2">
          <Button variant="outline" @click="pendingNode = null">Cancel</Button>
          <Button @click="switchNode">Switch to Node {{ pendingNode }}</Button>
        </div>
      </div>
    </Modal>

    <Modal
      v-model:open="commandDialogOpen"
      :title="editingCommand === null ? 'Add command' : `Edit ${editingCommand}`"
    >
      <div class="space-y-3">
        <p class="text-xs text-slate-500 dark:text-slate-400">
          Runs on your machine with the project directory as working directory. A leading
          <span class="font-mono">sail</span> resolves to
          <span class="font-mono">vendor/bin/sail</span>; no shell features (pipes, &&).
        </p>
        <label class="block text-xs text-slate-600 dark:text-slate-300">
          Name
          <Input v-model="newName" placeholder="dev" class="mt-1" />
        </label>
        <label class="block text-xs text-slate-600 dark:text-slate-300">
          Command
          <Input v-model="newCommand" placeholder="sail npm run dev" mono class="mt-1" />
        </label>
        <label class="block text-xs text-slate-600 dark:text-slate-300">
          Working directory <span class="text-slate-400">(optional)</span>
          <Input v-model="newCwd" placeholder="../frontend or /an/absolute/path" class="mt-1" />
        </label>
        <p v-if="newCwd.trim()" class="text-xs text-slate-400">
          Relative paths start at this project — so a sibling repo's dev server is
          <span class="font-mono">../frontend</span> + <span class="font-mono">npm run dev</span>.
          <span class="font-mono">sail</span> commands only work from the project root.
        </p>
        <Checkbox block v-model="newAuto" label="Run automatically when the project starts" />
        <template v-if="newAuto">
          <label
            v-if="waitableCommands.length"
            class="block text-xs text-slate-600 dark:text-slate-300"
          >
            Start it
            <Select v-model="newAfter" :options="afterOptions" class="mt-1" />
          </label>
          <p v-if="afterNotAuto" class="text-xs text-amber-700 dark:text-amber-300">
            <span class="font-mono">{{ newAfter }}</span> does not start with the project, so
            nothing will be waiting on — turn its auto-start on, or this command will never run by
            itself.
          </p>
          <p v-if="newAfter !== WITH_PROJECT" class="text-xs text-slate-400">
            Waits for <span class="font-mono">{{ newAfter }}</span> to finish starting — not to
            exit, which a dev server never does. Mast takes it as up when its
            <span class="font-mono">ready when</span> text appears, or, if it has none, when its
            output goes quiet.
          </p>
          <label class="block text-xs text-slate-600 dark:text-slate-300">
            Ready when it prints <span class="text-slate-400">(optional)</span>
            <Input v-model="newReadyWhen" placeholder="Server running on" mono class="mt-1" />
          </label>
          <p class="text-xs text-slate-400">
            How anything waiting on <span class="font-mono">{{ newName.trim() || "this" }}</span>
            knows it is up. Leave it blank and Mast waits for the output to settle instead, which is
            a guess — a good one for a server that prints a banner and quietens down.
          </p>
        </template>
        <Checkbox block v-model="newAutoRestart" label="Restart it if it dies" />
        <p v-if="newAutoRestart" class="text-xs text-slate-400">
          Any exit you didn't ask for relaunches it — what a queue worker or dev server wants. Rapid
          exits stop the loop instead of hammering the same failure.
        </p>
        <label class="block text-xs text-slate-600 dark:text-slate-300">
          Restart when files change <span class="text-slate-400">(optional)</span>
          <Input v-model="newRestartGlobs" placeholder="app/** config/**" mono class="mt-1" />
        </label>
        <p v-if="newRestartGlobs.trim()" class="text-xs text-slate-400">
          Space-separated glob patterns, relative to the working directory. A matching file change
          stops and relaunches the running command — a queue worker never sees new code until
          relaunched.
        </p>
        <p v-if="commandFormError" class="text-xs text-amber-700 dark:text-amber-300">
          {{ commandFormError }}
        </p>
        <div class="flex justify-end gap-2">
          <Button variant="outline" @click="commandDialogOpen = false">Cancel</Button>
          <Button
            :disabled="!newName.trim() || !newCommand.trim() || commandFormError !== null"
            @click="saveCommandForm"
          >
            {{ editingCommand === null ? "Add command" : "Save changes" }}
          </Button>
        </div>
      </div>
    </Modal>

    <EnvPanel v-model:open="showEnv" :project="project.id" />
  </div>
</template>
