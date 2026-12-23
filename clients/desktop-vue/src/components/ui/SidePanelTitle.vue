<script setup lang="ts">
// What the side panel is showing: an icon, its name in full, where it stands,
// and its start and stop, in the same places for a service, a process, a
// command, a project or an issue.
import { X } from "lucide-vue-next";

import { iconButtonClass } from "../../lib/menu";

const { name, closable = true } = defineProps<{ name: string; closable?: boolean }>();
const emit = defineEmits<{ close: [] }>();
</script>

<template>
  <div class="flex items-start gap-2.5">
    <span
      class="flex h-8 w-8 shrink-0 items-center justify-center rounded-md bg-white text-slate-500 shadow-xs dark:bg-slate-800 dark:text-slate-300"
    >
      <slot name="icon" />
    </span>
    <div class="min-w-0 flex-1">
      <!-- Wraps rather than truncates: the row it came from may have cut it
           short, and this is where it is read. -->
      <h2 class="text-sm font-semibold break-words text-slate-900 dark:text-slate-100">
        {{ name }}
      </h2>
      <p class="text-slate-500 dark:text-slate-400">
        <!-- In the line of text, so the dot never ends up on a line alone. -->
        <span v-if="$slots.status" class="mr-1.5 inline-flex align-[0.1em]">
          <slot name="status" />
        </span>
        <slot name="sub" />
      </p>
    </div>
    <div class="flex shrink-0 items-center gap-1">
      <slot name="actions" />
      <button
        v-if="closable"
        type="button"
        :class="iconButtonClass"
        aria-label="Close"
        @click="emit('close')"
      >
        <X class="h-3.5 w-3.5" />
      </button>
    </div>
  </div>
</template>
