<script setup lang="ts">
import { computed } from "vue";
import { History } from "lucide-vue-next";

import type { ProjectId } from "../bindings";
import {
  commandLine,
  formatDuration,
  formatTime,
  isFailure,
  isRunning,
  outcomeLabel,
} from "../lib/history";
import { panelClass, panelTitleClass } from "../lib/surface";
import { useEngineStore } from "../stores/engine";

// What Mast has been doing for these projects, newest first: every command it
// ran and file it wrote, the thing that sets it apart from a black box. Each
// row opens the full entry, output and all, in the history tab.
const {
  projects,
  limit = 10,
  bare = false,
} = defineProps<{
  projects: ProjectId[];
  limit?: number;
  /** Without the card: for the inspector, which is already a surface. */
  bare?: boolean;
}>();
const store = useEngineStore();

const entries = computed(() => {
  const ids = new Set(projects);
  return store.history
    .filter((e) => e.origin === "user" && e.project != null && ids.has(e.project))
    .slice(-limit)
    .reverse();
});

function projectName(id: ProjectId | null): string {
  return store.projects.find((p) => p.id === id)?.name ?? "";
}

function openHistory() {
  store.setLogsOpen(true);
  store.logsTab = "history";
}
</script>

<template>
  <section :class="bare ? '' : [panelClass, 'min-h-40']" class="flex flex-col">
    <header class="flex items-center gap-2">
      <h2 :class="panelTitleClass">
        <History class="h-3.5 w-3.5 text-slate-400" /> Recent activity
      </h2>
      <button
        type="button"
        class="ml-auto rounded px-1 text-[11px] text-slate-500 hover:text-slate-800 hover:underline dark:hover:text-slate-200"
        @click="openHistory"
      >
        All history
      </button>
    </header>
    <ul v-if="entries.length" class="mt-2 -mx-1 space-y-px">
      <li v-for="entry in entries" :key="entry.id">
        <button
          type="button"
          class="grid w-full grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2.5 rounded-md px-1 py-1 text-left hover:bg-slate-50 focus-visible:outline-2 focus-visible:outline-slate-400 dark:hover:bg-slate-800/60"
          :title="commandLine(entry)"
          @click="store.focusHistoryEntry(entry.id)"
        >
          <span
            class="h-1.5 w-1.5 rounded-full"
            :class="
              isFailure(entry.outcome)
                ? 'bg-red-500'
                : isRunning(entry.outcome)
                  ? 'animate-pulse bg-amber-400'
                  : 'bg-emerald-500'
            "
          />
          <span class="min-w-0">
            <span class="block truncate text-xs text-slate-700 dark:text-slate-200">
              {{ entry.label }}
              <span v-if="projects.length > 1" class="text-slate-400">
                · {{ projectName(entry.project) }}
              </span>
            </span>
            <span class="block truncate font-mono text-[11px] text-slate-400">
              {{ commandLine(entry) }}
            </span>
          </span>
          <span class="text-right text-[11px] text-slate-400 tabular-nums">
            <span
              class="block"
              :class="isFailure(entry.outcome) ? 'text-red-600 dark:text-red-400' : ''"
            >
              {{ outcomeLabel(entry) }}
              <template v-if="entry.durationMs != null && !isFailure(entry.outcome)">
                · {{ formatDuration(entry.durationMs) }}
              </template>
            </span>
            <span class="block">{{ formatTime(entry.atUnixMs) }}</span>
          </span>
        </button>
      </li>
    </ul>
    <p
      v-else
      class="max-w-xs text-xs text-slate-400"
      :class="bare ? 'mt-2' : 'm-auto py-6 text-center'"
    >
      Nothing yet. Every command Mast runs here, and every file it writes, shows up in this list
      with its output.
    </p>
  </section>
</template>
