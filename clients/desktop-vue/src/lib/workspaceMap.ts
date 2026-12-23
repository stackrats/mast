// A workspace drawn as its dependency map: one column per start step, left
// to right, with each member placed near what it needs so the lines between
// them cross as little as a single pass can manage.

import type { ProjectId, WorkspaceMember } from "../bindings";

export const NODE_WIDTH = 176;
const MAX_NODE_WIDTH = 248;
export const NODE_HEIGHT = 70;
const COLUMN_GAP = 56;
const ROW_GAP = 18;
/** Room above the first row for the "Step 1" labels. */
export const LABEL_HEIGHT = 28;

export interface MapNode {
  id: ProjectId;
  step: number;
  x: number;
  y: number;
}

export interface MapEdge {
  from: ProjectId;
  to: ProjectId;
  /** An SVG path from the dependency's right edge to the member's left. */
  path: string;
}

export interface MapLayout {
  /** How wide every member is drawn, from `fitNodeWidth`. */
  nodeWidth: number;
  nodes: MapNode[];
  edges: MapEdge[];
  /** Where each step's column starts. */
  columns: number[];
  width: number;
  height: number;
}

/** In-workspace dependencies only: the engine ignores the rest too. */
function dependencies(members: WorkspaceMember[]): Map<ProjectId, ProjectId[]> {
  const ids = new Set(members.map((m) => m.project));
  return new Map(
    members.map((m) => [m.project, m.dependsOn.filter((d) => ids.has(d) && d !== m.project)]),
  );
}

/** Wider members when the pane has room to spare, so long names are not cut
 * short; never narrower than the default, which the map scales instead. */
export function fitNodeWidth(room: number, columns: number): number {
  if (!room || !columns) return NODE_WIDTH;
  const share = (room - (columns - 1) * COLUMN_GAP) / columns;
  return Math.round(Math.max(NODE_WIDTH, Math.min(MAX_NODE_WIDTH, share)));
}

export function mapLayout(
  members: WorkspaceMember[],
  steps: ProjectId[][],
  nodeWidth = NODE_WIDTH,
): MapLayout {
  const deps = dependencies(members);
  const tallest = Math.max(0, ...steps.map((s) => s.length));
  const columnHeight = (n: number) => n * NODE_HEIGHT + Math.max(0, n - 1) * ROW_GAP;
  const height = LABEL_HEIGHT + columnHeight(tallest);
  const centre = new Map<ProjectId, number>();
  const nodes: MapNode[] = [];
  const columns: number[] = [];

  steps.forEach((step, index) => {
    const x = index * (nodeWidth + COLUMN_GAP);
    columns.push(x);
    // Each member sits as near as the column allows to the average height
    // of what it needs. The first column has nothing to lean on and keeps
    // the engine's order.
    const pull = (id: ProjectId) => {
      const ys = (deps.get(id) ?? []).map((d) => centre.get(d)).filter((y) => y != null);
      return ys.length ? ys.reduce((a, b) => a + b, 0) / ys.length : 0;
    };
    const ordered =
      index === 0
        ? step
        : [...step].sort((a, b) => pull(a) - pull(b) || (a < b ? -1 : a > b ? 1 : 0));
    const top = LABEL_HEIGHT + (columnHeight(tallest) - columnHeight(ordered.length)) / 2;
    ordered.forEach((id, row) => {
      const y = top + row * (NODE_HEIGHT + ROW_GAP);
      centre.set(id, y + NODE_HEIGHT / 2);
      nodes.push({ id, step: index, x, y });
    });
  });

  const at = new Map(nodes.map((n) => [n.id, n]));
  const edges: MapEdge[] = [];
  for (const node of nodes) {
    for (const dep of deps.get(node.id) ?? []) {
      const from = at.get(dep);
      if (!from) continue;
      const ax = from.x + nodeWidth;
      const ay = from.y + NODE_HEIGHT / 2;
      const bx = node.x;
      const by = node.y + NODE_HEIGHT / 2;
      const mid = (ax + bx) / 2;
      edges.push({
        from: dep,
        to: node.id,
        path: `M${ax},${ay} C${mid},${ay} ${mid},${by} ${bx},${by}`,
      });
    }
  }

  const width = steps.length ? steps.length * nodeWidth + (steps.length - 1) * COLUMN_GAP : 0;
  return { nodeWidth, nodes, edges, columns, width, height };
}

/** Everything one member needs (`up`) and everything that needs it (`down`),
 * however indirectly, each including the member itself. */
export function lineage(
  members: WorkspaceMember[],
  id: ProjectId,
): { up: Set<ProjectId>; down: Set<ProjectId> } {
  const deps = dependencies(members);
  const walk = (start: ProjectId, next: (id: ProjectId) => ProjectId[]) => {
    const seen = new Set<ProjectId>([start]);
    const queue = [start];
    while (queue.length) {
      for (const other of next(queue.pop()!)) {
        if (!seen.has(other)) {
          seen.add(other);
          queue.push(other);
        }
      }
    }
    return seen;
  };
  const dependents = (of: ProjectId) =>
    [...deps.entries()].filter(([, needs]) => needs.includes(of)).map(([member]) => member);
  return { up: walk(id, (of) => deps.get(of) ?? []), down: walk(id, dependents) };
}
