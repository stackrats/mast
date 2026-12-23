<script lang="ts">
import { ref } from "vue";

import { loadSidePanelWidth } from "../../lib/prefs";

// One width for every page: the divider stays where it was put as you move
// between a project, its workspace and Diagnose.
const width = ref(loadSidePanelWidth());
</script>

<script setup lang="ts">
// The right-hand side of a page: the details of whatever its list has
// selected, or the page's overview. Dragged wider or narrower by its edge,
// like the sidebar. In a narrow window it stacks under the list instead, and
// a selection takes the whole width, with a way back.
import { onBeforeUnmount } from "vue";
import { ArrowLeft } from "lucide-vue-next";

import { SIDE_PANEL_MAX_SHARE, sidePanelWidth } from "../../lib/layout";
import { saveSidePanelWidth } from "../../lib/prefs";

const { back = undefined } = defineProps<{
  /** What the narrow window's way back says; leave out when there is nothing
   * to go back to. */
  back?: string;
}>();
const emit = defineEmits<{ back: [] }>();

const panel = ref<HTMLElement | null>(null);
let stopDrag: (() => void) | null = null;

function startDrag(event: MouseEvent) {
  const page = panel.value?.parentElement?.getBoundingClientRect();
  if (!page) return;
  event.preventDefault();
  const move = (e: MouseEvent) => {
    width.value = sidePanelWidth(page.right - e.clientX, page.width);
  };
  stopDrag = () => {
    stopDrag = null;
    saveSidePanelWidth(width.value);
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", up);
  };
  const up = () => stopDrag?.();
  window.addEventListener("mousemove", move);
  window.addEventListener("mouseup", up);
}

onBeforeUnmount(() => stopDrag?.());
</script>

<template>
  <!-- The stored width is what was dragged; the share caps what is shown, so a
       small window borrows room for the list and gives it back when it grows. -->
  <aside
    ref="panel"
    class="relative shrink-0 border-t border-slate-200 bg-slate-50/70 @3xl:flex @3xl:w-(--side-panel) @3xl:max-w-(--side-panel-max) @3xl:flex-col @3xl:border-t-0 @3xl:border-l dark:border-slate-800 dark:bg-slate-900/40"
    :style="{
      '--side-panel': `${width}px`,
      '--side-panel-max': `${SIDE_PANEL_MAX_SHARE * 100}%`,
    }"
  >
    <div class="space-y-4 p-4 text-xs @3xl:min-h-0 @3xl:flex-1 @3xl:overflow-y-auto">
      <button
        v-if="back"
        type="button"
        class="flex items-center gap-1 text-slate-500 hover:text-slate-800 @3xl:hidden dark:text-slate-400 dark:hover:text-slate-200"
        @click="emit('back')"
      >
        <ArrowLeft class="h-3.5 w-3.5" /> {{ back }}
      </button>
      <slot />
    </div>
    <!-- The drag handle, the same one the sidebar has on its other side. -->
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label="Resize the side panel"
      class="absolute top-0 left-0 z-10 hidden h-full w-1.5 cursor-col-resize hover:bg-slate-300/60 @3xl:block dark:hover:bg-neutral-600/60"
      @mousedown="startDrag"
    />
  </aside>
</template>
