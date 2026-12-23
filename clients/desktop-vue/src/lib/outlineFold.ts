import { computed, reactive, type WritableComputedRef } from "vue";

import { loadOutlineFolded, saveOutlineFolded } from "./prefs";

// One record for every outline on every page: folding Configuration shut on
// one project is a statement about Configuration, not about that project.
const folded = reactive(loadOutlineFolded());

/** Whether section `id` is folded, starting from `byDefault` until the user
 * says otherwise, and remembered once they do. */
export function useFold(id: string, byDefault: boolean): WritableComputedRef<boolean> {
  return computed({
    get: () => folded[id] ?? byDefault,
    set: (value: boolean) => {
      folded[id] = value;
      saveOutlineFolded({ ...folded });
    },
  });
}
