<script setup lang="ts">
// Start, restart and stop: the same icons in the same order for anything that
// runs — a service, a process, a command, a project, a workspace — so a row
// can be stopped from the list without opening it first. Start and Stop sit
// last, which lines the one you reach for up from row to row.
import { CircleStop, Loader2, Play, RotateCw } from "lucide-vue-next";

import Button from "./Button.vue";
import Tooltip from "./Tooltip.vue";

const {
  name,
  start = false,
  restart = false,
  stop = false,
  pending = false,
  stopWhilePending = false,
  disabled = false,
  stopDisabled = undefined,
  startText = undefined,
  restartText = undefined,
  stopText = undefined,
  size = "icon",
  variant = "ghost",
} = defineProps<{
  /** What the buttons act on, for their tooltips and labels. */
  name: string;
  /** Which of the three make sense right now. */
  start?: boolean;
  restart?: boolean;
  stop?: boolean;
  /** On its way up or down: a spinner stands in for the buttons. */
  pending?: boolean;
  /** Keep Stop beside that spinner, to call off a start that hangs. */
  stopWhilePending?: boolean;
  disabled?: boolean;
  /** For Stop alone, where it may be used while the others may not. */
  stopDisabled?: boolean;
  /** Said instead of "Start <name>" and so on, where there is more to say. */
  startText?: string;
  restartText?: string;
  stopText?: string;
  size?: "icon" | "iconSm";
  variant?: "ghost" | "outline";
}>();
const emit = defineEmits<{ start: []; restart: []; stop: [] }>();
</script>

<template>
  <!-- Clicks end here. The controls sit inside rows that open something when
       clicked, and a greyed-out button passes its click to what is under it. -->
  <span class="flex shrink-0 items-center gap-1" @click.stop>
    <span
      v-if="pending"
      class="flex items-center justify-center"
      :class="size === 'icon' ? 'h-7 w-7' : 'h-6 w-6'"
      role="status"
      :aria-label="`${name} is changing`"
    >
      <Loader2 class="h-3.5 w-3.5 animate-spin text-amber-500" />
    </span>
    <template v-else>
      <Tooltip v-if="restart" :text="restartText ?? `Restart ${name}`">
        <Button
          :variant="variant"
          :size="size"
          :disabled="disabled"
          :aria-label="`Restart ${name}`"
          @click="emit('restart')"
        >
          <RotateCw class="h-3.5 w-3.5" />
        </Button>
      </Tooltip>
      <Tooltip v-if="start" :text="startText ?? `Start ${name}`">
        <Button
          :variant="variant"
          :size="size"
          :disabled="disabled"
          :aria-label="`Start ${name}`"
          @click="emit('start')"
        >
          <Play class="h-3.5 w-3.5" />
        </Button>
      </Tooltip>
    </template>
    <Tooltip v-if="stop && (!pending || stopWhilePending)" :text="stopText ?? `Stop ${name}`">
      <Button
        :variant="variant"
        :size="size"
        :disabled="stopDisabled ?? disabled"
        :aria-label="`Stop ${name}`"
        @click="emit('stop')"
      >
        <CircleStop class="h-3.5 w-3.5 text-red-600 dark:text-red-400" />
      </Button>
    </Tooltip>
  </span>
</template>
