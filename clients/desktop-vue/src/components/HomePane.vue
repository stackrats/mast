<script setup lang="ts">
import { computed } from "vue";
import {
  Boxes,
  Container,
  FolderCog,
  FolderPlus,
  FolderSearch,
  Home,
  Import,
  Layers,
  LoaderCircle,
  Settings,
  TriangleAlert,
  X,
} from "lucide-vue-next";

import { dockerAdvice } from "../lib/docker";
import { loadRecentWorkspaces } from "../lib/prefs";
import { nativeLabel, statusBadgeVariant, statusDot } from "../lib/status";
import { cardClass, cardTitleClass, tileGridClass } from "../lib/surface";
import { createdName, useEngineStore } from "../stores/engine";
import FleetTable from "./FleetTable.vue";
import Badge from "./ui/Badge.vue";
import Button from "./ui/Button.vue";
import OutlineRow from "./ui/OutlineRow.vue";
import PageHeader from "./ui/PageHeader.vue";
import RunControls from "./ui/RunControls.vue";
import StatTile from "./ui/StatTile.vue";
import Tooltip from "./ui/Tooltip.vue";

const emit = defineEmits<{ openSettings: [] }>();
const store = useEngineStore();

const advice = computed(() => dockerAdvice(store.docker?.reason ?? null));

/// Live totals across everything Mast watches.
const overview = computed(() => {
  const services = store.projects.flatMap((p) => p.services);
  return {
    projectsRunning: store.projects.filter((p) => p.status === "running").length,
    projectsTotal: store.projects.length,
    servicesRunning: services.filter((s) => s.state === "running").length,
    servicesTotal: services.length,
    unhealthy: services.filter((s) => s.health === "unhealthy").length,
    workspaces: store.workspaces.length,
    attention: store.projects.filter((p) => p.status === "degraded" || p.status === "failed"),
  };
});

/// Recently started workspaces that still exist, newest first.
const recentWorkspaces = computed(() =>
  loadRecentWorkspaces()
    .map((id) => store.workspaces.find((w) => w.id === id))
    .filter((w) => w != null),
);

function startWorkspace(id: string) {
  void store.runLifecycle(id, "start workspace", { type: "startWorkspace", id });
}
function stopWorkspace(id: string) {
  void store.runLifecycle(id, "stop workspace", { type: "stopWorkspace", id });
}

const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/// Projects being scaffolded. They have no engine id until the import lands,
/// so until then this card is the only place they are visible.
const scaffolding = computed(() =>
  Object.entries(store.operations)
    .map(([key, op]) => ({ key, name: createdName(key), op }))
    .filter((entry) => entry.name != null && entry.op.terminal !== "completed")
    .map((entry) => ({
      key: entry.key,
      name: entry.name as string,
      running: entry.op.terminal === null,
      detail:
        entry.op.terminal === null
          ? // The tail of the stream doubles as the progress line.
            (entry.op.lines[entry.op.lines.length - 1]?.line ?? "starting…")
          : entry.op.terminal === "cancelled"
            ? "cancelled — the half-created directory was removed"
            : (entry.op.error ?? "failed"),
      // Cancellation needs the engine-assigned id, which arrives a beat later.
      cancellable: entry.op.terminal === null && entry.op.id >= 0,
    })),
);
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col">
    <PageHeader title="Home">
      <template #lead><Home class="h-4 w-4 shrink-0 text-slate-400" /></template>
      <template #sub>
        <span class="truncate">
          {{ count(store.projects.length, "project") }} ·
          {{ count(store.workspaces.length, "workspace") }} · watching
          {{ count(store.watchedDirectories.length, "directory", "directories") }}
        </span>
      </template>
      <template #actions>
        <Tooltip text="Choose the directories Mast watches for projects">
          <Button
            variant="outline"
            size="icon"
            aria-label="Watched directories"
            @click="emit('openSettings')"
          >
            <FolderCog class="h-3.5 w-3.5" />
          </Button>
        </Tooltip>
      </template>
    </PageHeader>

    <div class="@container min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
      <!-- The engine classifies the failure; this states it and names the
         repair. The raw error stays available but folded away: it is the right
         thing to paste into an issue and the wrong thing to lead with. -->
      <div
        v-if="store.docker && !store.docker.available"
        class="rounded-lg border border-red-200 bg-red-50 p-3 text-sm text-red-800 dark:border-red-900 dark:bg-red-950/40 dark:text-red-200"
      >
        <p class="font-medium">{{ advice.title }}</p>
        <p class="mt-1 text-red-700 dark:text-red-300">{{ advice.fix }}</p>
        <code
          v-if="advice.command"
          class="mt-1.5 block overflow-x-auto rounded border border-red-200 bg-red-100/60 px-2 py-1 font-mono text-xs break-all text-red-900 dark:border-red-900 dark:bg-red-950/60 dark:text-red-200"
          >{{ advice.command }}</code
        >
        <p class="mt-1 text-xs text-red-700/80 dark:text-red-300/80">
          Observation is paused until it answers. Mast keeps retrying — nothing to click.
        </p>
        <details v-if="store.docker.error" class="mt-2">
          <summary
            class="cursor-pointer text-xs text-red-700/80 select-none hover:text-red-800 dark:text-red-300/80 dark:hover:text-red-200"
          >
            Technical detail
          </summary>
          <p class="mt-1 font-mono text-[11px] break-words text-red-700/90 dark:text-red-300/90">
            {{ store.docker.error }}
          </p>
        </details>
      </div>

      <div
        v-if="store.readOnly"
        class="rounded-lg border border-amber-200 bg-amber-50 p-3 text-sm text-amber-800 dark:border-amber-900 dark:bg-amber-950/40 dark:text-amber-200"
      >
        Another Mast instance owns this machine — running read-only.
      </div>

      <section v-if="scaffolding.length" class="space-y-2">
        <div
          v-for="entry in scaffolding"
          :key="entry.key"
          class="rounded-lg border p-3"
          :class="
            entry.running
              ? 'border-amber-200 bg-amber-50 dark:border-amber-900 dark:bg-amber-950/40'
              : 'border-red-200 bg-red-50 dark:border-red-900 dark:bg-red-950/40'
          "
        >
          <div class="flex items-center justify-between gap-3">
            <div class="flex min-w-0 items-center gap-2.5">
              <LoaderCircle
                v-if="entry.running"
                class="h-4 w-4 shrink-0 animate-spin text-amber-600"
              />
              <TriangleAlert v-else class="h-4 w-4 shrink-0 text-red-600" />
              <div class="min-w-0">
                <p
                  class="truncate text-sm font-medium"
                  :class="
                    entry.running
                      ? 'text-amber-800 dark:text-amber-200'
                      : 'text-red-800 dark:text-red-200'
                  "
                >
                  {{ entry.name }}
                  <span v-if="entry.running" class="font-normal">initializing…</span>
                </p>
                <p
                  class="truncate text-xs"
                  :class="[
                    entry.running
                      ? 'font-mono text-amber-700 dark:text-amber-300'
                      : 'text-red-700 dark:text-red-300',
                  ]"
                >
                  {{ entry.detail }}
                </p>
              </div>
            </div>
            <Button
              v-if="entry.running"
              variant="outline"
              size="sm"
              class="shrink-0"
              :disabled="!entry.cancellable"
              @click="store.cancelLifecycle(entry.key)"
            >
              <X class="h-3.5 w-3.5" /> Cancel
            </Button>
            <Button
              v-else
              variant="outline"
              size="sm"
              class="shrink-0"
              @click="store.dismissOperation(entry.key)"
            >
              Dismiss
            </Button>
          </div>
        </div>
      </section>

      <section
        v-if="store.projects.length && store.watchedDirectories.length === 0"
        class="flex items-center justify-between rounded-lg border border-amber-200 bg-amber-50 p-3 text-sm text-amber-800 dark:border-amber-900 dark:bg-amber-950/40 dark:text-amber-200"
      >
        <span> Not watching any directories — new projects won't be discovered. </span>
        <Button size="sm" variant="outline" @click="emit('openSettings')">
          <FolderPlus class="h-3.5 w-3.5" /> Add directory
        </Button>
      </section>

      <template v-if="overview.projectsTotal > 0">
        <div :class="tileGridClass">
          <StatTile label="Projects">
            <template #icon><Boxes class="h-3 w-3" /></template>
            <span>
              {{ overview.projectsRunning
              }}<span class="text-xs font-normal text-slate-400"
                >/{{ overview.projectsTotal }}</span
              >
            </span>
            <template #sub>running</template>
          </StatTile>
          <StatTile label="Services">
            <template #icon><Container class="h-3 w-3" /></template>
            <span>
              {{ overview.servicesRunning
              }}<span class="text-xs font-normal text-slate-400"
                >/{{ overview.servicesTotal }}</span
              >
            </span>
            <template #sub>
              <span :class="overview.unhealthy ? 'text-red-500' : ''">
                {{ overview.unhealthy ? `${overview.unhealthy} unhealthy` : "running" }}
              </span>
            </template>
          </StatTile>
          <StatTile label="Workspaces">
            <template #icon><Layers class="h-3 w-3" /></template>
            {{ overview.workspaces }}
            <template #sub>configured</template>
          </StatTile>
        </div>

        <button
          v-for="project in overview.attention"
          :key="project.id"
          class="flex w-full items-center justify-between rounded-lg border border-amber-200 bg-amber-50 p-2.5 text-left text-xs text-amber-800 hover:bg-amber-100 dark:border-amber-900 dark:bg-amber-950/40 dark:text-amber-200 dark:hover:bg-amber-950/60"
          @click="store.selection = { kind: 'project', id: project.id }"
        >
          <span class="truncate">{{ project.name }}</span>
          <Badge :variant="statusBadgeVariant[project.status]" class="shrink-0">
            {{ project.hostApp?.phase ?? project.status }}
          </Badge>
        </button>
      </template>

      <FleetTable />

      <!-- Side by side once there is room for two readable lists. -->
      <div
        v-if="recentWorkspaces.length || store.discovered.length"
        class="grid items-start gap-4"
        :class="recentWorkspaces.length && store.discovered.length ? '@4xl:grid-cols-2' : ''"
      >
        <section v-if="recentWorkspaces.length" :class="cardClass">
          <h2 :class="cardTitleClass">
            <Layers class="h-3.5 w-3.5 text-slate-400" /> Recent workspaces
          </h2>
          <div class="border-t border-slate-200 p-1 dark:border-slate-800">
            <!-- The same row, and the same start and stop, as everywhere else. A
               workspace that is only partly up offers both. -->
            <OutlineRow
              v-for="ws in recentWorkspaces"
              :key="ws.id"
              :name="ws.name"
              :sub="`${count(ws.members.length, 'project')} · ${ws.status}`"
              @select="store.selection = { kind: 'workspace', id: ws.id }"
            >
              <template #icon><Boxes class="h-3.5 w-3.5" /></template>
              <template v-if="!store.readOnly" #actions>
                <RunControls
                  :name="ws.name"
                  :start="ws.status !== 'running'"
                  :stop="ws.status !== 'stopped'"
                  :pending="store.hasRunningOp(ws.id)"
                  :disabled="ws.graphError != null || store.busy > 0"
                  :stop-disabled="store.busy > 0"
                  @start="startWorkspace(ws.id)"
                  @stop="stopWorkspace(ws.id)"
                />
              </template>
              <template #status>
                <Tooltip :text="ws.status">
                  <span class="h-2 w-2 rounded-full" :class="statusDot[ws.status]" />
                </Tooltip>
              </template>
            </OutlineRow>
          </div>
        </section>

        <section v-if="store.discovered.length" :class="cardClass">
          <h2 :class="cardTitleClass">
            <FolderSearch class="h-3.5 w-3.5 text-slate-400" /> Discovered projects
          </h2>
          <ul class="border-t border-slate-200 p-1 dark:border-slate-800">
            <li
              v-for="candidate in store.discovered"
              :key="candidate.path"
              class="flex min-h-11 items-center gap-3 px-2.5 py-1.5"
            >
              <div class="min-w-0 flex-1">
                <p class="flex items-center gap-1.5">
                  <span
                    class="truncate text-[13px] font-medium text-slate-800 dark:text-slate-100"
                    >{{ candidate.name }}</span
                  >
                  <Badge v-if="candidate.isSail" variant="outline">Sail</Badge>
                  <Badge
                    v-if="nativeLabel(candidate.framework)"
                    variant="outline"
                    class="normal-case"
                  >
                    {{ nativeLabel(candidate.framework) }}
                  </Badge>
                </p>
                <p class="truncate font-mono text-[11px] text-slate-400">{{ candidate.path }}</p>
              </div>
              <Button
                variant="outline"
                size="sm"
                class="shrink-0"
                :disabled="store.busy > 0"
                @click="store.run({ type: 'importProject', path: candidate.path })"
              >
                <Import class="h-3.5 w-3.5" /> Import
              </Button>
            </li>
          </ul>
        </section>
      </div>

      <section
        v-if="store.projects.length === 0 && store.discovered.length === 0"
        class="rounded-lg border border-dashed border-slate-300 p-10 text-center dark:border-slate-700"
      >
        <p class="text-sm text-slate-600 dark:text-slate-300">No projects yet.</p>
        <p class="mt-1 text-xs text-slate-400">
          Add a watched directory in Settings and Mast will discover Compose, Sail, Laravel Rust and
          Laravel Go projects.
        </p>
        <Button class="mt-4" variant="outline" @click="emit('openSettings')">
          <Settings class="h-3.5 w-3.5" /> Open settings
        </Button>
      </section>
    </div>
  </div>
</template>
