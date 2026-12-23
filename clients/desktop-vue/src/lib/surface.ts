// The surfaces a page is built from. One card style everywhere, so a page
// reads as a set of related blocks rather than loose rows on the background.

/** A card on a page. */
export const panelClass =
  "rounded-lg border border-slate-200 bg-white p-3 dark:border-slate-800 dark:bg-slate-900";

/** The heading of a card, or of a part of the side panel. */
export const panelTitleClass =
  "flex items-center gap-1.5 text-xs font-semibold text-slate-600 dark:text-slate-300";

/** A card holding a table or a list, whose rows bring their own padding. */
export const cardClass =
  "rounded-lg border border-slate-200 bg-white dark:border-slate-800 dark:bg-slate-900";

/** The heading along the top of one. */
export const cardTitleClass =
  "flex items-center gap-1.5 px-3 py-2.5 text-xs font-semibold text-slate-700 dark:text-slate-200";

/** A name for part of what it sits above, one step down from a title. */
export const groupLabelClass = "text-[11px] font-medium text-slate-500 dark:text-slate-400";

/** The row of figures at the top of a page. */
export const tileGridClass = "grid grid-cols-3 gap-3";
