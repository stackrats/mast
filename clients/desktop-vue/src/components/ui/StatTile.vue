<script setup lang="ts">
// One figure in the row under a page's header: what it is, the number, and a
// line of context. Clickable when `as` is a button, so the figure that says
// where the app lives can also take you there.
const { as = "div" } = defineProps<{ label: string; as?: "div" | "button" }>();
</script>

<template>
  <component
    :is="as"
    :type="as === 'button' ? 'button' : undefined"
    class="flex min-w-0 flex-col gap-1 rounded-lg border border-slate-200 bg-white px-3 py-2.5 text-left dark:border-slate-800 dark:bg-slate-900"
    :class="
      as === 'button'
        ? 'hover:border-slate-300 focus-visible:outline-2 focus-visible:outline-slate-400 dark:hover:border-slate-700'
        : ''
    "
  >
    <span
      class="flex items-center gap-1.5 text-[11px] font-medium text-slate-500 dark:text-slate-400"
    >
      <slot name="icon" />{{ label }}
    </span>
    <span
      class="flex min-w-0 items-center gap-1.5 text-base font-semibold text-slate-900 tabular-nums dark:text-slate-100"
    >
      <slot />
    </span>
    <span v-if="$slots.sub" class="truncate text-[11px] text-slate-400"><slot name="sub" /></span>
  </component>
</template>
