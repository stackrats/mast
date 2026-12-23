<script setup lang="ts">
// Everything running in the project's app container beyond its own startup,
// one row per process tree, with who started it. Mast's own commands show
// green; anything else — a copy an earlier Mast session left behind, a
// terminal's `sail artisan horizon`, an agent's background job — shows amber
// because each `docker exec` leaves its processes running when its client
// goes, and they otherwise hold memory and do their work twice without a
// trace on the page. Every row has a Stop; how to stop one depends on who
// runs it, which the project page knows.
import { computed, onScopeDispose, ref } from "vue";
import { Terminal } from "lucide-vue-next";

import type { ContainerRun, ProjectSummary } from "../bindings";
import { needsAttention, orderedRuns, ownerLabel, runFacts, runKey } from "../lib/containerRuns";
import { useEngineStore } from "../stores/engine";
import OutlineRow from "./ui/OutlineRow.vue";
import OutlineSection from "./ui/OutlineSection.vue";
import RunControls from "./ui/RunControls.vue";

const {
  project,
  selected = null,
  stopping,
  locked,
} = defineProps<{
  project: ProjectSummary;
  /** The run open in the side panel, by `runKey`. */
  selected?: string | null;
  /** On its way down. */
  stopping: (run: ContainerRun) => boolean;
  /** Cannot be stopped right now. */
  locked: (run: ContainerRun) => boolean;
}>();
const emit = defineEmits<{ select: [key: string]; stop: [run: ContainerRun] }>();
const store = useEngineStore();

const runs = computed(() => orderedRuns(project.containerRuns ?? []));
const summary = computed(() => {
  const foreign = runs.value.filter(needsAttention).length;
  return foreign
    ? `${runs.value.length} running · ${foreign} not started by Mast`
    : `${runs.value.length} running`;
});

// Ages read in minutes and hours; a coarse clock is enough.
const now = ref(Date.now());
const timer = setInterval(() => (now.value = Date.now()), 30_000);
onScopeDispose(() => clearInterval(timer));
</script>

<template>
  <OutlineSection
    v-if="runs.length > 0"
    id="container-runs"
    title="In the app container"
    :summary="summary"
    hint="Everything running inside the app container beyond its own startup, grouped by what started it. Green is a command Mast is running. Amber is anything else — a copy an earlier Mast session left behind, something started from a terminal or by an agent — which keeps running after whatever started it is gone."
  >
    <OutlineRow
      v-for="run in runs"
      :key="runKey(run)"
      :name="run.title"
      :sub="`${ownerLabel(run.owner)} · ${runFacts(run, now)}`"
      :selected="selected === runKey(run)"
      @select="emit('select', runKey(run))"
    >
      <template #icon><Terminal class="h-3.5 w-3.5" /></template>
      <template v-if="!store.readOnly" #actions>
        <RunControls
          :name="run.title"
          stop
          :stop-text="`Stop ${run.title} and everything it started`"
          :pending="stopping(run)"
          :disabled="locked(run)"
          @stop="emit('stop', run)"
        />
      </template>
      <template #status>
        <span
          class="h-2 w-2 rounded-full"
          :class="needsAttention(run) ? 'bg-amber-500' : 'bg-emerald-500'"
        />
      </template>
    </OutlineRow>
  </OutlineSection>
</template>
