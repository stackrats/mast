<script setup lang="ts">
// One thing in an outline: a service, a process, a command. The whole row
// selects it for the inspector; buttons inside it act without selecting.
const {
  name,
  sub = "",
  selected = false,
  wrap = false,
} = defineProps<{
  name: string;
  sub?: string;
  selected?: boolean;
  /** For a name that is a sentence: show all of it, over lines if need be. */
  wrap?: boolean;
}>();
const emit = defineEmits<{ select: [] }>();
</script>

<template>
  <div
    role="button"
    tabindex="0"
    data-outline-row
    :aria-pressed="selected"
    class="group flex min-h-11 cursor-pointer items-center gap-3 rounded-lg px-2.5 py-1.5 outline-none focus-visible:ring-2 focus-visible:ring-slate-400"
    :class="
      selected
        ? 'bg-slate-100 dark:bg-slate-800'
        : 'hover:bg-slate-100/60 dark:hover:bg-slate-800/50'
    "
    @click="emit('select')"
    @keydown.enter.self.prevent="emit('select')"
    @keydown.space.self.prevent="emit('select')"
  >
    <span
      v-if="$slots.icon"
      class="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-slate-500 dark:text-slate-300"
      :class="selected ? 'bg-white dark:bg-slate-700' : 'bg-slate-100 dark:bg-slate-800'"
    >
      <slot name="icon" />
    </span>
    <span class="min-w-0 flex-1">
      <span
        class="flex items-center gap-1.5 text-[13px] font-medium text-slate-800 dark:text-slate-100"
      >
        <span :class="wrap ? 'min-w-0 break-words' : 'truncate'">{{ name }}</span>
        <slot name="badges" />
      </span>
      <span class="block truncate text-[11px] text-slate-500 dark:text-slate-400">
        <slot name="sub">{{ sub }}</slot>
      </span>
    </span>
    <slot name="meta" />
    <!-- Room for two buttons whether there are two or one, so what is beside
         them lines up from row to row. -->
    <span
      v-if="$slots.actions"
      class="flex min-w-15 shrink-0 items-center justify-end gap-1"
      @click.stop
    >
      <slot name="actions" />
    </span>
    <span class="flex w-3 shrink-0 items-center justify-center">
      <slot name="status" />
    </span>
  </div>
</template>
