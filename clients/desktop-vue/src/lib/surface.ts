// The surfaces a page is built from. One card style everywhere, so a page
// reads as a set of related blocks rather than loose rows on the background.

/** A section of a page: services, processes, start order, activity. */
export const panelClass =
  "rounded-lg border border-slate-200 bg-white p-3 dark:border-slate-800 dark:bg-slate-900";

/** A section's heading, inside its panel. */
export const panelTitleClass =
  "flex items-center gap-1.5 text-xs font-semibold text-slate-600 dark:text-slate-300";

/** The row of figures under a page's header: two across, four when there is room. */
export const tileGridClass = "grid grid-cols-2 gap-3 @2xl:grid-cols-4";
