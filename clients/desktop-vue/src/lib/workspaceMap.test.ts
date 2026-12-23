import { describe, expect, it } from "vite-plus/test";

import type { WorkspaceMember } from "../bindings";
import { fitNodeWidth, lineage, mapLayout, NODE_HEIGHT, NODE_WIDTH } from "./workspaceMap";
import { startSteps } from "./workspaceOrder";

// identity ← billing-api ← admin, identity ← storefront ← admin,
// billing-api ← dispatch: the shape of the Acme example.
const members: WorkspaceMember[] = [
  { project: "admin", dependsOn: ["billing-api", "storefront"] },
  { project: "billing-api", dependsOn: ["identity"] },
  { project: "dispatch", dependsOn: ["billing-api"] },
  { project: "identity", dependsOn: [] },
  { project: "storefront", dependsOn: ["identity", "elsewhere"] },
];

describe("mapLayout", () => {
  const layout = mapLayout(members, startSteps(members)!);
  const node = (id: string) => layout.nodes.find((n) => n.id === id)!;

  it("puts each step in its own column, left to right", () => {
    expect(layout.columns).toHaveLength(3);
    expect(node("identity").step).toBe(0);
    expect(node("billing-api").step).toBe(1);
    expect(node("admin").step).toBe(2);
    expect(node("admin").x).toBeGreaterThan(node("billing-api").x + NODE_WIDTH);
    expect(layout.width).toBe(node("admin").x + NODE_WIDTH);
  });

  it("keeps a member near what it needs", () => {
    // dispatch leans on billing-api alone; admin also on storefront below.
    expect(node("dispatch").y).toBeLessThan(node("admin").y);
  });

  it("does not overlap members of a step", () => {
    expect(node("storefront").y - node("billing-api").y).toBeGreaterThanOrEqual(NODE_HEIGHT);
  });

  it("draws one edge per in-workspace dependency", () => {
    expect(layout.edges.map((e) => `${e.from}>${e.to}`).sort()).toEqual([
      "billing-api>admin",
      "billing-api>dispatch",
      "identity>billing-api",
      "identity>storefront",
      "storefront>admin",
    ]);
  });
});

describe("fitNodeWidth", () => {
  it("widens members into spare room, within limits", () => {
    expect(fitNodeWidth(0, 3)).toBe(NODE_WIDTH);
    expect(fitNodeWidth(400, 3)).toBe(NODE_WIDTH);
    expect(fitNodeWidth(600, 1)).toBe(248);
    expect(fitNodeWidth(700, 3)).toBe(196);
  });

  it("draws the layout at that width", () => {
    const wide = mapLayout(members, startSteps(members)!, 220);
    expect(wide.nodeWidth).toBe(220);
    expect(wide.nodes.find((n) => n.id === "admin")!.x).toBe(2 * (220 + 56));
  });
});

describe("lineage", () => {
  it("walks both ways from a member", () => {
    const { up, down } = lineage(members, "billing-api");
    expect([...up].sort()).toEqual(["billing-api", "identity"]);
    expect([...down].sort()).toEqual(["admin", "billing-api", "dispatch"]);
  });
});
