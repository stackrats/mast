// The order a workspace starts in, and where each member stands in it.
//
// Mirrors the engine's `workspace::topo_layers`: members of a step start
// together once every earlier step is ready, ids within a step are sorted the
// way the engine sorts them, dependencies outside the workspace are ignored,
// and a member that fails blocks everything that depends on it.

import type { ProjectId, ProjectStatus, WorkspaceMember } from "../bindings";

/** Steps in start order, or null when the dependencies form a cycle (the
 * engine refuses to start those, and says so in `graphError`). */
export function startSteps(members: WorkspaceMember[]): ProjectId[][] | null {
  const ids = new Set(members.map((m) => m.project));
  const remaining = new Map(
    members.map((m) => [
      m.project,
      new Set(m.dependsOn.filter((d) => ids.has(d) && d !== m.project)),
    ]),
  );
  const steps: ProjectId[][] = [];
  while (remaining.size > 0) {
    const ready = [...remaining.entries()]
      .filter(([, deps]) => deps.size === 0)
      .map(([id]) => id)
      .sort();
    if (ready.length === 0) return null;
    for (const id of ready) remaining.delete(id);
    for (const deps of remaining.values()) for (const id of ready) deps.delete(id);
    steps.push(ready);
  }
  return steps;
}

export interface MemberState {
  status: ProjectStatus;
  /** A host app idled out: it starts again on its next request. */
  sleeping: boolean;
}

export type Readiness =
  | { kind: "ready" }
  | { kind: "starting" }
  | { kind: "partial" }
  | { kind: "failed" }
  | { kind: "sleeping" }
  /** Stopped behind a failure; `by` names the members that failed. */
  | { kind: "blocked"; by: ProjectId[] }
  /** The workspace is starting and this member's turn has not come;
   * `on` is what it waits for, empty when it goes next. */
  | { kind: "waiting"; on: ProjectId[] }
  | { kind: "stopped" };

/**
 * Where one member stands. `starting` says the workspace itself is being
 * brought up, which is what turns a stopped member into a waiting one.
 */
export function readiness(
  member: WorkspaceMember,
  members: WorkspaceMember[],
  state: (id: ProjectId) => MemberState | undefined,
  starting: boolean,
): Readiness {
  const own = state(member.project);
  if (own?.sleeping) return { kind: "sleeping" };
  switch (own?.status) {
    case "running":
      return { kind: "ready" };
    case "starting":
      return { kind: "starting" };
    case "degraded":
      return { kind: "partial" };
    case "failed":
      return { kind: "failed" };
  }
  const ids = new Set(members.map((m) => m.project));
  const depsOf = (id: ProjectId) =>
    (members.find((m) => m.project === id)?.dependsOn ?? []).filter((d) => ids.has(d) && d !== id);
  // A failure anywhere upstream blocks this member, and the failure is
  // what to name: "blocked by storefront" helps less than what broke.
  const failed = new Set<ProjectId>();
  const seen = new Set<ProjectId>();
  const walk = (id: ProjectId) => {
    for (const dep of depsOf(id)) {
      if (seen.has(dep)) continue;
      seen.add(dep);
      const status = state(dep)?.status;
      if (status === "failed") failed.add(dep);
      // Only a stopped dependency can itself be stuck behind a failure; one
      // that is up has already got past whatever is upstream of it.
      else if (status === "stopped" && !state(dep)?.sleeping) walk(dep);
    }
  };
  walk(member.project);
  if (failed.size) return { kind: "blocked", by: [...failed].sort() };
  if (starting) {
    const on = depsOf(member.project).filter((d) => {
      const dep = state(d);
      return dep?.status !== "running" && !dep?.sleeping;
    });
    return { kind: "waiting", on };
  }
  return { kind: "stopped" };
}

export function readinessLabel(r: Readiness, name: (id: ProjectId) => string): string {
  const names = (ids: ProjectId[]) => ids.map(name).join(", ");
  switch (r.kind) {
    case "ready":
      return "Ready";
    case "starting":
      return "Starting · waiting until ready";
    case "partial":
      return "Partly up";
    case "failed":
      return "Failed";
    case "sleeping":
      return "Sleeping · wakes on request";
    case "blocked":
      return `Blocked · ${names(r.by)} failed`;
    case "waiting":
      return r.on.length ? `Waiting for ${names(r.on)}` : "Up next";
    case "stopped":
      return "Stopped";
  }
}
