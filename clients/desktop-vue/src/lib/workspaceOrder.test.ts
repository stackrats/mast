import { describe, expect, it } from "vite-plus/test";

import type { ProjectStatus, WorkspaceMember } from "../bindings";
import { type MemberState, readiness, readinessLabel, startSteps } from "./workspaceOrder";

const m = (project: string, ...dependsOn: string[]): WorkspaceMember => ({ project, dependsOn });

function states(map: Record<string, ProjectStatus | "sleeping">) {
  return (id: string): MemberState | undefined => {
    const s = map[id];
    if (!s) return undefined;
    return s === "sleeping"
      ? { status: "stopped", sleeping: true }
      : { status: s, sleeping: false };
  };
}

describe("workspace start order", () => {
  it("steps through dependencies, sorting within a step like the engine", () => {
    const members = [m("web", "api", "auth"), m("auth"), m("api", "db"), m("db")];
    expect(startSteps(members)).toEqual([["auth", "db"], ["api"], ["web"]]);
  });

  it("ignores dependencies outside the workspace and on itself", () => {
    expect(startSteps([m("a", "elsewhere", "a"), m("b", "a")])).toEqual([["a"], ["b"]]);
  });

  it("gives up on a cycle", () => {
    expect(startSteps([m("a", "b"), m("b", "a")])).toBeNull();
  });
});

describe("member readiness", () => {
  const members = [m("db"), m("api", "db"), m("web", "api"), m("docs")];

  it("names the failure upstream, not the stopped member in between", () => {
    const at = states({ db: "failed", api: "stopped", web: "stopped", docs: "stopped" });
    expect(readiness(members[2]!, members, at, false)).toEqual({ kind: "blocked", by: ["db"] });
    expect(readiness(members[3]!, members, at, false)).toEqual({ kind: "stopped" });
  });

  it("is not blocked by a failure behind a dependency that is already up", () => {
    const at = states({ db: "failed", api: "running", web: "stopped" });
    expect(readiness(members[2]!, members, at, false)).toEqual({ kind: "stopped" });
  });

  it("waits on what is not up yet while the workspace starts", () => {
    const at = states({ db: "starting", api: "stopped", web: "stopped", docs: "stopped" });
    expect(readiness(members[1]!, members, at, true)).toEqual({ kind: "waiting", on: ["db"] });
    expect(readiness(members[3]!, members, at, true)).toEqual({ kind: "waiting", on: [] });
  });

  it("counts a sleeping dependency as available", () => {
    const at = states({ db: "sleeping", api: "stopped" });
    expect(readiness(members[1]!, members, at, true)).toEqual({ kind: "waiting", on: [] });
    expect(readiness(members[0]!, members, at, true)).toEqual({ kind: "sleeping" });
  });

  it("reads as a sentence", () => {
    const name = (id: string) => id.toUpperCase();
    expect(readinessLabel({ kind: "blocked", by: ["db", "cache"] }, name)).toBe(
      "Blocked · DB, CACHE failed",
    );
    expect(readinessLabel({ kind: "waiting", on: [] }, name)).toBe("Up next");
    expect(readinessLabel({ kind: "waiting", on: ["db"] }, name)).toBe("Waiting for DB");
  });
});
