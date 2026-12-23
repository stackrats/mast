<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { ChevronDown, RotateCw, Trash2 } from "lucide-vue-next";

import type { LaravelLogReport, ProjectSummary } from "../bindings";
import { laravelLog } from "../lib/transport";
import { useEngineStore } from "../stores/engine";
import AnsiText from "./ui/AnsiText.vue";
import Button from "./ui/Button.vue";
import Tooltip from "./ui/Tooltip.vue";

// The application's own log, container logs' missing half: parsed Monolog
// entries with levels and grouped stack traces, filterable, newest first —
// instead of scrolling raw laravel.log in an editor.
const { project } = defineProps<{ project: ProjectSummary }>();
const store = useEngineStore();

const appLog = ref<LaravelLogReport | null>(null);
const appLogError = ref<string | null>(null);
const filter = ref<"all" | "warnings" | "errors">("all");
const filters = [
  { id: "all", label: "All" },
  { id: "warnings", label: "Warnings+" },
  { id: "errors", label: "Errors" },
] as const;
const expanded = ref<Set<number>>(new Set());

async function load() {
  appLogError.value = null;
  try {
    appLog.value = await laravelLog(project.id);
  } catch (e) {
    appLog.value = null;
    appLogError.value = String(e);
  }
}

watch(
  () => project.id,
  () => {
    appLog.value = null;
    expanded.value = new Set();
    void load();
  },
  { immediate: true },
);

const ERROR_LEVELS = ["ERROR", "CRITICAL", "ALERT", "EMERGENCY"];
const entries = computed(() => {
  const all = appLog.value?.entries ?? [];
  if (filter.value === "errors") return all.filter((e) => ERROR_LEVELS.includes(e.level));
  if (filter.value === "warnings") {
    return all.filter((e) => ERROR_LEVELS.includes(e.level) || e.level === "WARNING");
  }
  return all;
});

function levelBadge(level: string): string {
  if (ERROR_LEVELS.includes(level)) {
    return "bg-red-100 text-red-700 dark:bg-red-950 dark:text-red-300";
  }
  if (level === "WARNING" || level === "NOTICE") {
    return "bg-amber-100 text-amber-700 dark:bg-amber-950 dark:text-amber-300";
  }
  return "bg-slate-100 text-slate-600 dark:bg-slate-800 dark:text-slate-300";
}

/** "ERROR" in the file, "Error" on screen: the colour already says how loud
 * it is. */
function levelLabel(level: string): string {
  return level.charAt(0) + level.slice(1).toLowerCase();
}

function toggle(i: number) {
  const next = new Set(expanded.value);
  if (!next.delete(i)) next.add(i);
  expanded.value = next;
}

/** A trace named a file; open it at that line. The engine re-checks that the
 * path stays inside the project. */
function openTraceFile(file: string, line: number | null) {
  void store.run({ type: "openProjectFile", id: project.id, file, line });
}

// Two-step clear: first click arms, second truncates — destructive enough for
// a pause, not enough for a whole modal.
const clearArmed = ref(false);
async function clear() {
  if (!clearArmed.value) {
    clearArmed.value = true;
    setTimeout(() => (clearArmed.value = false), 3000);
    return;
  }
  clearArmed.value = false;
  await store.run({ type: "clearLaravelLog", id: project.id });
  setTimeout(() => void load(), 300);
}
</script>

<template>
  <div class="flex h-full min-h-0 flex-col">
    <div class="flex flex-wrap items-center gap-1.5 px-3 pb-1.5">
      <span class="mr-1 text-xs font-medium text-slate-500 dark:text-slate-400">
        {{ project.name }} · storage/logs/laravel.log
      </span>
      <Button
        v-for="f in filters"
        :key="f.id"
        :variant="filter === f.id ? 'secondary' : 'ghost'"
        size="sm"
        @click="filter = f.id"
      >
        {{ f.label }}
      </Button>
      <div class="ml-auto flex gap-1">
        <Tooltip text="Truncate storage/logs/laravel.log — the file stays, its history goes.">
          <Button
            variant="ghost"
            size="sm"
            :disabled="store.readOnly || !appLog?.exists"
            :class="clearArmed ? 'text-red-700 dark:text-red-300' : ''"
            @click="clear"
          >
            <Trash2 class="h-3.5 w-3.5" />
            {{ clearArmed ? "Really clear?" : "Clear" }}
          </Button>
        </Tooltip>
        <Button variant="ghost" size="sm" @click="load">
          <RotateCw class="h-3.5 w-3.5" /> Refresh
        </Button>
      </div>
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto px-3 pb-2 text-xs">
      <p v-if="appLogError" class="text-red-700 dark:text-red-300">
        Could not read the log: {{ appLogError }}
      </p>
      <p v-else-if="appLog == null" class="text-slate-500 dark:text-slate-400">
        Reading storage/logs/laravel.log…
      </p>
      <p v-else-if="!appLog.exists" class="text-slate-500 dark:text-slate-400">
        No <span class="font-mono">storage/logs/laravel.log</span> — the app has not logged anything
        yet, or <span class="font-mono">LOG_CHANNEL</span> sends logs elsewhere (stderr output shows
        under a service's logs).
      </p>
      <p v-else-if="entries.length === 0" class="text-slate-500 dark:text-slate-400">
        No entries match this filter.
      </p>
      <div v-else class="space-y-px">
        <div v-for="(entry, i) in entries" :key="i">
          <button
            class="flex w-full items-baseline gap-2 rounded-md px-1.5 py-1 text-left"
            :class="
              entry.detail
                ? 'cursor-pointer hover:bg-slate-100 dark:hover:bg-slate-800/60'
                : 'cursor-default'
            "
            @click="entry.detail && toggle(i)"
          >
            <span
              class="shrink-0 rounded px-1.5 py-0.5 text-[10px] font-semibold"
              :class="levelBadge(entry.level)"
            >
              {{ levelLabel(entry.level) }}
            </span>
            <span class="shrink-0 font-mono text-[11px] text-slate-400">
              {{ entry.timestamp }}
            </span>
            <span class="min-w-0 flex-1 truncate text-slate-700 dark:text-slate-200">
              {{ entry.message }}
            </span>
            <ChevronDown
              v-if="entry.detail"
              class="h-3 w-3 shrink-0 self-center text-slate-400 transition-transform"
              :class="expanded.has(i) ? 'rotate-180' : ''"
            />
          </button>
          <pre
            v-if="entry.detail && expanded.has(i)"
            class="mx-1.5 mb-1 overflow-x-auto rounded-md bg-slate-50 p-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap text-slate-600 dark:bg-slate-900 dark:text-slate-300"
          ><AnsiText
              :text="`${entry.message}\n\n${entry.detail}`"
              file-links
              @open-file="openTraceFile"
            /></pre>
        </div>
      </div>
      <p v-if="appLog?.truncated" class="mt-2 text-slate-400">
        Showing the newest entries — the file is longer than the read window.
      </p>
    </div>
  </div>
</template>
