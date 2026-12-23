// A workspace run's output, read one member at a time.
//
// The engine prefixes every line a member produces with `[name] ` — compose
// output, a host app's build, the readiness probe, its own "start failed"
// verdict — so one run's interleaved stream splits back into each member's
// story. The inspector shows the failing part of that story and offers the
// first source location in it.

import { CONTAINER_ROOT } from "./fileLinks";

const PREFIX_RE = /^\[([^\]\n]+)\] ?(.*)$/s;

/** The member a workspace line belongs to, and the line without its prefix.
 * Compose's own `[+] Running 3/3` is not a member: a name starts with a
 * letter or digit. */
export function memberOf(line: string): { member: string; rest: string } | null {
  const hit = PREFIX_RE.exec(line);
  if (!hit) return null;
  const member = hit[1]!;
  if (!/^\w[\w .-]*$/.test(member)) return null;
  return { member, rest: hit[2] ?? "" };
}

const ERROR_RE = /\berror\b|\bfatal\b|exception|\bpanicked\b|\bfailed\b/i;

/**
 * The lines worth showing for a failure: from the first error-looking line
 * of the last stretch of output, at most `max` of them. With nothing that
 * looks like an error, the tail.
 */
export function failureExcerpt(lines: string[], max = 6): string[] {
  const window = lines.slice(-40);
  const first = window.findIndex((line) => ERROR_RE.test(line));
  if (first < 0) return window.slice(-max);
  return window.slice(first, first + max);
}

export interface SourceRef {
  /** Project-relative, never absolute and never climbing out. */
  file: string;
  line: number | null;
}

// rustc: `  --> src/billing.rs:88:17`
const RUST_RE = /-->\s+([^\s:]+\.[A-Za-z0-9]+):(\d+)(?::\d+)?/;
// go, tsc, eslint and most compilers: `./cmd/api/main.go:12:5: …` at the
// start of the line. On Windows both write `src\billing.rs`.
const LEADING_RE = /^\s*((?:\.[\\/])?[\w\-./\\]+\.[A-Za-z0-9]+):(\d+)(?::\d+)?\b/;
// Sail's mount point, which is a project file one prefix away.
const CONTAINER_RE = new RegExp(
  `${CONTAINER_ROOT.replace(/[./]/g, "\\$&")}([\\w\\-./]*?\\.[A-Za-z0-9]+)(?:\\((\\d+)\\)|:(\\d+))?`,
);

function inside(file: string): string | null {
  const clean = file.replaceAll("\\", "/").replace(/^\.\//, "");
  if (!clean || clean.startsWith("/") || clean.split("/").includes("..")) return null;
  return clean;
}

function refIn(line: string): SourceRef | null {
  const container = CONTAINER_RE.exec(line);
  if (container) {
    const at = container[2] ?? container[3];
    return { file: container[1]!, line: at ? Number(at) : null };
  }
  for (const re of [RUST_RE, LEADING_RE]) {
    const hit = re.exec(line);
    if (!hit) continue;
    const file = inside(hit[1]!);
    if (file) return { file, line: Number(hit[2]) };
  }
  return null;
}

/** The first source location an error points at: searched from the first
 * error-looking line onwards, so a warning's location earlier in a build
 * does not win over the error that stopped it. */
export function sourceRef(lines: string[]): SourceRef | null {
  const first = lines.findIndex((line) => ERROR_RE.test(line));
  for (const line of first < 0 ? lines : lines.slice(first)) {
    const ref = refIn(line);
    if (ref) return ref;
  }
  return null;
}

/** "billing.rs:88" — the file's own name is what a button has room for. */
export function refLabel(ref: SourceRef): string {
  const name = ref.file.split("/").pop() ?? ref.file;
  return ref.line != null ? `${name}:${ref.line}` : name;
}
