<script setup lang="ts">
// What coding agents are doing across every project (ADR-0012): the totals,
// a Clean up for everything they left, and each project's activity — the
// same section its card shows. Everything here keeps running after the
// session that started it is gone, which is the whole reason it needs a page.
import { computed, ref } from "vue";
import { Bot, Brush, GitBranch, TriangleAlert } from "lucide-vue-next";

import { cleanupPlan, hasActivity, hostProcessesWatched, overview } from "../lib/agents";
import { panelClass, tileGridClass } from "../lib/surface";
import { formatBytes } from "../lib/usage";
import { useEngineStore } from "../stores/engine";
import AgentsCleanupDialog from "./AgentsCleanupDialog.vue";
import ProjectAgents from "./ProjectAgents.vue";
import Button from "./ui/Button.vue";
import PageHeader from "./ui/PageHeader.vue";
import StatTile from "./ui/StatTile.vue";
import Tooltip from "./ui/Tooltip.vue";

const store = useEngineStore();

const busy = computed(() => store.projects.filter(hasActivity));
const quiet = computed(() => store.projects.filter((p) => !hasActivity(p)));
const totals = computed(() => overview(store.projects));
const watched = hostProcessesWatched();
const cleanable = computed(() => cleanupPlan(store.projects, Date.now()).length > 0);
const cleanupOpen = ref(false);
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col">
    <PageHeader title="Agents">
      <template #lead><Bot class="h-4 w-4 shrink-0 text-slate-400" /></template>
      <template #sub>
        <span>
          Coding agents in your projects, the worktrees they make, and what they leave running.
        </span>
      </template>
      <template #actions>
        <Tooltip :text="cleanable ? 'Clean up what agents left behind…' : 'Nothing to clean up'">
          <Button
            variant="outline"
            size="icon"
            aria-label="Clean up"
            :disabled="store.readOnly || !cleanable"
            @click="cleanupOpen = true"
          >
            <Brush class="h-3.5 w-3.5" />
          </Button>
        </Tooltip>
      </template>
    </PageHeader>

    <div class="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
      <p
        v-if="!watched"
        class="rounded-md border border-slate-200 bg-slate-50 p-2 text-xs text-slate-600 dark:border-slate-800 dark:bg-slate-900 dark:text-slate-300"
      >
        Processes on this machine are watched on Linux only for now. Worktrees, their containers and
        what runs in app containers are listed here everywhere.
      </p>

      <div :class="tileGridClass">
        <StatTile label="Sessions">
          <template #icon><Bot class="h-3 w-3" /></template>
          {{ totals.sessions }}
          <template #sub>{{ watched ? "working now" : "not watched here" }}</template>
        </StatTile>
        <StatTile label="Worktrees">
          <template #icon><GitBranch class="h-3 w-3" /></template>
          {{ totals.worktrees }}
          <template #sub>
            <span v-if="totals.missingWorktrees" class="text-amber-600 dark:text-amber-400">
              {{ totals.missingWorktrees }} with the directory gone
            </span>
            <template v-else-if="totals.worktreeStacks">
              {{ totals.worktreeStacks }} running containers
            </template>
            <template v-else>across all projects</template>
          </template>
        </StatTile>
        <StatTile label="Left running">
          <template #icon><TriangleAlert class="h-3 w-3" /></template>
          <span :class="totals.leftovers ? 'text-amber-600 dark:text-amber-400' : ''">
            {{ totals.leftovers }}
          </span>
          <template #sub>
            {{
              totals.leftovers ? `holding ${formatBytes(totals.leftoverBytes)}` : "nothing orphaned"
            }}
          </template>
        </StatTile>
      </div>

      <section
        v-if="busy.length === 0"
        class="rounded-lg border border-dashed border-slate-300 p-8 text-center dark:border-slate-700"
      >
        <p class="text-sm text-slate-600 dark:text-slate-300">
          No agent activity in your projects.
        </p>
        <p class="mt-1 text-xs text-slate-400">
          When an agent works in a project, makes a worktree or leaves something running, it shows
          up here.
        </p>
      </section>

      <section v-for="project in busy" :key="project.id" :class="panelClass">
        <button
          class="mb-3 block max-w-full min-w-0 text-left"
          @click="store.selection = { kind: 'project', id: project.id }"
        >
          <p
            class="truncate text-sm font-semibold text-slate-800 hover:underline dark:text-slate-200"
          >
            {{ project.name }}
          </p>
          <p class="truncate font-mono text-[11px] text-slate-400">{{ project.path }}</p>
        </button>
        <ProjectAgents :project="project" />
      </section>

      <p v-if="busy.length && quiet.length" class="text-xs text-slate-400">
        Nothing from agents in {{ quiet.map((p) => p.name).join(", ") }}.
      </p>

      <AgentsCleanupDialog v-model:open="cleanupOpen" />
    </div>
  </div>
</template>
