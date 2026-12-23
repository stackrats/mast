<script setup lang="ts">
import { computed, ref } from "vue";
import { CodeXml, Database, Hammer, ScrollText } from "lucide-vue-next";
import type { HostTask, ProjectSummary } from "../bindings";
import { stripAnsi } from "../lib/ansi";
import { useEngineStore } from "../stores/engine";
import Button from "./ui/Button.vue";
import Modal from "./ui/Modal.vue";
import Select from "./ui/Select.vue";

const { project, locked } = defineProps<{ project: ProjectSummary; locked: boolean }>();
const store = useEngineStore();
const app = computed(() => project.hostApp);
const output = ref(false);
const pending = ref<HostTask | null>(null);
const titles: Record<HostTask, string> = {
  setup: "Set up dependencies",
  postgres: "PostgreSQL + Redis",
  mysql: "MySQL + Redis",
  migrate: "Migrate",
  migrationStatus: "Migration status",
  routes: "Routes",
  seed: "Seed",
  test: "Test",
};
const tasks: HostTask[] = ["test", "routes", "migrationStatus", "migrate", "seed"];
const migrations = computed(() => {
  const op = store.operations[project.id];
  if (op?.label !== titles.migrationStatus || op.terminal !== "completed") return null;
  const rows = op.lines
    .map(({ line }) => stripAnsi(line))
    .filter((line) => /\b(pending|ran)\s*$/i.test(line));
  return rows.length ? rows.filter((line) => /\bpending\s*$/i.test(line)).length : null;
});
const confirm = computed(() => {
  switch (pending.value) {
    case "postgres":
    case "mysql":
      return (
        "Create isolated Docker services for this checkout and start them now. Mast adds compose.yaml, fills empty app keys and replaces the database and Redis settings in .env. Existing Compose files are preserved." +
        (pending.value === "mysql"
          ? " The official starters use PostgreSQL. Enable the MySQL driver in your app before continuing."
          : "")
      );
    case "setup":
      return "Create a missing .env and app key, fetch dependencies and run npm install if the project has a frontend. Install scripts run on your machine.";
    case "seed":
      return "Run the project’s seeders against the configured database. They may change existing data.";
    case "migrate":
      return "Apply all pending migrations to the configured database.";
    default:
      return "";
  }
});
function task(value: HostTask) {
  pending.value = value;
  if (!confirm.value) run();
}
function run() {
  const task = pending.value;
  if (!task || locked) return;
  pending.value = null;
  store.setLogsOpen(true);
  store.logsTab = "output";
  void store.runLifecycle(project.id, titles[task], { type: "runHostTask", id: project.id, task });
}
function configure(enabled: boolean, minutes = app.value?.idleMinutes ?? 15) {
  void store.runLifecycle(project.id, "Configure host", {
    type: "configureHost",
    id: project.id,
    enabled,
    idle_minutes: minutes,
  });
}
</script>

<template>
  <section class="space-y-2 py-1 text-xs">
    <div class="flex flex-wrap items-center gap-2">
      <span class="inline-flex items-center gap-1.5 font-medium"
        ><CodeXml class="h-4 w-4" />{{ app ? "Host application" : "Compose application" }}</span
      >
      <span v-if="app?.port" class="font-mono text-slate-500">127.0.0.1:{{ app.port }}</span>
      <Button
        v-if="project.composeProjectName"
        size="sm"
        variant="outline"
        :disabled="locked || !!app?.port || (!app && project.status !== 'stopped')"
        @click="configure(!app)"
      >
        {{ app ? "Use Compose only" : "Run app on host" }}
      </Button>
      <template v-if="app">
        <Button size="sm" variant="outline" @click="output = true"
          ><ScrollText class="h-3.5 w-3.5" />Builds &amp; logs</Button
        >
        <Button
          size="sm"
          variant="outline"
          :disabled="locked || !!project.resolutionError"
          @click="
            store.runLifecycle(project.id, 'Rebuild app', {
              type: 'rebuildProject',
              id: project.id,
            })
          "
          ><Hammer class="h-3.5 w-3.5" />Rebuild</Button
        >
      </template>
    </div>
    <template v-if="app">
      <div v-if="app.issues.length" class="space-y-1 text-amber-700 dark:text-amber-400">
        <p v-for="issue in app.issues" :key="issue">{{ issue }}</p>
      </div>
      <p v-if="app.phase === 'failed'" class="break-words text-red-600 dark:text-red-400">
        {{ app.output.at(-1) || "Build failed. Open Builds & logs for details." }}
      </p>
      <div class="flex flex-wrap items-center gap-1">
        <Button
          v-for="value in tasks"
          :key="value"
          size="sm"
          variant="outline"
          :disabled="locked"
          @click="task(value)"
          >{{ titles[value] }}</Button
        >
      </div>
      <p v-if="migrations !== null" class="text-slate-500 dark:text-slate-400">
        {{
          migrations
            ? migrations + " pending. Choose Migrate to apply them."
            : "All listed migrations have run."
        }}
      </p>
      <details>
        <summary class="cursor-pointer py-1 text-slate-500 dark:text-slate-400">
          Setup, database &amp; idle suspension
        </summary>
        <div class="mt-2 flex flex-wrap items-center gap-1.5">
          <Button
            size="sm"
            variant="outline"
            :disabled="locked || !!app.port"
            @click="task('setup')"
            >{{ titles.setup }}</Button
          >
          <Button
            size="sm"
            variant="outline"
            :disabled="locked || !!app.port"
            @click="task('postgres')"
            ><Database class="h-3 w-3" />{{ titles.postgres }}</Button
          >
          <Button
            size="sm"
            variant="outline"
            :disabled="locked || !!app.port"
            @click="task('mysql')"
            >{{ titles.mysql }}</Button
          >
          <label class="flex items-center gap-2"
            >Sleep
            <Select
              size="sm"
              :disabled="locked || !!app.port"
              :model-value="String(app.idleMinutes)"
              :options="[
                { value: '0', label: 'Never' },
                ...[5, 15, 30, 60].map((n) => ({ value: String(n), label: 'After ' + n + ' min' })),
              ]"
              @update:model-value="(value) => configure(true, Number(value))"
            />
          </label>
        </div>
        <p class="mt-2 text-slate-500 dark:text-slate-400">
          {{
            app.port
              ? "Stop the app to change setup or idle settings."
              : "Each checkout can have its own database and Redis volumes. Existing databases stay on disk when stopped."
          }}
        </p>
      </details>
      <Modal v-model:open="output" title="Builds & logs" wide>
        <p class="mb-2 font-medium">Server · {{ app.phase }}</p>
        <pre
          class="max-h-48 overflow-auto rounded bg-slate-950 p-3 text-xs whitespace-pre-wrap text-slate-100"
          >{{ stripAnsi(app.output.join("\n")) || "No server output yet." }}</pre>
        <details
          v-for="(build, index) in app.builds"
          :key="build.startedUnix + '-' + index"
          :open="index === 0"
          class="mt-3"
        >
          <summary class="cursor-pointer">
            {{ new Date(build.startedUnix * 1000).toLocaleString() }} ·
            {{ build.success === null ? "Compiling" : build.success ? "Succeeded" : "Failed" }}
          </summary>
          <pre
            class="mt-2 max-h-72 overflow-auto rounded bg-slate-950 p-3 text-xs whitespace-pre-wrap text-slate-100"
            >{{ stripAnsi(build.output.join("\n")) }}</pre>
        </details>
      </Modal>
      <Modal
        :open="!!pending"
        :title="pending ? titles[pending] : ''"
        @update:open="
          (value) => {
            if (!value) pending = null;
          }
        "
      >
        <p class="text-sm">{{ confirm }}</p>
        <div class="mt-4 flex justify-end gap-2">
          <Button variant="outline" @click="pending = null">Cancel</Button>
          <Button :disabled="locked" @click="run">Continue</Button>
        </div>
      </Modal>
    </template>
  </section>
</template>
