<script setup lang="ts">
// Built on the vendored shadcn-vue sidebar menu primitives (ui/Sidebar*.vue).
// The shell stays hand-rolled: shadcn's `SidebarProvider` drives width from a
// CSS variable with fixed expanded/collapsed states, which cannot express the
// drag-to-resize this panel has — and its offcanvas mobile drawer is dead
// weight in a desktop window.
import { computed, onBeforeUnmount, ref, watch } from "vue";
import {
  Activity,
  Bot,
  Boxes,
  ChevronRight,
  CircleStop,
  Folder,
  Home,
  Loader2,
  Moon,
  Play,
  Plus,
  Search,
} from "lucide-vue-next";

import type { ProjectStatus, WorkspaceSummary } from "../bindings";
import { overview as agentOverview } from "../lib/agents";
import { sidebarMode, sidebarWidth } from "../lib/layout";
import {
  loadSidebarCollapsed,
  loadSidebarWidth,
  saveSidebarCollapsed,
  saveSidebarWidth,
} from "../lib/prefs";
import { statusDot } from "../lib/status";
import { useViewport } from "../lib/viewport";
import { useEngineStore } from "../stores/engine";
import ProjectContextMenu from "./ProjectContextMenu.vue";
import WorkspaceContextMenu from "./WorkspaceContextMenu.vue";
import SidebarGroup from "./ui/SidebarGroup.vue";
import SidebarGroupAction from "./ui/SidebarGroupAction.vue";
import SidebarGroupLabel from "./ui/SidebarGroupLabel.vue";
import SidebarMenu from "./ui/SidebarMenu.vue";
import SidebarMenuAction from "./ui/SidebarMenuAction.vue";
import SidebarMenuBadge from "./ui/SidebarMenuBadge.vue";
import SidebarMenuButton from "./ui/SidebarMenuButton.vue";
import SidebarMenuItem from "./ui/SidebarMenuItem.vue";
import SidebarMenuSub from "./ui/SidebarMenuSub.vue";
import Tooltip from "./ui/Tooltip.vue";

const emit = defineEmits<{
  newWorkspace: [];
  editWorkspace: [ws: WorkspaceSummary];
}>();
const store = useEngineStore();

// What the user last dragged the panel to. Held separately from what gets
// rendered: a window too narrow for this width borrows some back for the
// duration, and hands it straight back when the window grows again. Writing
// the borrowed value into `width` would make that loss permanent — which is
// what a tiling manager would do to it several times an evening.
const width = ref(loadSidebarWidth());
const viewport = useViewport();

/** Too narrow to dock a sidebar and a readable content pane side by side, so
 * the sidebar lays over the content instead of taking room from it. */
const floating = computed(() => sidebarMode(viewport.width.value) === "overlay");
const renderedWidth = computed(() => sidebarWidth(width.value, viewport.width.value));
const visible = computed(() => (floating.value ? store.sidebarOverlay : store.sidebarOpen));

// A floating sidebar is a glance, not a place: picking something out of it has
// answered the question it was opened to answer, and leaving it over the
// content would hide the very thing that was just selected.
watch(
  () => store.selection,
  () => {
    if (floating.value) store.setSidebarOverlay(false);
  },
);

// Widening the window past the threshold docks the sidebar again. Drop the
// floating flag on the way through, or it stays armed and the next narrow
// window opens with the sidebar already over the content.
watch(floating, (isFloating) => {
  if (!isFloating) store.setSidebarOverlay(false);
});

const dragging = ref(false);

function startDrag(event: MouseEvent) {
  dragging.value = true;
  event.preventDefault();
  const move = (e: MouseEvent) => {
    if (!dragging.value) return;
    // Clamped against the live window, not just the stored range: the handle
    // must not be able to drag the content pane out of existence.
    width.value = sidebarWidth(e.clientX, viewport.width.value);
  };
  const up = () => {
    dragging.value = false;
    saveSidebarWidth(width.value);
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", up);
  };
  window.addEventListener("mousemove", move);
  window.addEventListener("mouseup", up);
}

onBeforeUnmount(() => {
  dragging.value = false;
});

function isSelected(kind: string, id?: string): boolean {
  const sel = store.selection;
  if (sel.kind !== kind) return false;
  if (kind === "home" || kind === "agents" || kind === "diagnose") return true;
  return "id" in sel && sel.id === id;
}

// The Agents item says when there is something to look at: amber with how
// many things are left running that nothing live is using, otherwise how
// many agent sessions are working right now.
const agents = computed(() => agentOverview(store.projects));

function projectName(id: string): string {
  return store.projects.find((p) => p.id === id)?.name ?? id;
}

function projectStatus(id: string): ProjectStatus {
  return store.projects.find((p) => p.id === id)?.status ?? "stopped";
}

/** A host app asleep under idle suspension wakes on its next request: worth
 * telling apart from stopped, which needs someone to start it. */
function isSleeping(id: string): boolean {
  return store.projects.find((p) => p.id === id)?.hostApp?.phase === "sleeping";
}

/** Projects that failed or came up partly — what a diagnostics run is for. */
const troubled = computed(() =>
  store.projects.filter((p) => p.status === "failed" || p.status === "degraded"),
);

function runningCount(ws: WorkspaceSummary): number {
  return ws.members.filter((m) => projectStatus(m.project) === "running").length;
}

/** Quiet while everything is fine; coloured only when the workspace needs a
 * look, so a healthy sidebar does not compete with an unhealthy one. */
const workspaceCountClass: Record<WorkspaceSummary["status"], string> = {
  running: "text-slate-400 dark:text-slate-500",
  stopped: "text-slate-400 dark:text-slate-500",
  starting: "text-amber-600 dark:text-amber-400",
  degraded: "text-orange-600 dark:text-orange-400",
  failed: "text-red-600 dark:text-red-400",
};

/** The workspaces a project belongs to. One shared by several shows under
 * each of them, and once in All projects marked as shared. */
function homesOf(id: string): WorkspaceSummary[] {
  return store.workspaces.filter((ws) => ws.members.some((m) => m.project === id));
}

function toggleWorkspace(ws: WorkspaceSummary) {
  if (ws.status === "running") {
    void store.runLifecycle(ws.id, "stop workspace", { type: "stopWorkspace", id: ws.id });
  } else {
    void store.runLifecycle(ws.id, "start workspace", { type: "startWorkspace", id: ws.id });
  }
}

function loadingLabel(id: string): string {
  if (!store.hasRunningOp(id)) return "Starting";
  const operation = store.operations[id];
  return operation.cancelling ? "Cancelling" : operation.label;
}

// --- filter: type-to-narrow, offered whenever there is anything to narrow.
const filter = ref("");
const filterable = computed(() => store.projects.length > 0);
const needle = computed(() => (filterable.value ? filter.value.trim().toLowerCase() : ""));
const visibleProjects = computed(() => {
  if (!needle.value) return store.projects;
  return store.projects.filter((p) => p.name.toLowerCase().includes(needle.value));
});
/** A workspace stays while its own name or any member's matches. */
const visibleWorkspaces = computed(() => {
  if (!needle.value) return store.workspaces;
  return store.workspaces.filter(
    (ws) =>
      ws.name.toLowerCase().includes(needle.value) ||
      ws.members.some((m) => projectName(m.project).toLowerCase().includes(needle.value)),
  );
});

// --- collapse: sections and single workspaces fold shut and stay that way
// across restarts. A live filter overrides every fold — a match that stays
// hidden would read as the filter being broken.
const collapsed = ref(loadSidebarCollapsed());
function toggleCollapsed(key: string) {
  collapsed.value = { ...collapsed.value, [key]: !collapsed.value[key] };
  saveSidebarCollapsed(collapsed.value);
}
function isCollapsed(key: string): boolean {
  return !needle.value && collapsed.value[key] === true;
}

// --- drag & drop: reorder both lists, and move projects in and out of
// workspaces. Every drop ends in a persisted action; nothing is
// session-only. Disabled while the filter narrows the view — reordering a
// list you can only see part of writes an order you never saw.
type DragPayload =
  | { kind: "project"; id: string }
  | { kind: "workspace"; id: string }
  | { kind: "member"; id: string; ws: string };
const drag = ref<DragPayload | null>(null);
const dropHint = ref<{ key: string; edge: "before" | "after" | "into" } | null>(null);
const canDrag = computed(() => !needle.value && !store.readOnly);

function startRowDrag(payload: DragPayload, event: DragEvent) {
  drag.value = payload;
  // Firefox refuses to start a drag with an empty data store.
  event.dataTransfer?.setData("text/plain", payload.id);
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
}
function endRowDrag() {
  drag.value = null;
  dropHint.value = null;
}
function hintIs(key: string, edge: "before" | "after" | "into"): boolean {
  return dropHint.value?.key === key && dropHint.value.edge === edge;
}
function edgeOf(event: DragEvent): "before" | "after" {
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
  return event.clientY < rect.top + rect.height / 2 ? "before" : "after";
}
/** The dragged id moved next to the target, everything else untouched. */
function reorderedIds(
  list: string[],
  dragged: string,
  target: string,
  edge: "before" | "after",
): string[] {
  const without = list.filter((id) => id !== dragged);
  const at = without.indexOf(target) + (edge === "after" ? 1 : 0);
  return [...without.slice(0, at), dragged, ...without.slice(at)];
}

function overProject(id: string, event: DragEvent) {
  if (drag.value?.kind !== "project" || drag.value.id === id) return;
  event.preventDefault();
  dropHint.value = { key: `p:${id}`, edge: edgeOf(event) };
}
function dropOnProject(id: string) {
  const dragged = drag.value;
  const hint = dropHint.value;
  endRowDrag();
  if (dragged?.kind !== "project" || !hint || hint.edge === "into") return;
  void store.reorderProjects(
    reorderedIds(
      store.projects.map((p) => p.id),
      dragged.id,
      id,
      hint.edge,
    ),
  );
}

function overWorkspace(ws: WorkspaceSummary, event: DragEvent) {
  const dragged = drag.value;
  if (!dragged) return;
  if (dragged.kind === "workspace") {
    if (dragged.id === ws.id) return;
    event.preventDefault();
    dropHint.value = { key: `ws:${ws.id}`, edge: edgeOf(event) };
    return;
  }
  // A project (or another workspace's member) dropped ON a workspace joins it.
  const from = dragged.kind === "member" ? dragged.ws : null;
  if (from === ws.id) return;
  if (ws.members.some((m) => m.project === dragged.id)) return;
  event.preventDefault();
  dropHint.value = { key: `ws:${ws.id}`, edge: "into" };
}
function dropOnWorkspace(ws: WorkspaceSummary) {
  const dragged = drag.value;
  const hint = dropHint.value;
  endRowDrag();
  if (!dragged || !hint) return;
  if (dragged.kind === "workspace" && hint.edge !== "into") {
    void store.reorderWorkspaces(
      reorderedIds(
        store.workspaces.map((w) => w.id),
        dragged.id,
        ws.id,
        hint.edge,
      ),
    );
    return;
  }
  if (hint.edge === "into") {
    saveMembers(ws, [...ws.members, { project: dragged.id, dependsOn: [] }]);
    if (dragged.kind === "member") removeMember(dragged.ws, dragged.id);
  }
}

function overMember(ws: WorkspaceSummary, id: string, event: DragEvent) {
  const dragged = drag.value;
  if (dragged?.kind !== "member" || dragged.ws !== ws.id || dragged.id === id) return;
  event.preventDefault();
  dropHint.value = { key: `m:${ws.id}:${id}`, edge: edgeOf(event) };
}
function dropOnMember(ws: WorkspaceSummary, id: string) {
  const dragged = drag.value;
  const hint = dropHint.value;
  endRowDrag();
  if (dragged?.kind !== "member" || dragged.ws !== ws.id || !hint || hint.edge === "into") return;
  const order = reorderedIds(
    ws.members.map((m) => m.project),
    dragged.id,
    id,
    hint.edge,
  );
  saveMembers(
    ws,
    order.flatMap((project) => ws.members.filter((m) => m.project === project)),
  );
}

/** Dropping a member onto the Projects section takes it out of its
 * workspace — the project itself always stays in the flat list. */
function overProjectsSection(event: DragEvent) {
  if (drag.value?.kind !== "member") return;
  event.preventDefault();
  dropHint.value = { key: "section:projects", edge: "into" };
}
function dropOnProjectsSection() {
  const dragged = drag.value;
  endRowDrag();
  if (dragged?.kind !== "member") return;
  removeMember(dragged.ws, dragged.id);
}

function saveMembers(ws: WorkspaceSummary, members: WorkspaceSummary["members"]) {
  void store.run({ type: "saveWorkspace", id: ws.id, name: ws.name, members });
}
function removeMember(wsId: string, projectId: string) {
  const ws = store.workspaces.find((w) => w.id === wsId);
  if (!ws) return;
  if (ws.members.length <= 1) {
    store.pushActivity(
      "⚠ a workspace needs at least one member — edit the workspace to delete it instead",
      true,
    );
    return;
  }
  // Anything that depended on the leaver stops naming it, or the graph
  // check would refuse the save.
  saveMembers(
    ws,
    ws.members
      .filter((m) => m.project !== projectId)
      .map((m) => ({ ...m, dependsOn: m.dependsOn.filter((d) => d !== projectId) })),
  );
}

/** The insertion line between rows while a reorder drag hovers. */
const dropLineClass = "mx-2 h-0.5 rounded bg-slate-400 dark:bg-slate-500";
/** The ring around a workspace row while a join drag hovers. */
const dropIntoClass = "outline-2 -outline-offset-1 outline-slate-400 outline-dashed";
</script>

<template>
  <!-- Only while it floats: the content behind it is still the thing being
       worked on, so clicking it puts the sidebar away rather than doing
       nothing. Absent entirely when docked, where there is nothing to dismiss. -->
  <Transition
    enter-active-class="transition-opacity duration-200 motion-reduce:transition-none"
    leave-active-class="transition-opacity duration-200 motion-reduce:transition-none"
    enter-from-class="opacity-0"
    leave-to-class="opacity-0"
  >
    <div
      v-if="floating && visible"
      class="absolute inset-0 z-20 bg-slate-950/30"
      @click="store.setSidebarOverlay(false)"
    />
  </Transition>
  <!-- Mounted whether or not it is showing, because `display: none` cannot be
       animated — hiding is a width of zero when docked and a slide out of frame
       when floating. `overflow-hidden` keeps the rows from spilling out of a
       panel mid-collapse. The transition is suppressed while the handle is
       being dragged: a drag is direct manipulation and must track the pointer
       exactly, not lag 200ms behind it. -->
  <aside
    :aria-hidden="!visible"
    :inert="!visible || undefined"
    class="flex flex-col overflow-hidden border-r border-slate-200 motion-reduce:transition-none dark:border-slate-800"
    :class="[
      // `translate`, not `transform`: Tailwind 4's translate-x utilities set
      // the standalone `translate` property, so a transition list naming
      // `transform` covers nothing that changes here. Docked mode slid anyway
      // because it animates width, which hid the fault in exactly the mode
      // that was easiest to check.
      dragging ? '' : 'transition-[width,translate] duration-200 ease-out',
      floating
        ? // Opaque, unlike the docked panel: 60% over a matching pane reads as
          // a tint, but 60% over the content it is covering reads as broken.
          'absolute inset-y-0 left-0 z-30 bg-slate-50 shadow-xl dark:bg-neutral-900'
        : 'relative shrink-0 bg-slate-50/60 dark:bg-neutral-900/60',
      floating && !visible ? '-translate-x-full' : 'translate-x-0',
    ]"
    :style="{ width: `${floating || visible ? renderedWidth : 0}px` }"
  >
    <nav class="min-w-0 flex-1 overflow-x-hidden overflow-y-auto">
      <!-- Only once the list outgrows a glance — a filter over five rows is
           chrome, over twenty it is the way in. -->
      <div v-if="filterable" class="px-2 pt-2">
        <div class="relative">
          <Search
            class="pointer-events-none absolute top-1/2 left-2 h-3 w-3 -translate-y-1/2 text-slate-400"
          />
          <input
            v-model="filter"
            type="text"
            placeholder="Filter projects…"
            class="w-full rounded-md border border-slate-200 bg-white py-1 pr-2 pl-6 text-xs text-slate-900 placeholder:text-slate-400 focus:ring-1 focus:ring-slate-400 focus:outline-none dark:border-slate-700 dark:bg-neutral-900 dark:text-slate-100"
            @keydown.escape="filter = ''"
          />
        </div>
      </div>
      <SidebarGroup>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton
              :is-active="isSelected('home')"
              @click="store.selection = { kind: 'home' }"
            >
              <Home class="h-3.5 w-3.5 shrink-0 text-slate-400" />
              Home
              <SidebarMenuBadge v-if="store.discovered.length">
                {{ store.discovered.length }}
              </SidebarMenuBadge>
            </SidebarMenuButton>
          </SidebarMenuItem>
          <SidebarMenuItem>
            <SidebarMenuButton
              :is-active="isSelected('agents')"
              @click="store.selection = { kind: 'agents' }"
            >
              <span class="relative flex shrink-0">
                <Bot class="h-3.5 w-3.5 text-slate-400" />
                <span
                  v-if="agents.sessions > 0"
                  class="absolute -top-0.5 -right-0.5 h-1.5 w-1.5 animate-pulse rounded-full bg-emerald-500"
                />
              </span>
              Agents
              <Tooltip
                v-if="agents.leftovers > 0"
                :text="`${agents.leftovers} left running that nothing is using`"
              >
                <span
                  class="ml-auto flex h-4 min-w-4 shrink-0 items-center justify-center rounded-full bg-amber-100 px-1.5 text-[10px] font-medium text-amber-800 tabular-nums select-none dark:bg-amber-900/60 dark:text-amber-300"
                >
                  {{ agents.leftovers }}
                </span>
              </Tooltip>
              <SidebarMenuBadge v-else-if="agents.sessions > 0">
                {{ agents.sessions }}
              </SidebarMenuBadge>
            </SidebarMenuButton>
          </SidebarMenuItem>
          <SidebarMenuItem>
            <SidebarMenuButton
              :is-active="isSelected('diagnose')"
              @click="store.selection = { kind: 'diagnose', project: null }"
            >
              <Activity class="h-3.5 w-3.5 shrink-0 text-slate-400" />
              Diagnose
              <!-- Colour and number together: a project that failed or came up
                   partly is the thing a check would be run for. -->
              <Tooltip
                v-if="troubled.length"
                :text="`${troubled.map((p) => p.name).join(', ')} ${troubled.length === 1 ? 'needs' : 'need'} attention`"
              >
                <span
                  class="ml-auto flex h-4 min-w-4 shrink-0 items-center justify-center rounded-full bg-red-100 px-1.5 text-[10px] font-medium text-red-700 tabular-nums select-none dark:bg-red-900/60 dark:text-red-300"
                >
                  {{ troubled.length }}
                </span>
              </Tooltip>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarGroup>

      <SidebarGroup>
        <SidebarGroupLabel>
          <button
            class="flex h-6 w-full items-center gap-1 rounded-md px-2 pr-6 text-left hover:bg-slate-100 hover:text-slate-600 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-300"
            @click="toggleCollapsed('group:workspaces')"
          >
            <ChevronRight
              class="h-3 w-3 transition-transform"
              :class="isCollapsed('group:workspaces') ? '' : 'rotate-90'"
            />
            Workspaces
          </button>
        </SidebarGroupLabel>
        <Tooltip text="New workspace">
          <SidebarGroupAction @click="emit('newWorkspace')">
            <Plus class="h-3.5 w-3.5" />
          </SidebarGroupAction>
        </Tooltip>
        <SidebarMenu v-if="!isCollapsed('group:workspaces')">
          <SidebarMenuItem v-for="ws in visibleWorkspaces" :key="ws.id">
            <div v-if="hintIs(`ws:${ws.id}`, 'before')" :class="dropLineClass" />
            <!-- A workspace is a heading over its projects: the fold sits where
                 the eye starts reading, and the row itself opens the overview. -->
            <div class="flex items-center">
              <button
                class="flex h-6 w-5 shrink-0 items-center justify-center rounded-md text-slate-400 hover:bg-slate-100 hover:text-slate-600 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-300"
                :aria-expanded="!isCollapsed(`ws:${ws.id}`)"
                :aria-label="`${isCollapsed(`ws:${ws.id}`) ? 'Show' : 'Hide'} ${ws.name} projects`"
                @click="toggleCollapsed(`ws:${ws.id}`)"
              >
                <ChevronRight
                  class="h-3 w-3 transition-transform"
                  :class="isCollapsed(`ws:${ws.id}`) ? '' : 'rotate-90'"
                />
              </button>
              <WorkspaceContextMenu :workspace="ws" @edit="emit('editWorkspace', ws)">
                <SidebarMenuButton
                  :is-active="isSelected('workspace', ws.id)"
                  class="min-w-0 flex-1 pl-1.5 font-semibold text-slate-800 dark:text-slate-200"
                  :class="hintIs(`ws:${ws.id}`, 'into') ? dropIntoClass : ''"
                  :draggable="canDrag"
                  @dragstart="startRowDrag({ kind: 'workspace', id: ws.id }, $event)"
                  @dragend="endRowDrag"
                  @dragover="overWorkspace(ws, $event)"
                  @dragleave="dropHint = null"
                  @drop.prevent="dropOnWorkspace(ws)"
                  @click="store.selection = { kind: 'workspace', id: ws.id }"
                >
                  <span class="truncate">{{ ws.name }}</span>
                  <!-- While something is running, the count would be reporting
                       the state the workspace is leaving, not the one it is
                       heading for. The spinner replaces it rather than joining
                       it: one glyph per row, and it is the one that is still true. -->
                  <Loader2
                    v-if="store.hasRunningOp(ws.id) || ws.status === 'starting'"
                    class="mr-5 ml-auto h-3 w-3 shrink-0 animate-spin text-amber-500"
                    role="status"
                    :aria-label="loadingLabel(ws.id)"
                  />
                  <!-- The word, one hover away: colour alone excludes anyone who
                       cannot tell these hues apart. -->
                  <Tooltip
                    v-else
                    :text="`${runningCount(ws)} of ${ws.members.length} running · ${ws.status}`"
                  >
                    <span
                      class="mr-5 ml-auto shrink-0 font-mono text-[10px] font-normal tabular-nums"
                      :class="workspaceCountClass[ws.status]"
                    >
                      {{ runningCount(ws) }}/{{ ws.members.length }}
                    </span>
                  </Tooltip>
                </SidebarMenuButton>
              </WorkspaceContextMenu>
            </div>
            <div v-if="hintIs(`ws:${ws.id}`, 'after')" :class="dropLineClass" />
            <!-- The whole workspace, in dependency order, one hover away. Edit
                 and the rest stay in the right-click menu. -->
            <Tooltip
              v-if="!store.readOnly && !store.hasRunningOp(ws.id)"
              :text="ws.status === 'running' ? 'Stop workspace' : 'Start workspace'"
            >
              <SidebarMenuAction
                show-on-hover
                :aria-label="`${ws.status === 'running' ? 'Stop' : 'Start'} ${ws.name}`"
                @click="toggleWorkspace(ws)"
              >
                <CircleStop v-if="ws.status === 'running'" class="h-3 w-3" />
                <Play v-else class="h-3 w-3" />
              </SidebarMenuAction>
            </Tooltip>

            <SidebarMenuSub v-if="!isCollapsed(`ws:${ws.id}`)">
              <SidebarMenuItem v-for="member in ws.members" :key="member.project">
                <div
                  v-if="hintIs(`m:${ws.id}:${member.project}`, 'before')"
                  :class="dropLineClass"
                />
                <ProjectContextMenu :project="member.project">
                  <SidebarMenuButton
                    :is-active="isSelected('project', member.project)"
                    :draggable="canDrag"
                    @dragstart="
                      startRowDrag({ kind: 'member', id: member.project, ws: ws.id }, $event)
                    "
                    @dragend="endRowDrag"
                    @dragover="overMember(ws, member.project, $event)"
                    @dragleave="dropHint = null"
                    @drop.prevent="dropOnMember(ws, member.project)"
                    @click="store.selection = { kind: 'project', id: member.project }"
                  >
                    <!-- One fixed slot, so a spinner or moon never nudges the name. -->
                    <span class="flex w-3 shrink-0 items-center justify-center">
                      <Loader2
                        v-if="
                          store.hasRunningOp(member.project) ||
                          projectStatus(member.project) === 'starting'
                        "
                        class="h-3 w-3 animate-spin text-amber-500"
                        role="status"
                        :aria-label="loadingLabel(member.project)"
                      />
                      <Tooltip
                        v-else-if="isSleeping(member.project)"
                        text="sleeping · wakes on request"
                      >
                        <Moon class="h-2.5 w-2.5 text-sky-500" />
                      </Tooltip>
                      <Tooltip v-else :text="projectStatus(member.project)">
                        <span
                          class="h-1.5 w-1.5 rounded-full"
                          :class="statusDot[projectStatus(member.project)]"
                        />
                      </Tooltip>
                    </span>
                    <span class="truncate">{{ projectName(member.project) }}</span>
                    <!-- A toast fired while you were elsewhere is gone; the dot
                         stays until you visit the project it points at. -->
                    <Tooltip
                      v-if="store.attentionFor(member.project).length"
                      :text="`While you were away: ${store.attentionFor(member.project).join(' · ')}`"
                    >
                      <span class="ml-1 h-1.5 w-1.5 shrink-0 rounded-full bg-amber-500" />
                    </Tooltip>
                  </SidebarMenuButton>
                </ProjectContextMenu>
                <div
                  v-if="hintIs(`m:${ws.id}:${member.project}`, 'after')"
                  :class="dropLineClass"
                />
              </SidebarMenuItem>
            </SidebarMenuSub>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarGroup>

      <!-- Every project, workspace member or not: always individually usable.
           Also the drop target that takes a member OUT of its workspace. -->
      <SidebarGroup
        v-if="store.projects.length"
        @dragover="overProjectsSection"
        @drop.prevent="dropOnProjectsSection"
      >
        <SidebarGroupLabel>
          <button
            class="flex h-6 w-full items-center gap-1 rounded-md px-2 pr-6 text-left hover:bg-slate-100 hover:text-slate-600 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-300"
            :class="hintIs('section:projects', 'into') ? dropIntoClass : ''"
            @click="toggleCollapsed('group:projects')"
          >
            <ChevronRight
              class="h-3 w-3 transition-transform"
              :class="isCollapsed('group:projects') ? '' : 'rotate-90'"
            />
            All projects
          </button>
        </SidebarGroupLabel>
        <SidebarMenu v-if="!isCollapsed('group:projects')">
          <SidebarMenuItem v-for="project in visibleProjects" :key="project.id">
            <div v-if="hintIs(`p:${project.id}`, 'before')" :class="dropLineClass" />
            <ProjectContextMenu :project="project.id">
              <SidebarMenuButton
                :is-active="isSelected('project', project.id)"
                :draggable="canDrag"
                @dragstart="startRowDrag({ kind: 'project', id: project.id }, $event)"
                @dragend="endRowDrag"
                @dragover.stop="overProject(project.id, $event)"
                @dragleave="dropHint = null"
                @drop.prevent.stop="dropOnProject(project.id)"
                @click="store.selection = { kind: 'project', id: project.id }"
              >
                <Folder class="h-3.5 w-3.5 shrink-0 text-slate-400" />
                <span class="truncate">{{ project.name }}</span>
                <Tooltip
                  v-if="store.attentionFor(project.id).length"
                  :text="`While you were away: ${store.attentionFor(project.id).join(' · ')}`"
                >
                  <span class="ml-1 h-1.5 w-1.5 shrink-0 rounded-full bg-amber-500" />
                </Tooltip>
                <span class="ml-auto flex shrink-0 items-center gap-2">
                  <!-- Shared by several workspaces: it shows under each, and
                       this is the one place that says so. -->
                  <Tooltip
                    v-if="homesOf(project.id).length > 1"
                    :text="`In ${homesOf(project.id)
                      .map((ws) => ws.name)
                      .join(' and ')}`"
                  >
                    <span
                      class="flex items-center gap-0.5 font-mono text-[10px] text-slate-400 tabular-nums"
                      :aria-label="`In ${homesOf(project.id).length} workspaces`"
                    >
                      <Boxes class="h-3 w-3" />{{ homesOf(project.id).length }}
                    </span>
                  </Tooltip>
                  <Loader2
                    v-if="store.hasRunningOp(project.id) || project.status === 'starting'"
                    class="h-3 w-3 shrink-0 animate-spin text-amber-500"
                    role="status"
                    :aria-label="loadingLabel(project.id)"
                  />
                  <Tooltip v-else-if="isSleeping(project.id)" text="sleeping · wakes on request">
                    <Moon class="h-3 w-3 shrink-0 text-sky-500" />
                  </Tooltip>
                  <Tooltip v-else :text="project.hostApp?.phase ?? project.status">
                    <span
                      class="h-2 w-2 shrink-0 rounded-full"
                      :class="statusDot[project.status]"
                    />
                  </Tooltip>
                </span>
              </SidebarMenuButton>
            </ProjectContextMenu>
            <div v-if="hintIs(`p:${project.id}`, 'after')" :class="dropLineClass" />
          </SidebarMenuItem>
          <p v-if="needle && visibleProjects.length === 0" class="px-2 py-1 text-xs text-slate-400">
            No project matches "{{ filter.trim() }}".
          </p>
        </SidebarMenu>
      </SidebarGroup>
    </nav>

    <!-- Drag handle. `right-0` rather than `-right-0.5`: the panel clips its
         overflow now, so a handle hanging outside it would be half invisible. -->
    <div
      v-if="visible"
      class="absolute top-0 right-0 z-10 h-full w-1.5 cursor-col-resize hover:bg-slate-300/60 dark:hover:bg-neutral-600/60"
      @mousedown="startDrag"
    />
  </aside>
</template>
