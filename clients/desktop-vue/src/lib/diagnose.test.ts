import { describe, expect, it } from "vite-plus/test";

import type { DiagnosticFinding } from "../bindings";
import { findingKey, orderIssues, stillReported } from "./diagnose";

function finding(over: Partial<DiagnosticFinding>): DiagnosticFinding {
  return {
    check: "env",
    severity: "warning",
    title: "APP_KEY is empty",
    detail: "",
    project: "p1",
    projectName: "storefront",
    repair: { id: "generate-key", title: "Generate", risk: "safe", description: "", arg: null },
    ...over,
  };
}

describe("diagnose issue list", () => {
  it("leads with fixes for failed operations, then by severity", () => {
    const note = finding({ check: "a", severity: "info" });
    const error = finding({ check: "b", severity: "error" });
    const warning = finding({ check: "c", severity: "warning" });
    const op = finding({ check: "operation-failure", severity: "error" });
    const issues = orderIssues([op], [note, error, warning]);
    expect(issues.map((i) => i.finding.check)).toEqual(["operation-failure", "b", "c", "a"]);
    expect(issues.map((i) => i.fromOperation)).toEqual([true, false, false, false]);
  });

  it("keeps the engine's order within a severity", () => {
    const first = finding({ check: "x", project: "p2" });
    const second = finding({ check: "y", project: "p1" });
    expect(orderIssues([], [first, second]).map((i) => i.finding.check)).toEqual(["x", "y"]);
  });

  it("keeps a choice across runs when only the wording changed", () => {
    const before = finding({ title: "Port 8080 is taken" });
    const after = finding({ title: "Port 8081 is taken" });
    expect(findingKey(before)).toBe(findingKey(after));
  });

  it("tells apart findings without a repair by their title", () => {
    const a = finding({ repair: null, title: "Disk nearly full" });
    const b = finding({ repair: null, title: "Clock skew" });
    expect(findingKey(a)).not.toBe(findingKey(b));
  });

  it("gives duplicate findings distinct keys", () => {
    const same = finding({});
    const keys = orderIssues([], [same, same]).map((i) => i.key);
    expect(new Set(keys).size).toBe(2);
  });

  it("calls a repair verified only once a fresh run stops reporting it", () => {
    const [issue] = orderIssues([], [finding({})]);
    const report = (findings: DiagnosticFinding[]) => ({ takenUnix: 0, checksRun: 4, findings });
    expect(stillReported(report([finding({ title: "reworded" })]), issue!)).toBe(true);
    expect(stillReported(report([finding({ project: "p2" })]), issue!)).toBe(false);
    expect(stillReported(report([]), issue!)).toBe(false);
  });
});
