/** Arrow keys walk the rows of the list they were pressed in, so a page's
 * outline can be read without the mouse. True when the key was used. */
export function walkRows(event: KeyboardEvent): boolean {
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return false;
  const target = event.target as HTMLElement;
  if (!target.matches("[data-outline-row]")) return false;
  const rows = [
    ...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>("[data-outline-row]"),
  ];
  const next = rows[rows.indexOf(target) + (event.key === "ArrowDown" ? 1 : -1)];
  if (!next) return false;
  event.preventDefault();
  next.focus();
  return true;
}
