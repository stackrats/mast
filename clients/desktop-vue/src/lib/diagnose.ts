// What the Diagnose pane lists, in what order, and whether a repair worked.
//
// Kept apart from the component so the two judgements that matter — which
// issue leads, and whether a repaired issue is really gone — are tested
// without mounting anything.

import type { DiagnosticFinding, DiagnosticReport } from "../bindings";

/** One row of the issue list. */
export interface Issue {
  /** Stable across runs, so a choice survives a re-check. */
  key: string;
  finding: DiagnosticFinding;
  /** Matched to a failed start or stop rather than found by a check. A re-check
   * cannot prove these fixed: running the operation again is the proof. */
  fromOperation: boolean;
}

const severityRank: Record<DiagnosticFinding["severity"], number> = {
  error: 0,
  warning: 1,
  info: 2,
};

/** Same check, same project, same repair: the same issue, even if its
 * wording changed between runs. */
export function findingKey(finding: DiagnosticFinding): string {
  return [finding.check, finding.project ?? "", finding.repair?.id ?? "", finding.repair?.arg ?? ""]
    .concat(finding.repair ? [] : [finding.title])
    .join("|");
}

/**
 * Fixes for failed operations lead: they explain something that already went
 * wrong. Then errors, warnings and notes. Order within a severity is the
 * engine's, which groups a project's findings together.
 */
export function orderIssues(
  operationFixes: DiagnosticFinding[],
  findings: DiagnosticFinding[],
): Issue[] {
  const fromOps = operationFixes.map((finding) => ({
    key: `op|${findingKey(finding)}`,
    finding,
    fromOperation: true,
  }));
  const found = findings
    .map((finding, index) => ({ finding, index }))
    .sort(
      (a, b) =>
        severityRank[a.finding.severity] - severityRank[b.finding.severity] || a.index - b.index,
    )
    .map(({ finding }) => ({ key: findingKey(finding), finding, fromOperation: false }));
  // Two identical findings would share a key; the list needs them distinct.
  const seen = new Map<string, number>();
  return [...fromOps, ...found].map((issue) => {
    const n = seen.get(issue.key) ?? 0;
    seen.set(issue.key, n + 1);
    return n === 0 ? issue : { ...issue, key: `${issue.key}#${n}` };
  });
}

/** After a repair and a fresh run: is the issue still reported? */
export function stillReported(report: DiagnosticReport, issue: Issue): boolean {
  const key = findingKey(issue.finding);
  return report.findings.some((finding) => findingKey(finding) === key);
}
