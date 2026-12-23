<script setup lang="ts">
// The top of every page: what you are looking at, a line about it, and what
// you can do to all of it. One component, so the title sits in the same place
// and the actions are under the same corner whichever page is open.
defineProps<{ title: string }>();
</script>

<template>
  <!-- Wraps. With `flex-wrap` and a minimum basis the title column claims the
       whole first row when it cannot share one with the buttons. A page with a
       row of its own under the title needs more room before it shares. -->
  <header
    class="flex shrink-0 flex-wrap items-start justify-between gap-x-4 gap-y-2 border-b border-slate-200 px-5 pt-4 pb-3 dark:border-slate-800"
  >
    <div class="min-w-0 flex-1" :class="$slots.default ? 'basis-80' : 'basis-60'">
      <!-- nowrap + truncating title: late-arriving badges (git info lands
           after the first reconcile) may shorten the name but never re-wrap
           the header, so nothing below jumps. -->
      <div class="flex min-h-7 items-center gap-2 overflow-hidden">
        <slot name="lead" />
        <h1 class="truncate text-lg font-bold tracking-tight text-slate-900 dark:text-slate-100">
          {{ title }}
        </h1>
        <slot name="badges" />
      </div>
      <div
        v-if="$slots.sub"
        class="mt-1 flex min-w-0 items-center gap-1.5 text-xs text-slate-500 dark:text-slate-400"
      >
        <slot name="sub" />
      </div>
      <slot />
    </div>
    <div v-if="$slots.actions" class="flex shrink-0 flex-wrap items-center gap-1.5">
      <slot name="actions" />
    </div>
  </header>
</template>
