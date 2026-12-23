<script setup lang="ts">
import { ChevronRight } from "lucide-vue-next";

import { useFold } from "../../lib/outlineFold";
import Hint from "./Hint.vue";

// A titled part of a page's outline that folds shut to one line. Folded, the
// summary still says what is in it — "2 of 3 running", "HTTPS on · PHP 8.4" —
// so a closed section is a short answer rather than a hidden one.
const {
  id,
  title,
  summary = "",
  hint,
  defaultFolded = false,
} = defineProps<{
  id: string;
  title: string;
  summary?: string;
  hint?: string;
  defaultFolded?: boolean;
}>();

const folded = useFold(id, defaultFolded);
</script>

<template>
  <section>
    <div class="flex min-h-8 items-center gap-1.5">
      <button
        type="button"
        class="flex min-w-0 items-center gap-1.5 rounded-md py-1 text-left focus-visible:outline-2 focus-visible:outline-slate-400"
        :aria-expanded="!folded"
        @click="folded = !folded"
      >
        <ChevronRight
          class="h-3.5 w-3.5 shrink-0 text-slate-400 transition-transform"
          :class="folded ? '' : 'rotate-90'"
        />
        <span class="shrink-0 text-xs font-semibold text-slate-700 dark:text-slate-200">
          {{ title }}
        </span>
        <span class="min-w-0 truncate text-xs text-slate-400">{{ summary }}</span>
      </button>
      <!-- Beside what it explains, as every other hint is. -->
      <Hint v-if="hint" :text="hint" class="shrink-0" />
      <div v-if="$slots.actions" class="ml-auto flex shrink-0 items-center gap-1">
        <slot name="actions" />
      </div>
    </div>
    <div v-if="!folded" class="mt-0.5">
      <slot />
    </div>
  </section>
</template>
