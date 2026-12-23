<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import {
  ArrowLeft,
  ArrowRight,
  CircleStop,
  Ellipsis,
  Info,
  ListOrdered,
  Loader2,
  Moon,
  Network,
  Pencil,
  Play,
  ScrollText,
  SquareCode,
  Stethoscope,
  Trash2,
  TriangleAlert,
  Workflow,
  X,
} from "lucide-vue-next";
import {
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuPortal,
  DropdownMenuRoot,
  DropdownMenuTrigger,
} from "reka-ui";

import type { ProjectId, WorkspaceSummary } from "../bindings";
import { iconButtonClass, menuContentClass, menuItemClass } from "../lib/menu";
import { failureExcerpt, refLabel, sourceRef } from "../lib/memberOutput";
import { loadWorkspaceView, saveWorkspaceView, type WorkspaceView } from "../lib/prefs";
import { nativeLabel, statusDot } from "../lib/status";
import { formatBytes, formatCores, rollupByProject, rollupByWorkspace } from "../lib/usage";
import { fitNodeWidth, lineage, mapLayout, NODE_HEIGHT } from "../lib/workspaceMap";
import { type Readiness, readiness, readinessLabel, startSteps } from "../lib/workspaceOrder";
import { useEngineStore } from "../stores/engine";
import NetworkAttachDialog from "./NetworkAttachDialog.vue";
import RecentActivity from "./RecentActivity.vue";
import SnapshotsCard from "./SnapshotsCard.vue";
import AnsiText from "./ui/AnsiText.vue";
import Badge from "./ui/Badge.vue";
import Button from "./ui/Button.vue";
import Hint from "./ui/Hint.vue";
import OutlineRow from "./ui/OutlineRow.vue";
import Tooltip from "./ui/Tooltip.vue";

const { workspace } = defineProps<{ workspace: WorkspaceSummary }>();
const emit = defineEmits<{ edit: [] }>();
const store = useEngineStore();

const op = computed(() => store.operations[workspace.id]);
const opRunning = computed(() => op.value != null && op.value.terminal === null);

const memberProjects = computed(() =>
  workspace.members
    .map((m) => store.projects.find((p) => p.id === m.project))
    .filter((p) => p != null),
);

/// What this workspace is costing, or null when none of it is running.
const usage = computed(() => {
  const sample = store.latestUsage;
  if (!sample) return null;
  const total = rollupByWorkspace(sample, workspace);
  return total.memoryBytes > 0 ? total : null;
});

/// Aggregated health across every member's services (the M6 dashboard line).
const health = computed(() => {
  const services = memberProjects.value.flatMap((p) => p.services);
  return {
    total: services.length,
    running: services.filter((s) => s.state === "running").length,
    unhealthy: services.filter((s) => s.health === "unhealthy").length,
    starting: services.filter((s) => s.health === "starting").length,
  };
});

async function remove() {
  await store.run({ type: "removeWorkspace", id: workspace.id });
  if (!store.error) store.selection = { kind: "home" };
}

const attachOpen = ref(false);
const attachProject = ref<ProjectId | null>(null);

function openAttach(project: ProjectId) {
  attachProject.value = project;
  attachOpen.value = true;
}

function projectName(id: string): string {
  return store.projects.find((p) => p.id === id)?.name ?? id;
}

// The order Start walks, step by step; null when the dependencies form a
// cycle, which `graphError` already explains.
const steps = computed(() => startSteps(workspace.members));
const stepOf = (id: ProjectId) => (steps.value ?? []).findIndex((step) => step.includes(id));

const failedCount = computed(
  () => memberProjects.value.filter((p) => p.status === "failed").length,
);
const runningCount = computed(
  () => memberProjects.value.filter((p) => p.status === "running").length,
);

function memberState(id: ProjectId) {
  const project = store.projects.find((p) => p.id === id);
  return project
    ? { status: project.status, sleeping: project.hostApp?.phase === "sleeping" }
    : undefined;
}

function standing(id: ProjectId): Readiness {
  const member = workspace.members.find((m) => m.project === id);
  if (!member) return { kind: "stopped" };
  const starting = opRunning.value && op.value?.actionType === "startWorkspace";
  return readiness(member, workspace.members, memberState, starting);
}

const tone: Record<Readiness["kind"], string> = {
  ready: "text-emerald-600 dark:text-emerald-400",
  starting: "text-amber-600 dark:text-amber-400",
  waiting: "text-amber-600 dark:text-amber-400",
  partial: "text-orange-600 dark:text-orange-400",
  failed: "text-red-600 dark:text-red-400",
  blocked: "text-amber-600 dark:text-amber-400",
  sleeping: "text-sky-600 dark:text-sky-400",
  stopped: "text-slate-500 dark:text-slate-400",
};

const dot: Record<Readiness["kind"], string> = {
  ready: "bg-emerald-500",
  starting: "bg-amber-400",
  waiting: "bg-amber-400",
  partial: "bg-orange-400",
  failed: "bg-red-500",
  blocked: "bg-slate-300 dark:bg-slate-600",
  sleeping: "bg-sky-400",
  stopped: "bg-slate-300 dark:bg-slate-600",
};

/** In-workspace dependencies of one member. */
function needs(id: ProjectId): ProjectId[] {
  const ids = new Set(workspace.members.map((m) => m.project));
  const member = workspace.members.find((m) => m.project === id);
  return (member?.dependsOn ?? []).filter((d) => ids.has(d) && d !== id);
}

/** Members that list this one among their dependencies. */
function neededBy(id: ProjectId): ProjectId[] {
  return workspace.members.filter((m) => needs(m.project).includes(id)).map((m) => m.project);
}

function memberUsage(id: ProjectId) {
  const total = rollupByProject(store.latestUsage, id);
  return total.memoryBytes > 0 ? total : null;
}

/** What kind of project a member is, for the map's small print. */
function kindOf(id: ProjectId): string {
  const project = store.projects.find((p) => p.id === id);
  if (!project) return "";
  return nativeLabel(project.framework) ?? (project.isSail ? "Sail" : "Compose");
}

// One project at a time from here; the workspace's own run holds every
// member's lock, so these wait it out like the card's buttons do.
function canAct(id: ProjectId): boolean {
  return !store.readOnly && !opRunning.value && !store.hasRunningOp(id);
}

function isDown(id: ProjectId): boolean {
  return ["stopped", "failed"].includes(memberState(id)?.status ?? "stopped");
}

function startOrStop(id: ProjectId) {
  if (isDown(id)) {
    void store.runLifecycle(id, "start", { type: "startProject", id });
  } else {
    void store.runLifecycle(id, "stop", { type: "stopProject", id });
  }
}

function startWorkspace() {
  void store.runLifecycle(workspace.id, "start workspace", {
    type: "startWorkspace",
    id: workspace.id,
  });
}

/** The header's one word for the workspace, behind its dot. */
const statusText = computed(() => {
  if (opRunning.value) return op.value?.cancelling ? "Cancelling…" : `${op.value?.label ?? ""}…`;
  if (failedCount.value) return `${failedCount.value} failed`;
  return workspace.status.charAt(0).toUpperCase() + workspace.status.slice(1);
});

const canStartWorkspace = computed(
  () => !store.readOnly && workspace.graphError == null && store.busy === 0 && !opRunning.value,
);

// ── What a member said ────────────────────────────────────────────────────
// A workspace run keeps each member's lines apart; a member started on its
// own has its own operation. Whichever ran last is the one that explains
// where it stands now.

function memberLines(id: ProjectId): string[] {
  const fromRun = op.value?.members?.[projectName(id)];
  const own = store.operations[id];
  const runAt = fromRun?.length ? (op.value?.startedAt ?? 0) : -1;
  const ownAt = own?.lines.length ? own.startedAt : -1;
  if (ownAt > runAt && own) return own.lines.map((l) => l.line);
  return fromRun?.map((l) => l.line) ?? [];
}

function exitCode(id: ProjectId): string | null {
  const lines = memberLines(id);
  for (let i = lines.length - 1; i >= 0; i--) {
    const hit = /failed \(exit (\d+)\)/.exec(lines[i]!);
    if (hit) return hit[1]!;
  }
  return null;
}

/** The small print under a member on the map. */
function nodeSub(id: ProjectId): string {
  const live = memberUsage(id);
  if (live) return `${formatCores(live.cpuCores)} cores · ${formatBytes(live.memoryBytes)}`;
  const kind = kindOf(id);
  const r = standing(id);
  if (r.kind === "failed") {
    const code = exitCode(id);
    return code ? `${kind} · exit ${code}` : kind;
  }
  if (r.kind === "blocked") return `${kind} · not started`;
  return kind;
}

// ── Map / List ────────────────────────────────────────────────────────────

const viewOptions = [
  { value: "map", label: "Map", icon: Workflow },
  { value: "list", label: "List", icon: ListOrdered },
] as const;
const view = ref<WorkspaceView>(loadWorkspaceView());
function setView(next: WorkspaceView) {
  view.value = next;
  saveWorkspaceView(next);
}

// The map scales down to fit its pane, to a point: below that the type gets
// too small to read and the surface scrolls instead.
const mapBox = ref<HTMLElement | null>(null);
const mapRoom = ref(0);
watch(mapBox, (el, _, onCleanup) => {
  if (!el || typeof ResizeObserver === "undefined") return;
  const observer = new ResizeObserver(([entry]) => {
    if (entry) mapRoom.value = entry.contentRect.width;
  });
  observer.observe(el);
  onCleanup(() => observer.disconnect());
});
const layout = computed(() =>
  steps.value
    ? mapLayout(workspace.members, steps.value, fitNodeWidth(mapRoom.value, steps.value.length))
    : null,
);

// ── The inspector ─────────────────────────────────────────────────────────

const inspected = ref<ProjectId | null>(null);
const inspectedMember = computed(() =>
  inspected.value && workspace.members.some((m) => m.project === inspected.value)
    ? inspected.value
    : null,
);

function inspect(id: ProjectId) {
  inspected.value = inspected.value === id ? null : id;
  // The logs panel's Output follows the selection: this member's part of
  // the run, or all of it again.
  store.outputMember =
    inspected.value && op.value?.members?.[projectName(inspected.value)]?.length
      ? projectName(inspected.value)
      : null;
}

function clearInspected() {
  if (inspected.value) inspect(inspected.value);
}

onBeforeUnmount(() => {
  if (inspected.value) store.outputMember = null;
});

/** What the selected member needs and what needs it, all the way through:
 * the rest of the map fades so the chain reads on its own. */
const related = computed(() =>
  inspectedMember.value ? lineage(workspace.members, inspectedMember.value) : null,
);

function faded(id: ProjectId): boolean {
  const r = related.value;
  return r != null && !r.up.has(id) && !r.down.has(id);
}

function edgeFaded(from: ProjectId, to: ProjectId): boolean {
  const r = related.value;
  if (!r) return false;
  return !((r.up.has(from) && r.up.has(to)) || (r.down.has(from) && r.down.has(to)));
}

/** A line out of a member that did not come up: what it would have fed is
 * stuck behind it. */
function edgeBroken(from: ProjectId): boolean {
  const kind = standing(from).kind;
  return kind === "failed" || kind === "blocked";
}

const inspectedStanding = computed(() =>
  inspectedMember.value ? standing(inspectedMember.value) : null,
);

/** A piece of the inspector's sentence: plain words, or a member's name,
 * which is set in bold so the names stand out of the prose. */
type StoryPart = { text: string; name?: boolean };

/** "Failed to start. admin wasn't started." — what the selection means for
 * the rest of the workspace, in words. */
const story = computed((): StoryPart[] => {
  const id = inspectedMember.value;
  const r = inspectedStanding.value;
  if (!id || !r) return [];
  const say = (text: string): StoryPart => ({ text });
  const named = (ids: ProjectId[]): StoryPart[] =>
    ids.flatMap((d, i) => [...(i ? [say(", ")] : []), { text: projectName(d), name: true }]);
  const are = (ids: ProjectId[], one: string, many: string) => (ids.length === 1 ? one : many);
  switch (r.kind) {
    case "failed": {
      const down = [...lineage(workspace.members, id).down].filter((d) => d !== id);
      const blocked = down.filter((d) => standing(d).kind === "blocked");
      const asleep = down.filter((d) => standing(d).kind === "sleeping");
      return [
        say("Failed to start."),
        ...(blocked.length
          ? [say(" "), ...named(blocked), say(` ${are(blocked, "wasn't", "weren't")} started.`)]
          : []),
        ...(asleep.length
          ? [
              say(" "),
              ...named(asleep),
              say(` ${are(asleep, "is asleep and also needs", "are asleep and also need")} it.`),
            ]
          : []),
      ];
    }
    case "blocked":
      return [say("Not started: it needs "), ...named(r.by), say(", which failed.")];
    case "waiting":
      return r.on.length
        ? [say("Starts once "), ...named(r.on), say(` ${are(r.on, "is", "are")} ready.`)]
        : [say("Starts next.")];
    case "starting":
      return [say("Starting. What needs it waits until it is ready.")];
    case "ready":
      return [say("Running and ready.")];
    case "partial":
      return [say("Partly up: some of its services are not running.")];
    case "sleeping":
      return [say("Asleep. It wakes on its next request.")];
    case "stopped":
      return [say("Stopped.")];
  }
  return [];
});

/** The map's shorter word for where a member stands: a node has room for
 * about twenty characters. */
function nodeLabel(r: Readiness): string {
  const names = (ids: ProjectId[]) => ids.map(projectName).join(", ");
  switch (r.kind) {
    case "blocked":
      return `Waits on ${names(r.by)}`;
    case "sleeping":
      return "Asleep · wakes on request";
    case "starting":
      return "Starting…";
    default:
      return readinessLabel(r, projectName);
  }
}

/** Members that did not come up, for the problem line's way in. */
const failedMembers = computed(() =>
  workspace.members.map((m) => m.project).filter((id) => standing(id).kind === "failed"),
);

const mapScale = computed(() => {
  const width = layout.value?.width ?? 0;
  if (!width || !mapRoom.value) return 1;
  return Math.max(0.75, Math.min(1, mapRoom.value / width));
});

const excerpt = computed(() => {
  const id = inspectedMember.value;
  if (!id || inspectedStanding.value?.kind !== "failed") return [];
  const lines = memberLines(id);
  if (lines.length) return failureExcerpt(lines);
  const error = store.operations[id]?.error;
  return error ? [error] : [];
});

const fileRef = computed(() => {
  const id = inspectedMember.value;
  if (!id || inspectedStanding.value?.kind !== "failed") return null;
  return sourceRef(memberLines(id));
});

function openFile(file: string, line: number | null) {
  if (!inspectedMember.value) return;
  void store.run({ type: "openProjectFile", id: inspectedMember.value, file, line });
}

function diagnose(id: ProjectId) {
  store.selection = { kind: "diagnose", project: id };
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape" && inspected.value) {
    event.preventDefault();
    clearInspected();
  }
}
</script>

<template>
  <!-- The workbench again: the workspace drawn as a map (or its start
       order as a list), whatever is selected on the right, and the run's
       output underneath in the logs panel. -->
  <div class="@container flex min-h-0 flex-1 flex-col" @keydown="onKeydown">
    <header
      class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 border-b border-slate-200 px-5 pt-4 pb-3 dark:border-slate-800"
    >
      <div class="min-w-0 flex-1 basis-80">
        <div class="flex items-center gap-2 overflow-hidden">
          <!-- A dot, not a chip: the header has little room, and the counts
               are on the line below. -->
          <Tooltip :text="statusText">
            <span
              class="flex w-3 shrink-0 items-center justify-center"
              role="img"
              :aria-label="statusText"
            >
              <Loader2 v-if="opRunning" class="h-3 w-3 animate-spin text-amber-500" />
              <span
                v-else
                class="h-2 w-2 rounded-full"
                :class="failedCount ? 'bg-red-500' : statusDot[workspace.status]"
              />
            </span>
          </Tooltip>
          <h1 class="truncate text-lg font-bold tracking-tight text-slate-900 dark:text-slate-100">
            {{ workspace.name }}
          </h1>
          <Hint
            text="A workspace groups projects that belong together. Start brings them up in dependency order, waiting for each project to be genuinely ready (healthchecks, then Laravel's /up) before what needs it starts; Stop all shuts down in reverse."
          />
        </div>
        <p class="mt-1 flex min-w-0 items-center gap-1.5 text-xs text-slate-400">
          {{ workspace.members.length }}
          {{ workspace.members.length === 1 ? "project" : "projects" }}
          <template v-if="memberProjects.length"> · {{ runningCount }} running </template>
          <span v-if="failedCount" class="text-red-600 dark:text-red-400">
            · {{ failedCount }} failed
          </span>
          <template v-if="steps && steps.length">
            · {{ steps.length }} start {{ steps.length === 1 ? "step" : "steps" }}
          </template>
        </p>
      </div>

      <div v-if="!store.readOnly" class="flex shrink-0 items-center gap-1.5">
        <Button
          v-if="opRunning"
          variant="destructive"
          size="sm"
          :disabled="op?.cancelling"
          @click="store.cancelLifecycle(workspace.id)"
        >
          <X class="h-3.5 w-3.5" /> {{ op?.cancelling ? "Cancelling…" : "Cancel" }}
        </Button>
        <template v-else>
          <Tooltip v-if="workspace.status !== 'running'" text="Start the workspace, step by step">
            <Button
              variant="outline"
              size="icon"
              aria-label="Start workspace"
              :disabled="!canStartWorkspace"
              @click="startWorkspace"
            >
              <Play class="h-3.5 w-3.5" />
            </Button>
          </Tooltip>
          <Tooltip
            v-if="workspace.status !== 'stopped'"
            text="Stop every project, in reverse order"
          >
            <Button
              variant="outline"
              size="icon"
              aria-label="Stop all"
              :disabled="store.busy > 0"
              @click="
                store.runLifecycle(workspace.id, 'stop workspace', {
                  type: 'stopWorkspace',
                  id: workspace.id,
                })
              "
            >
              <CircleStop class="h-3.5 w-3.5 text-red-600 dark:text-red-400" />
            </Button>
          </Tooltip>
          <Tooltip text="Edit members and dependencies">
            <Button variant="ghost" size="icon" aria-label="Edit" @click="emit('edit')">
              <Pencil class="h-3.5 w-3.5" />
            </Button>
          </Tooltip>
          <DropdownMenuRoot>
            <DropdownMenuTrigger as-child>
              <Button variant="ghost" size="icon" aria-label="More actions">
                <Ellipsis class="h-4 w-4" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuPortal>
              <DropdownMenuContent :class="menuContentClass" :side-offset="4" align="end">
                <DropdownMenuItem :class="menuItemClass" class="items-start" @select="remove">
                  <Trash2 class="mt-0.5 h-3.5 w-3.5 shrink-0 text-slate-400" />
                  <span class="max-w-64">
                    Remove workspace
                    <span class="block text-[11px] text-slate-400">
                      Its projects stay in Mast, and nothing on disk changes.
                    </span>
                  </span>
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenuPortal>
          </DropdownMenuRoot>
        </template>
      </div>
    </header>

    <div class="flex min-h-0 flex-1 flex-col overflow-y-auto @3xl:flex-row @3xl:overflow-hidden">
      <!-- The map or the list. Hidden in a narrow window while a member is
           open in the inspector, which then has the width to itself. -->
      <div
        class="flex min-w-0 flex-col gap-3 px-5 py-3 @3xl:flex-1 @3xl:overflow-y-auto"
        :class="inspectedMember ? 'hidden @3xl:flex' : ''"
      >
        <!-- What needs you, first. Each line is there only while it is true. -->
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
                {{ op.cancelling ? " cancelling…" : " running…" }}</template
              >
              <template v-else-if="op.terminal === 'cancelled'"> cancelled</template>
              <template v-else> failed: {{ op.error }}</template>
            </span>
          </p>
          <div v-if="!opRunning" class="mt-1.5 flex flex-wrap items-center gap-1 pl-4">
            <Button
              v-for="id in failedMembers.filter((m) => m !== inspectedMember)"
              :key="id"
              variant="ghost"
              size="sm"
              @click="inspect(id)"
            >
              <ArrowRight class="h-3.5 w-3.5" /> Show {{ projectName(id) }}
            </Button>
            <Button variant="ghost" size="sm" @click="store.showOutput()">
              <ScrollText class="h-3.5 w-3.5" /> Show the output
            </Button>
          </div>
        </div>
        <p
          v-if="workspace.graphError"
          class="flex items-start gap-2 rounded-lg bg-red-50 px-3 py-2 text-xs text-red-800 dark:bg-red-950/40 dark:text-red-200"
        >
          <TriangleAlert class="mt-0.5 h-3.5 w-3.5 shrink-0" />
          {{ workspace.graphError }} — use Edit to untangle the dependencies.
        </p>
        <p
          v-for="warning in workspace.warnings"
          :key="warning"
          class="flex items-start gap-2 rounded-lg bg-amber-50 px-3 py-2 text-xs text-amber-800 dark:bg-amber-950/40 dark:text-amber-200"
        >
          <TriangleAlert class="mt-0.5 h-3.5 w-3.5 shrink-0" />
          {{ warning }}
        </p>

        <p
          v-if="!workspace.members.length"
          class="py-8 text-center text-xs text-slate-500 dark:text-slate-400"
        >
          No projects in this workspace yet. Use Edit to add some.
        </p>

        <template v-else>
          <div class="flex items-center gap-3">
            <div
              v-if="layout"
              class="flex h-7 items-center gap-0.5 rounded-md bg-slate-100 p-0.5 text-xs dark:bg-slate-800/70"
              role="radiogroup"
              aria-label="View"
            >
              <button
                v-for="option in viewOptions"
                :key="option.value"
                type="button"
                role="radio"
                :aria-checked="view === option.value"
                class="flex h-full items-center gap-1.5 rounded px-2 focus-visible:outline-2 focus-visible:outline-slate-400"
                :class="
                  view === option.value
                    ? 'bg-white text-slate-900 shadow-xs dark:bg-slate-950 dark:text-slate-100'
                    : 'text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200'
                "
                @click="setView(option.value)"
              >
                <component :is="option.icon" class="h-3.5 w-3.5" />
                {{ option.label }}
              </button>
            </div>
            <span class="ml-auto truncate text-[11px] text-slate-400">
              <template v-if="layout && view === 'map'">
                Starts left to right. A step's projects start together.
              </template>
              <template v-else>Starts top to bottom. A step's projects start together.</template>
            </span>
          </div>

          <!-- The map: a plain surface, steps as columns, a line from each
               member to what needs it. Clicking the surface clears the
               selection. -->
          <div
            v-if="layout && view === 'map'"
            ref="mapBox"
            class="flex min-h-0 flex-1 overflow-auto rounded-xl bg-slate-100/70 p-4 dark:bg-slate-900/50"
            @click.self="clearInspected"
          >
            <div
              class="relative m-auto shrink-0"
              :style="{
                width: `${layout.width * mapScale}px`,
                height: `${layout.height * mapScale}px`,
              }"
              @click.self="clearInspected"
            >
              <div
                class="absolute top-0 left-0 origin-top-left"
                :style="{
                  width: `${layout.width}px`,
                  height: `${layout.height}px`,
                  transform: mapScale < 1 ? `scale(${mapScale})` : undefined,
                }"
                @click.self="clearInspected"
              >
                <span
                  v-for="(x, index) in layout.columns"
                  :key="index"
                  class="absolute top-0 text-[10px] font-semibold tracking-wide text-slate-400 uppercase"
                  :style="{ left: `${x}px` }"
                >
                  Step {{ index + 1 }}
                </span>
                <svg
                  class="pointer-events-none absolute inset-0 overflow-visible"
                  :width="layout.width"
                  :height="layout.height"
                  aria-hidden="true"
                >
                  <path
                    v-for="edge in layout.edges"
                    :key="`${edge.from}>${edge.to}`"
                    :d="edge.path"
                    fill="none"
                    stroke-width="1.5"
                    class="transition-opacity"
                    :class="[
                      edgeBroken(edge.from)
                        ? 'stroke-red-400/80 dark:stroke-red-800'
                        : 'stroke-slate-300 dark:stroke-slate-700',
                      edgeFaded(edge.from, edge.to) ? 'opacity-25' : '',
                    ]"
                    :stroke-dasharray="edgeBroken(edge.from) ? '4 4' : undefined"
                  />
                </svg>
                <div
                  v-for="node in layout.nodes"
                  :key="node.id"
                  role="button"
                  tabindex="0"
                  class="absolute flex cursor-pointer flex-col justify-center rounded-xl pr-1.5 pl-3 text-left transition-opacity outline-none focus-visible:ring-2 focus-visible:ring-slate-400"
                  :class="[
                    standing(node.id).kind === 'blocked'
                      ? 'border border-dashed border-slate-300 bg-slate-50/60 dark:border-slate-700 dark:bg-transparent'
                      : 'bg-white shadow-xs dark:bg-slate-800/80',
                    standing(node.id).kind === 'failed' && inspectedMember !== node.id
                      ? 'ring-1 ring-red-300 dark:ring-red-900'
                      : '',
                    inspectedMember === node.id ? 'ring-2 ring-slate-900 dark:ring-slate-100' : '',
                    faded(node.id) ? 'opacity-40' : '',
                  ]"
                  :style="{
                    left: `${node.x}px`,
                    top: `${node.y}px`,
                    width: `${layout.nodeWidth}px`,
                    height: `${NODE_HEIGHT}px`,
                  }"
                  :aria-pressed="inspectedMember === node.id"
                  @click="inspect(node.id)"
                  @keydown.enter.self.prevent="inspect(node.id)"
                  @keydown.space.self.prevent="inspect(node.id)"
                >
                  <span class="flex min-w-0 items-center gap-1.5">
                    <span class="flex w-3 shrink-0 items-center justify-center">
                      <Loader2
                        v-if="store.hasRunningOp(node.id) || standing(node.id).kind === 'starting'"
                        class="h-3 w-3 animate-spin text-amber-500"
                      />
                      <Moon
                        v-else-if="standing(node.id).kind === 'sleeping'"
                        class="h-3 w-3 text-sky-500"
                      />
                      <span
                        v-else
                        class="h-2 w-2 rounded-full"
                        :class="dot[standing(node.id).kind]"
                      />
                    </span>
                    <span
                      class="min-w-0 flex-1 truncate text-[13px] font-semibold text-slate-800 dark:text-slate-100"
                    >
                      {{ projectName(node.id) }}
                    </span>
                    <!-- Quick start or stop without leaving the map. -->
                    <Tooltip
                      v-if="!store.readOnly"
                      :text="
                        isDown(node.id)
                          ? `Start ${projectName(node.id)}`
                          : `Stop ${projectName(node.id)}`
                      "
                    >
                      <Button
                        variant="ghost"
                        size="iconSm"
                        class="shrink-0"
                        :disabled="!canAct(node.id)"
                        :aria-label="
                          isDown(node.id)
                            ? `Start ${projectName(node.id)}`
                            : `Stop ${projectName(node.id)}`
                        "
                        @click.stop="startOrStop(node.id)"
                        @keydown.stop
                      >
                        <Play v-if="isDown(node.id)" class="h-3.5 w-3.5" />
                        <CircleStop v-else class="h-3.5 w-3.5 text-red-600 dark:text-red-400" />
                      </Button>
                    </Tooltip>
                  </span>
                  <span class="truncate pr-1.5 text-[11px]" :class="tone[standing(node.id).kind]">
                    {{ nodeLabel(standing(node.id)) }}
                  </span>
                  <span class="truncate pr-1.5 font-mono text-[10px] text-slate-400">
                    {{ nodeSub(node.id) }}
                  </span>
                </div>
              </div>
            </div>
          </div>

          <!-- The list: the same order, one step under another. -->
          <ol v-else class="space-y-3">
            <li
              v-for="(step, index) in steps ?? [workspace.members.map((m) => m.project)]"
              :key="index"
            >
              <p
                v-if="steps && steps.length > 1"
                class="px-2.5 pb-1 text-[10px] font-semibold tracking-wide text-slate-400 uppercase"
              >
                Step {{ index + 1 }}
              </p>
              <OutlineRow
                v-for="id in step"
                :key="id"
                :name="projectName(id)"
                :selected="inspectedMember === id"
                @select="inspect(id)"
              >
                <template #icon>
                  <Loader2
                    v-if="store.hasRunningOp(id) || standing(id).kind === 'starting'"
                    class="h-3.5 w-3.5 animate-spin text-amber-500"
                  />
                  <Moon
                    v-else-if="standing(id).kind === 'sleeping'"
                    class="h-3.5 w-3.5 text-sky-500"
                  />
                  <span v-else class="h-2 w-2 rounded-full" :class="dot[standing(id).kind]" />
                </template>
                <template #sub>
                  <span :class="tone[standing(id).kind]">{{
                    readinessLabel(standing(id), projectName)
                  }}</span>
                  <template v-if="needs(id).length">
                    · after {{ needs(id).map(projectName).join(", ") }}</template
                  >
                </template>
                <template #meta>
                  <span
                    v-if="memberUsage(id)"
                    class="shrink-0 font-mono text-[11px] text-slate-500 tabular-nums dark:text-slate-400"
                  >
                    {{ formatCores(memberUsage(id)!.cpuCores) }} cores ·
                    {{ formatBytes(memberUsage(id)!.memoryBytes) }}
                  </span>
                </template>
                <!-- Always there, not only on hover: the row shows what it can
                     do. Greyed while something else holds the project, so the
                     list does not shift as runs come and go. -->
                <template v-if="!store.readOnly" #actions>
                  <Tooltip
                    :text="isDown(id) ? `Start ${projectName(id)}` : `Stop ${projectName(id)}`"
                  >
                    <Button
                      variant="ghost"
                      size="icon"
                      :disabled="!canAct(id)"
                      :aria-label="
                        isDown(id) ? `Start ${projectName(id)}` : `Stop ${projectName(id)}`
                      "
                      @click="startOrStop(id)"
                    >
                      <Play v-if="isDown(id)" class="h-3.5 w-3.5" />
                      <CircleStop v-else class="h-3.5 w-3.5 text-red-600 dark:text-red-400" />
                    </Button>
                  </Tooltip>
                </template>
              </OutlineRow>
            </li>
          </ol>
        </template>
      </div>

      <!-- The inspector: the selected member, or the workspace as a whole. -->
      <aside
        class="shrink-0 space-y-4 border-t border-slate-200 bg-slate-50/70 p-4 text-xs @3xl:w-80 @3xl:overflow-y-auto @3xl:border-t-0 @3xl:border-l dark:border-slate-800 dark:bg-slate-900/40"
      >
        <button
          v-if="inspectedMember"
          type="button"
          class="flex items-center gap-1 text-slate-500 hover:text-slate-800 @3xl:hidden dark:text-slate-400 dark:hover:text-slate-200"
          @click="clearInspected"
        >
          <ArrowLeft class="h-3.5 w-3.5" /> Back to {{ workspace.name }}
        </button>

        <template v-if="inspectedMember && inspectedStanding">
          <div class="flex items-center gap-2">
            <span class="flex w-3 shrink-0 items-center justify-center">
              <Moon v-if="inspectedStanding.kind === 'sleeping'" class="h-3 w-3 text-sky-500" />
              <span v-else class="h-2 w-2 rounded-full" :class="dot[inspectedStanding.kind]" />
            </span>
            <p class="min-w-0 truncate text-sm font-semibold text-slate-900 dark:text-slate-100">
              {{ projectName(inspectedMember) }}
            </p>
            <Badge v-if="stepOf(inspectedMember) >= 0" variant="outline" class="shrink-0">
              Step {{ stepOf(inspectedMember) + 1 }}
            </Badge>
            <span class="ml-auto flex shrink-0 items-center">
              <Tooltip
                v-if="!store.readOnly"
                :text="
                  isDown(inspectedMember)
                    ? `Start ${projectName(inspectedMember)}`
                    : `Stop ${projectName(inspectedMember)}`
                "
              >
                <Button
                  variant="ghost"
                  size="iconSm"
                  :disabled="!canAct(inspectedMember)"
                  :aria-label="isDown(inspectedMember) ? 'Start' : 'Stop'"
                  @click="startOrStop(inspectedMember)"
                >
                  <Play v-if="isDown(inspectedMember)" class="h-3.5 w-3.5" />
                  <CircleStop v-else class="h-3.5 w-3.5 text-red-600 dark:text-red-400" />
                </Button>
              </Tooltip>
              <Tooltip v-if="memberLines(inspectedMember).length" text="Its part of the output">
                <Button
                  variant="ghost"
                  size="iconSm"
                  aria-label="Its output"
                  @click="store.showMemberOutput(projectName(inspectedMember))"
                >
                  <ScrollText class="h-3.5 w-3.5" />
                </Button>
              </Tooltip>
              <Tooltip :text="`Open ${projectName(inspectedMember)}`">
                <Button
                  variant="ghost"
                  size="iconSm"
                  aria-label="Open project"
                  @click="store.selection = { kind: 'project', id: inspectedMember }"
                >
                  <ArrowRight class="h-3.5 w-3.5" />
                </Button>
              </Tooltip>
            </span>
            <button
              type="button"
              :class="iconButtonClass"
              aria-label="Close"
              @click="clearInspected"
            >
              <X class="h-3.5 w-3.5" />
            </button>
          </div>

          <p class="text-[13px] leading-relaxed text-slate-600 dark:text-slate-300">
            <template v-for="(part, i) in story" :key="i">
              <span v-if="part.name" class="font-medium text-slate-900 dark:text-slate-100">{{
                part.text
              }}</span>
              <template v-else>{{ part.text }}</template>
            </template>
          </p>

          <div
            v-if="excerpt.length"
            class="overflow-x-auto rounded-lg bg-white px-3 py-2 font-mono text-[11px] leading-5 text-red-700 dark:bg-slate-950 dark:text-red-300"
          >
            <p v-for="(line, i) in excerpt" :key="i" class="whitespace-pre">
              <AnsiText :text="line" file-links @open-file="openFile" />
            </p>
          </div>

          <!-- What to do about a failure: the way into the code, then the
               retry. Everything else is an icon in the title row above. -->
          <div
            v-if="inspectedStanding.kind === 'failed' || inspectedStanding.kind === 'blocked'"
            class="flex flex-col gap-1.5"
          >
            <Button v-if="fileRef" @click="openFile(fileRef.file, fileRef.line)">
              <SquareCode class="h-3.5 w-3.5" /> Open {{ refLabel(fileRef) }}
            </Button>
            <Button
              v-if="!store.readOnly"
              :variant="fileRef ? 'outline' : 'default'"
              :disabled="!canStartWorkspace"
              @click="startWorkspace"
            >
              <Play class="h-3.5 w-3.5" /> Start workspace again
            </Button>
            <Button
              v-if="inspectedStanding.kind === 'failed'"
              variant="ghost"
              @click="diagnose(inspectedMember)"
            >
              <Stethoscope class="h-3.5 w-3.5" /> Diagnose
            </Button>
            <p class="text-[11px] leading-relaxed text-slate-400">
              Running members are left as they are. Sleeping ones are woken.
            </p>
          </div>

          <div class="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-2">
            <span class="text-slate-500 dark:text-slate-400">Needs</span>
            <span v-if="needs(inspectedMember).length" class="flex flex-wrap gap-x-3 gap-y-1">
              <button
                v-for="dep in needs(inspectedMember)"
                :key="dep"
                type="button"
                class="flex items-center gap-1.5 hover:underline"
                @click="inspect(dep)"
              >
                <span class="h-1.5 w-1.5 rounded-full" :class="dot[standing(dep).kind]" />
                {{ projectName(dep) }}
              </button>
            </span>
            <span v-else class="text-slate-400">nothing — starts first</span>
            <span class="text-slate-500 dark:text-slate-400">Needed by</span>
            <span v-if="neededBy(inspectedMember).length" class="flex flex-wrap gap-x-3 gap-y-1">
              <button
                v-for="dep in neededBy(inspectedMember)"
                :key="dep"
                type="button"
                class="flex items-center gap-1.5 hover:underline"
                @click="inspect(dep)"
              >
                <span class="h-1.5 w-1.5 rounded-full" :class="dot[standing(dep).kind]" />
                {{ projectName(dep) }}
              </button>
            </span>
            <span v-else class="text-slate-400">nothing</span>
            <template v-if="memberUsage(inspectedMember)">
              <span class="text-slate-500 dark:text-slate-400">Using</span>
              <span class="font-mono">
                {{ formatCores(memberUsage(inspectedMember)!.cpuCores) }} cores ·
                {{ formatBytes(memberUsage(inspectedMember)!.memoryBytes) }}
              </span>
            </template>
            <span class="text-slate-500 dark:text-slate-400">Open</span>
            <button
              type="button"
              class="flex items-center gap-1 text-left font-medium text-slate-800 hover:underline dark:text-slate-100"
              @click="store.selection = { kind: 'project', id: inspectedMember }"
            >
              {{ projectName(inspectedMember) }}
              <ArrowRight class="h-3 w-3 text-slate-400" />
            </button>
          </div>
        </template>

        <!-- Nothing selected: the workspace as a whole, then the pieces its
             members share, then what Mast last did to them. -->
        <template v-else>
          <p class="text-[11px] font-semibold tracking-wide text-slate-400 uppercase">Overview</p>
          <div class="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-2">
            <span class="text-slate-500 dark:text-slate-400">Projects</span>
            <span>
              {{ runningCount }} of {{ memberProjects.length }} running
              <span v-if="failedCount" class="text-red-600 dark:text-red-400">
                · {{ failedCount }} failed
              </span>
            </span>
            <span class="text-slate-500 dark:text-slate-400">Services</span>
            <span>
              {{ health.running }} of {{ health.total }} up
              <span v-if="health.unhealthy" class="text-red-600 dark:text-red-400">
                · {{ health.unhealthy }} unhealthy
              </span>
              <span v-else-if="health.starting" class="text-slate-400">
                · {{ health.starting }} checking
              </span>
            </span>
            <span class="text-slate-500 dark:text-slate-400">CPU</span>
            <button
              type="button"
              class="text-left font-mono disabled:cursor-default"
              :disabled="!usage"
              @click="store.showResources()"
            >
              <template v-if="usage">{{ formatCores(usage.cpuCores) }} cores</template>
              <span v-else class="font-sans text-slate-400">nothing running</span>
            </button>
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
          </div>

          <div v-if="workspace.members.length">
            <p class="flex items-center gap-1.5 font-medium text-slate-600 dark:text-slate-300">
              <Network class="h-3.5 w-3.5 text-slate-400" /> Shared network
              <Hint
                text="Mast creates one docker network for this workspace so containers from different member projects can talk to each other by service name (e.g. the api project reaching this project's redis). Click a member to preview the compose change that attaches its services — nothing is written without your ok."
              />
            </p>
            <div class="mt-2 flex flex-wrap gap-1.5">
              <Button
                v-for="member in workspace.members"
                :key="member.project"
                variant="outline"
                size="sm"
                :disabled="store.readOnly"
                @click="openAttach(member.project)"
              >
                {{ projectName(member.project) }}
              </Button>
            </div>
          </div>

          <SnapshotsCard :workspace="workspace.id" bare />

          <RecentActivity :projects="workspace.members.map((m) => m.project)" :limit="6" bare />
          <p
            v-if="workspace.members.length"
            class="flex items-center gap-1.5 text-[11px] text-slate-400"
          >
            <Info class="h-3 w-3" /> Select a member for its details.
          </p>
        </template>
      </aside>
    </div>

    <NetworkAttachDialog
      v-model:open="attachOpen"
      :workspace="workspace.id"
      :project="attachProject"
    />
  </div>
</template>
