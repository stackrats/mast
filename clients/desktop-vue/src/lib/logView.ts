// Reading a service's log: what level a line is, which lines a filter keeps,
// and folding a line that repeats into one row with a count.
//
// Containers do not say what level a line is, so this reads it from the
// words, the way a person skimming would. stderr alone says nothing: plenty
// of servers write every ordinary line there.

import { stripAnsi } from "./ansi";

export type LogLevel = "error" | "warning" | "info";

/** Which lines a level chip keeps: the chosen level and anything worse. */
export type LevelFilter = "all" | "warning" | "error";

const ERROR = /\b(error|fatal|panic|exception|critical|crit|emergency|emerg|alert)\b/i;
const WARNING = /\b(warn|warning|deprecated|notice)\b/i;

export function lineLevel(message: string): LogLevel {
  const text = stripAnsi(message);
  if (ERROR.test(text)) return "error";
  if (WARNING.test(text)) return "warning";
  return "info";
}

export function keeps(filter: LevelFilter, level: LogLevel): boolean {
  if (filter === "all") return true;
  if (filter === "warning") return level !== "info";
  return level === "error";
}

export interface LogRow {
  /** Number of the first line this row stands for, counted from the start of
   * the stream: stable while old lines drop out of a bounded buffer. */
  at: number;
  message: string;
  stderr: boolean;
  level: LogLevel;
  /** How many identical lines in a row this one stands for. */
  count: number;
}

/**
 * The rows to show: lines the level and text filters keep, with runs of the
 * same line folded into one. A run is judged on what is shown, so a repeat
 * split by lines the filter hides still folds.
 */
export function logRows(
  lines: { message: string; stderr: boolean }[],
  level: LevelFilter,
  text: string,
  /** Lines that came before `lines[0]` and were dropped. */
  dropped = 0,
): LogRow[] {
  const needle = text.trim().toLowerCase();
  const rows: LogRow[] = [];
  lines.forEach((line, index) => {
    const at = dropped + index;
    const lineLevelValue = lineLevel(line.message);
    if (!keeps(level, lineLevelValue)) return;
    if (needle && !stripAnsi(line.message).toLowerCase().includes(needle)) return;
    const last = rows.at(-1);
    if (last && last.message === line.message && last.stderr === line.stderr) {
      last.count += 1;
      return;
    }
    rows.push({ at, message: line.message, stderr: line.stderr, level: lineLevelValue, count: 1 });
  });
  return rows;
}

/** Lines at each level, for the chips' counts. */
export function levelCounts(lines: { message: string }[]): Record<LogLevel, number> {
  const counts = { error: 0, warning: 0, info: 0 };
  for (const line of lines) counts[lineLevel(line.message)] += 1;
  return counts;
}
