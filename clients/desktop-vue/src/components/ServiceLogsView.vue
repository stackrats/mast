<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { ArrowDown, Search, X } from "lucide-vue-next";

import { type LevelFilter, levelCounts, logRows } from "../lib/logView";
import { useEngineStore } from "../stores/engine";
import AnsiText from "./ui/AnsiText.vue";
import Select from "./ui/Select.vue";

// A service's own output, live, in the logs panel: pick the service, narrow by
// level or text, and read without the tail yanking the page away.
const store = useEngineStore();

const project = computed(() => store.projects.find((p) => p.id === store.logs?.project) ?? null);

/** The project on screen, for offering its services before any stream is open. */
const selectedProject = computed(() => {
  const selection = store.selection;
  if (selection.kind !== "project") return null;
  return store.projects.find((p) => p.id === selection.id) ?? null;
});

const offered = computed(() =>
  (selectedProject.value?.services ?? []).filter((s) => s.containerId != null),
);

const serviceOptions = computed(() =>
  (project.value?.services ?? [])
    .filter((s) => s.containerId != null)
    .map((s) => ({ value: s.name, label: s.name })),
);

// The Select switches which service's stream the panel follows.
const service = computed({
  get: () => store.logs?.service ?? "",
  set: (name) => {
    const view = store.logs;
    if (view && name && name !== view.service) void store.openLogs(view.project, name);
  },
});

// What to show. Kept across a service switch — "errors in the queue worker,
// now errors in the scheduler" is one question — and dropped when the stream
// is closed.
const level = ref<LevelFilter>("all");
const text = ref("");
watch(
  () => store.logs == null,
  (closed) => {
    if (!closed) {
      live.value = true;
      return;
    }
    level.value = "all";
    text.value = "";
  },
);

const lines = computed(() => store.logs?.lines ?? []);
const received = computed(() => store.logs?.received ?? 0);
const counts = computed(() => levelCounts(lines.value));
const rows = computed(() =>
  logRows(lines.value, level.value, text.value, received.value - lines.value.length),
);
const filtering = computed(() => level.value !== "all" || text.value.trim() !== "");
const shownLines = computed(() => rows.value.reduce((n, row) => n + row.count, 0));

const levels = computed<{ value: LevelFilter; label: string; count: number | null }[]>(() => [
  { value: "all", label: "All", count: null },
  { value: "warning", label: "Warnings", count: counts.value.warning + counts.value.error },
  { value: "error", label: "Errors", count: counts.value.error },
]);

// Follow the tail, unless you scrolled up to read: then hold still and count
// the rows that arrived since, so the jump back says what it is jumping over.
// Counted by line number, not by length: the buffer is bounded, so its length
// stops moving once it is full while lines keep coming.
const scroller = ref<HTMLElement | null>(null);
const live = ref(true);
/** Line number the reader stopped at. */
const pausedAt = ref(0);
const unseen = computed(() =>
  live.value ? 0 : rows.value.filter((row) => row.at >= pausedAt.value).length,
);

function onScroll() {
  const el = scroller.value;
  if (!el) return;
  const atEnd = el.scrollTop + el.clientHeight >= el.scrollHeight - 8;
  if (live.value && !atEnd) pausedAt.value = received.value;
  live.value = atEnd;
}

async function toLatest() {
  live.value = true;
  await nextTick();
  scroller.value?.scrollTo({ top: scroller.value.scrollHeight });
}

watch(received, async () => {
  if (!live.value) return;
  await nextTick();
  scroller.value?.scrollTo({ top: scroller.value.scrollHeight });
});

// A new filter is a new view: start it at the newest line.
watch([level, text, service], () => void toLatest());

const levelClass = {
  error: "text-red-700 dark:text-red-400",
  warning: "text-amber-700 dark:text-amber-400",
  info: "",
};
</script>

<template>
  <div class="flex h-full min-h-0 flex-col">
    <template v-if="store.logs">
      <div class="flex flex-wrap items-center gap-2 px-3 pb-1.5">
        <span class="text-xs font-medium text-slate-500 dark:text-slate-400">
          {{ project?.name }}
        </span>
        <div class="w-40">
          <Select v-model="service" :options="serviceOptions" placeholder="service" />
        </div>
        <div
          class="flex h-8 items-center gap-0.5 rounded-md bg-slate-100 p-0.5 dark:bg-slate-800/70"
          role="radiogroup"
          aria-label="Level"
        >
          <button
            v-for="option in levels"
            :key="option.value"
            type="button"
            role="radio"
            :aria-checked="level === option.value"
            class="flex h-full items-center gap-1 rounded px-2 text-xs focus-visible:outline-2 focus-visible:outline-slate-400"
            :class="
              level === option.value
                ? 'bg-white text-slate-900 shadow-xs dark:bg-slate-950 dark:text-slate-100'
                : 'text-slate-500 hover:text-slate-800 dark:text-slate-400 dark:hover:text-slate-200'
            "
            @click="level = option.value"
          >
            {{ option.label }}
            <span
              v-if="option.count"
              class="font-mono text-[10px] tabular-nums"
              :class="option.value === 'error' ? 'text-red-600 dark:text-red-400' : ''"
            >
              {{ option.count }}
            </span>
          </button>
        </div>
        <label class="relative min-w-40 flex-1">
          <Search
            class="pointer-events-none absolute top-1/2 left-2 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
          />
          <input
            v-model="text"
            type="search"
            placeholder="Filter lines"
            aria-label="Filter lines"
            class="h-8 w-full rounded-md border border-slate-200 bg-white pr-2 pl-7 text-xs placeholder:text-slate-400 focus-visible:border-slate-400 focus-visible:outline-none dark:border-slate-700 dark:bg-slate-900 dark:placeholder:text-slate-500 dark:focus-visible:border-slate-500"
          />
        </label>
        <!-- Status and close travel together, so a narrow drawer never
             strands the close button on a line of its own. -->
        <span class="ml-auto flex shrink-0 items-center gap-1">
          <span class="flex items-center gap-1.5 text-[11px] text-slate-400">
            <span
              class="h-1.5 w-1.5 rounded-full"
              :class="live ? 'animate-pulse bg-emerald-500' : 'bg-slate-400'"
            />
            {{ live ? "Following" : "Paused" }}
            <template v-if="filtering"> · {{ shownLines }} of {{ lines.length }}</template>
            <template v-else-if="lines.length"> · {{ lines.length }} lines</template>
          </span>
          <button
            type="button"
            class="rounded p-1 text-slate-400 hover:text-slate-700 dark:hover:text-slate-200"
            aria-label="Stop following this service"
            title="Stop following this service"
            @click="store.closeLogs()"
          >
            <X class="h-3.5 w-3.5" />
          </button>
        </span>
      </div>

      <div class="relative min-h-0 flex-1">
        <div
          ref="scroller"
          class="h-full overflow-y-auto px-3 pb-2 font-mono text-[11px] leading-[1.6] text-slate-600 dark:text-slate-300"
          role="log"
          @scroll="onScroll"
        >
          <div
            v-for="row in rows"
            :key="row.at"
            class="flex items-start gap-2"
            :class="
              levelClass[row.level] || (row.stderr ? 'text-amber-700 dark:text-amber-400' : '')
            "
          >
            <span class="min-w-0 flex-1 break-all whitespace-pre-wrap"
              ><AnsiText :text="row.message"
            /></span>
            <span
              v-if="row.count > 1"
              class="shrink-0 rounded bg-slate-200 px-1 text-[10px] text-slate-600 tabular-nums dark:bg-slate-800 dark:text-slate-300"
              :title="`Repeated ${row.count} times in a row`"
            >
              ×{{ row.count }}
            </span>
          </div>
          <p v-if="!lines.length" class="text-slate-400">waiting for output…</p>
          <p v-else-if="!rows.length" class="text-slate-400">No line matches.</p>
        </div>
        <button
          v-if="!live"
          type="button"
          class="absolute right-4 bottom-2 flex items-center gap-1 rounded-full bg-slate-900 px-2.5 py-1 text-[11px] text-white shadow-md hover:bg-slate-700 dark:bg-slate-100 dark:text-slate-900 dark:hover:bg-white"
          @click="toLatest"
        >
          <ArrowDown class="h-3 w-3" />
          {{ unseen ? `${unseen} new` : "Latest" }}
        </button>
      </div>
    </template>

    <div v-else class="px-3 py-1 text-xs text-slate-500 dark:text-slate-400">
      <template v-if="selectedProject && offered.length">
        <p>Follow a service of {{ selectedProject.name }}:</p>
        <div class="mt-2 flex flex-wrap gap-1.5">
          <button
            v-for="s in offered"
            :key="s.name"
            type="button"
            class="rounded-md bg-slate-100 px-2.5 py-1 text-slate-700 hover:bg-slate-200 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
            @click="store.openLogs(selectedProject.id, s.name)"
          >
            {{ s.name }}
          </button>
        </div>
      </template>
      <p v-else>
        A service's live output shows here. Choose Logs on a service in a project to follow it.
      </p>
    </div>
  </div>
</template>
