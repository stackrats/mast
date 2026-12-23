<script setup lang="ts">
import { computed, ref, watch } from "vue";
import {
  Activity,
  ArrowRight,
  Check,
  History,
  Info,
  Loader2,
  RefreshCw,
  ShieldAlert,
  TriangleAlert,
  Wrench,
  X,
  XCircle,
} from "lucide-vue-next";

import type {
  DiagnosticFinding,
  DiagnosticReport,
  DiagnosticsHistory,
  ProjectId,
  RepairPlan,
} from "../bindings";
import { type Issue, orderIssues, stillReported } from "../lib/diagnose";
import { runActionCollecting } from "../lib/operations";
import { diagnosticsHistory, repairPreview, runDiagnostics } from "../lib/transport";
import { useEngineStore } from "../stores/engine";
import { panelClass, tileGridClass } from "../lib/surface";
import Button from "./ui/Button.vue";
import StatTile from "./ui/StatTile.vue";
import Checkbox from "./ui/Checkbox.vue";

// Set when a project's own Diagnose button brought you here: the run covers
// only that project, with no probes into its neighbours and no history
// (history tracks full passes).
const { project = null } = defineProps<{ project?: ProjectId | null }>();
const store = useEngineStore();

const scope = computed(() =>
  project ? (store.projects.find((p) => p.id === project) ?? null) : null,
);

const report = ref<DiagnosticReport | null>(null);
const running = ref(false);
const history = ref<DiagnosticsHistory | null>(null);
const showHistory = ref(false);

async function refresh() {
  running.value = true;
  try {
    report.value = await runDiagnostics(project);
    history.value = project ? null : await diagnosticsHistory();
  } catch (e) {
    store.error = e instanceof Error ? e.message : String(e);
  } finally {
    running.value = false;
  }
}

// Fixes the engine matched to failed lifecycle and daemon operations. Every
// repair lives here — a project shows only a hint on its Diagnose button — so
// a failure's fix and the proactive findings read as one list.
const operationFixes = computed<DiagnosticFinding[]>(() => {
  const projects = scope.value ? [scope.value] : store.projects;
  return projects.flatMap((p) =>
    store.failedProjectOperations(p.id).flatMap(([, op]) =>
      op.fixes.map((f) => ({
        check: "operation-failure",
        severity: "error" as const,
        title: f.repair.title,
        // What actually went wrong, in the program's own words: the error
        // the operation ended with, or its last complaints on stderr.
        detail: [
          `${op.label} failed`,
          op.error ??
            op.lines
              .filter((l) => l.stderr)
              .slice(-3)
              .map((l) => l.line)
              .join("\n"),
        ]
          .filter(Boolean)
          .join("\n"),
        project: f.project,
        projectName: p.name,
        repair: f.repair,
      })),
    ),
  );
});

const issues = computed(() => orderIssues(operationFixes.value, report.value?.findings ?? []));

const counts = computed(() => {
  const findings = report.value?.findings ?? [];
  return {
    error: findings.filter((f) => f.severity === "error").length,
    warning: findings.filter((f) => f.severity === "warning").length,
    info: findings.filter((f) => f.severity === "info").length,
  };
});

// The choice is a key, not an index, so a re-check that reorders the list
// does not move you to a different issue.
const chosenKey = ref<string | null>(null);
const chosen = computed<Issue | null>(
  () => issues.value.find((i) => i.key === chosenKey.value) ?? issues.value[0] ?? null,
);

// Repair consent flow: choose an issue → preview → (consent) → apply → verify.
const plan = ref<RepairPlan | null>(null);
const planLoading = ref(false);
const consented = ref(false);
const showDiff = ref(false);
const applying = ref(false);
const applyLines = ref<{ line: string; stderr: boolean }[]>([]);
const applyError = ref<string | null>(null);

let planToken = 0;
watch(
  () => chosen.value?.key,
  async () => {
    const issue = chosen.value;
    const token = ++planToken;
    plan.value = null;
    consented.value = false;
    showDiff.value = false;
    applyLines.value = [];
    applyError.value = null;
    const repair = issue?.finding.repair;
    if (!issue || !repair) return;
    planLoading.value = true;
    try {
      const next = await repairPreview(repair.id, repair.arg, issue.finding.project);
      if (token === planToken) plan.value = next;
    } catch (e) {
      if (token === planToken) applyError.value = e instanceof Error ? e.message : String(e);
    } finally {
      if (token === planToken) planLoading.value = false;
    }
  },
  { immediate: true },
);

const canApply = computed(() => {
  if (!plan.value || plan.value.noOp || applying.value) return false;
  return plan.value.repair.risk !== "highRisk" || consented.value;
});

/** What the last repair came to. Nothing is called fixed until a fresh run
 * stops reporting it. */
const outcome = ref<{
  title: string;
  project: ProjectId | null;
  state: "verifying" | "fixed" | "still" | "applied";
} | null>(null);

// Declared last: it runs at once and resets the state above.
watch(
  () => project,
  () => {
    report.value = null;
    chosenKey.value = null;
    outcome.value = null;
    showHistory.value = false;
    void refresh();
  },
  { immediate: true },
);

async function apply() {
  const issue = chosen.value;
  const repair = issue?.finding.repair;
  if (!issue || !repair || !plan.value) return;
  applying.value = true;
  applyLines.value = [];
  applyError.value = null;
  try {
    await runActionCollecting(
      { type: "applyRepair", repair: repair.id, arg: repair.arg, project: issue.finding.project },
      (line) => applyLines.value.push(line),
    );
  } catch (e) {
    applyError.value = e instanceof Error ? e.message : String(e);
    applying.value = false;
    return;
  }
  outcome.value = {
    title: issue.finding.title,
    project: issue.finding.project,
    state: "verifying",
  };
  // A fix that came from a failed operation clears that operation once
  // applied, so the project stops pointing here.
  if (issue.fromOperation && issue.finding.project) {
    for (const [key, op] of store.failedProjectOperations(issue.finding.project)) {
      if (op.fixes.some((f) => f.repair.id === repair.id && f.repair.arg === repair.arg)) {
        store.dismissOperation(key);
      }
    }
  }
  applying.value = false;
  await refresh();
  if (!outcome.value || !report.value) return;
  outcome.value.state = issue.fromOperation
    ? "applied"
    : stillReported(report.value, issue)
      ? "still"
      : "fixed";
}

function openProject(id: ProjectId) {
  store.selection = { kind: "project", id };
}

function when(unix: number): string {
  return new Date(unix * 1000).toLocaleString();
}

function clock(unix: number): string {
  return new Date(unix * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

const riskLabel: Record<string, string> = {
  safe: "safe",
  caution: "caution",
  highRisk: "high risk",
};

const riskClass: Record<string, string> = {
  safe: "bg-emerald-100 text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300",
  caution: "bg-amber-100 text-amber-700 dark:bg-amber-950 dark:text-amber-300",
  highRisk: "bg-red-100 text-red-700 dark:bg-red-950 dark:text-red-300",
};

function severityLabel(issue: Issue): string {
  if (issue.fromOperation) return "Failed operation";
  return { error: "Error", warning: "Warning", info: "Note" }[issue.finding.severity];
}

const label = "text-[11px] font-medium text-slate-500 dark:text-slate-400";
</script>

<template>
  <!-- Figures, then the issues beside the chosen one, stretched to the
       window's height so the page never trails off into empty space. -->
  <div class="@container mx-auto flex min-h-full max-w-6xl flex-col gap-4">
    <header class="flex items-start justify-between gap-3">
      <div class="min-w-0">
        <h1
          class="flex items-center gap-2 text-lg font-bold tracking-tight text-slate-900 dark:text-slate-100"
        >
          <Activity class="h-4 w-4 text-slate-400" /> Diagnose
        </h1>
        <p class="mt-0.5 text-xs text-slate-500 dark:text-slate-400">
          <template v-if="running">Running checks…</template>
          <template v-else-if="report">
            Checked {{ clock(report.takenUnix) }} ·
            {{ scope ? `${scope.name} only` : "every project and this machine" }}
          </template>
        </p>
        <p v-if="project" class="mt-1.5 flex items-center gap-1.5 text-xs">
          <span
            class="rounded-full bg-slate-100 px-2 py-0.5 text-slate-600 dark:bg-slate-800 dark:text-slate-300"
          >
            Only {{ scope?.name ?? "this project" }}
          </span>
          <button
            type="button"
            class="rounded px-1 text-slate-500 underline-offset-2 hover:text-slate-800 hover:underline dark:hover:text-slate-200"
            @click="store.selection = { kind: 'diagnose', project: null }"
          >
            Check everything
          </button>
        </p>
      </div>
      <Button variant="outline" size="sm" class="shrink-0" :disabled="running" @click="refresh">
        <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': running }" /> Check again
      </Button>
    </header>

    <div v-if="report" :class="tileGridClass">
      <StatTile label="To fix">
        <template #icon><XCircle class="h-3 w-3" /></template>
        <span :class="counts.error + operationFixes.length ? 'text-red-600 dark:text-red-400' : ''">
          {{ counts.error + operationFixes.length }}
        </span>
        <template #sub>
          {{
            operationFixes.length
              ? `${operationFixes.length} from failed operations`
              : "Errors the checks found"
          }}
        </template>
      </StatTile>
      <StatTile label="Warnings">
        <template #icon><TriangleAlert class="h-3 w-3" /></template>
        <span :class="counts.warning ? 'text-amber-600 dark:text-amber-400' : ''">
          {{ counts.warning }}
        </span>
        <template #sub>Worth a look, not broken</template>
      </StatTile>
      <StatTile label="Notes">
        <template #icon><Info class="h-3 w-3" /></template>
        {{ counts.info }}
        <template #sub>For your information</template>
      </StatTile>
      <StatTile label="Checks run">
        <template #icon><Activity class="h-3 w-3" /></template>
        {{ report.checksRun }}
        <template #sub>
          {{ issues.length ? `${report.checksRun - report.findings.length} passed` : "All passed" }}
        </template>
      </StatTile>
    </div>

    <!-- The last repair's result. Fixed is said only after a fresh run. -->
    <div
      v-if="outcome"
      class="flex items-start gap-2 rounded-md p-2.5 text-xs"
      :class="{
        'bg-slate-100 text-slate-700 dark:bg-slate-900 dark:text-slate-300':
          outcome.state === 'verifying' || outcome.state === 'applied',
        'bg-emerald-50 text-emerald-800 dark:bg-emerald-950/40 dark:text-emerald-300':
          outcome.state === 'fixed',
        'bg-amber-50 text-amber-800 dark:bg-amber-950/40 dark:text-amber-300':
          outcome.state === 'still',
      }"
      role="status"
    >
      <Loader2 v-if="outcome.state === 'verifying'" class="mt-px h-3.5 w-3.5 animate-spin" />
      <Check v-else-if="outcome.state === 'fixed'" class="mt-px h-3.5 w-3.5" />
      <TriangleAlert v-else-if="outcome.state === 'still'" class="mt-px h-3.5 w-3.5" />
      <Wrench v-else class="mt-px h-3.5 w-3.5" />
      <p class="min-w-0 flex-1">
        <template v-if="outcome.state === 'verifying'">
          Checking whether "{{ outcome.title }}" is gone…
        </template>
        <template v-else-if="outcome.state === 'fixed'">
          Fixed: "{{ outcome.title }}". A fresh check no longer reports it.
        </template>
        <template v-else-if="outcome.state === 'still'">
          "{{ outcome.title }}" is still reported after the repair. The output is below the issue.
        </template>
        <template v-else>
          Repair applied for "{{ outcome.title }}". Run the operation that failed again to confirm
          it worked.
        </template>
      </p>
      <button
        v-if="outcome.project && outcome.state === 'applied'"
        type="button"
        class="flex shrink-0 items-center gap-1 font-medium hover:underline"
        @click="openProject(outcome.project)"
      >
        Open project <ArrowRight class="h-3 w-3" />
      </button>
      <button
        v-if="outcome.state !== 'verifying'"
        type="button"
        class="shrink-0 rounded opacity-60 hover:opacity-100"
        aria-label="Dismiss"
        @click="outcome = null"
      >
        <X class="h-3.5 w-3.5" />
      </button>
    </div>

    <div
      v-if="report && issues.length === 0 && !running"
      :class="panelClass"
      class="flex flex-1 flex-col items-center justify-center gap-2 py-10 text-center"
    >
      <span
        class="flex h-10 w-10 items-center justify-center rounded-full bg-emerald-50 text-emerald-600 dark:bg-emerald-950/50 dark:text-emerald-400"
      >
        <Check class="h-5 w-5" />
      </span>
      <p class="text-sm font-semibold text-slate-800 dark:text-slate-100">
        Everything looks healthy
      </p>
      <p class="max-w-sm text-xs text-slate-500 dark:text-slate-400">
        {{ report.checksRun }} checks passed. Mast runs them again whenever you come back here, and
        after every repair.
      </p>
    </div>

    <div
      v-if="issues.length"
      class="grid flex-1 items-stretch gap-4 @2xl:grid-cols-[17rem_minmax(0,1fr)]"
    >
      <!-- Issues -->
      <ul :class="panelClass" class="space-y-0.5 p-1.5!" aria-label="Issues">
        <li v-for="issue in issues" :key="issue.key">
          <button
            type="button"
            class="flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left hover:bg-slate-100 disabled:cursor-default dark:hover:bg-slate-800/70"
            :class="
              chosen?.key === issue.key
                ? 'bg-slate-100 dark:bg-slate-800/70'
                : 'text-slate-600 dark:text-slate-300'
            "
            :aria-current="chosen?.key === issue.key ? 'true' : undefined"
            :disabled="applying"
            @click="chosenKey = issue.key"
          >
            <XCircle
              v-if="issue.finding.severity === 'error'"
              class="mt-0.5 h-3.5 w-3.5 shrink-0 text-red-500"
            />
            <TriangleAlert
              v-else-if="issue.finding.severity === 'warning'"
              class="mt-0.5 h-3.5 w-3.5 shrink-0 text-amber-500"
            />
            <Info v-else class="mt-0.5 h-3.5 w-3.5 shrink-0 text-slate-400" />
            <span class="min-w-0">
              <span class="block text-xs font-medium text-slate-800 dark:text-slate-100">
                {{ issue.finding.title }}
              </span>
              <span class="block truncate text-[11px] text-slate-500 dark:text-slate-400">
                {{ issue.finding.projectName ?? "This machine" }}
                <template v-if="issue.finding.repair"> · repair available</template>
              </span>
            </span>
          </button>
        </li>
      </ul>

      <!-- The chosen issue -->
      <section v-if="chosen" :class="panelClass" class="min-w-0 space-y-3 p-4!">
        <div>
          <p class="text-[11px] text-slate-500 dark:text-slate-400">
            {{ severityLabel(chosen) }} ·
            {{ chosen.finding.projectName ?? "This machine" }}
          </p>
          <h2 class="mt-0.5 text-sm font-semibold text-slate-900 dark:text-slate-100">
            {{ chosen.finding.title }}
          </h2>
        </div>

        <div v-if="chosen.finding.detail" class="space-y-1">
          <p :class="label">Observed</p>
          <p
            class="rounded-md bg-slate-50 p-2 text-xs break-words whitespace-pre-wrap text-slate-700 dark:bg-slate-950 dark:text-slate-300"
            :class="{ 'font-mono text-[11px]': chosen.fromOperation }"
            v-text="chosen.finding.detail"
          />
        </div>

        <template v-if="chosen.finding.repair">
          <div class="space-y-1">
            <p :class="label" class="flex items-center gap-1.5">
              The repair will
              <span
                class="rounded px-1.5 py-px text-[10px] font-semibold tracking-wide uppercase"
                :class="riskClass[chosen.finding.repair.risk]"
              >
                {{ riskLabel[chosen.finding.repair.risk] }}
              </span>
            </p>
            <p class="text-xs text-slate-600 dark:text-slate-300">
              {{ chosen.finding.repair.description }}
            </p>
            <p v-if="planLoading" class="flex items-center gap-1.5 text-xs text-slate-500">
              <Loader2 class="h-3 w-3 animate-spin" /> Working out the steps…
            </p>
            <ul v-else-if="plan" class="space-y-1 pt-1">
              <li
                v-for="line in plan.summary"
                :key="line"
                class="flex items-start gap-2 font-mono text-[11px] text-slate-600 dark:text-slate-300"
              >
                <Wrench class="mt-0.5 h-3 w-3 shrink-0 text-slate-400" />
                <span class="min-w-0 break-all">{{ line }}</span>
              </li>
            </ul>
          </div>

          <template v-if="plan">
            <p
              v-if="plan.noOp"
              class="flex items-center gap-2 rounded-md bg-emerald-50 p-2 text-xs text-emerald-800 dark:bg-emerald-950/40 dark:text-emerald-300"
            >
              <Check class="h-3.5 w-3.5" /> Nothing to change. Check again to clear it.
            </p>

            <template v-if="plan.filePreview && !plan.noOp">
              <Button variant="outline" size="sm" @click="showDiff = !showDiff">
                {{ showDiff ? "Hide" : "Show" }} file changes ({{ plan.filePreview.file }})
              </Button>
              <div v-if="showDiff" class="grid grid-cols-2 gap-2">
                <pre
                  class="max-h-56 overflow-auto rounded-md border border-slate-200 bg-slate-50 p-2 font-mono text-[11px] leading-4 whitespace-pre dark:border-slate-800 dark:bg-slate-900"
                  >{{ plan.filePreview.before }}</pre>
                <pre
                  class="max-h-56 overflow-auto rounded-md border border-emerald-200 bg-emerald-50/50 p-2 font-mono text-[11px] leading-4 whitespace-pre dark:border-emerald-900 dark:bg-emerald-950/30"
                  >{{ plan.filePreview.after }}</pre>
              </div>
            </template>

            <div
              v-if="plan.repair.risk === 'highRisk' && !plan.noOp"
              class="rounded-md border border-red-200 bg-red-50 p-2.5 text-red-800 dark:border-red-900 dark:bg-red-950/40 dark:text-red-200"
            >
              <Checkbox block v-model="consented" class="text-inherit!">
                <span>
                  <ShieldAlert class="mr-1 inline h-3.5 w-3.5" />
                  I understand this changes system security: docker-group membership is equivalent
                  to root on this machine.
                </span>
              </Checkbox>
            </div>
          </template>
        </template>

        <div
          v-if="applyLines.length"
          class="max-h-44 overflow-y-auto rounded-md border border-slate-200 bg-slate-50 p-2 font-mono text-[11px] leading-4 dark:border-slate-800 dark:bg-slate-950"
        >
          <div
            v-for="(line, i) in applyLines"
            :key="i"
            :class="{ 'text-amber-700 dark:text-amber-400': line.stderr }"
          >
            {{ line.line }}
          </div>
        </div>
        <p v-if="applyError" class="text-xs text-red-700 dark:text-red-300">{{ applyError }}</p>

        <div class="flex flex-wrap items-center gap-2 pt-1">
          <Button
            v-if="chosen.finding.repair && plan && !plan.noOp"
            size="sm"
            :disabled="!canApply || store.readOnly"
            @click="apply"
          >
            <Loader2 v-if="applying" class="h-3.5 w-3.5 animate-spin" />
            <Wrench v-else class="h-3.5 w-3.5" />
            {{ applying ? "Repairing…" : "Repair and check" }}
          </Button>
          <Button
            v-if="chosen.finding.project && chosen.finding.project !== project"
            variant="outline"
            size="sm"
            @click="openProject(chosen.finding.project)"
          >
            Open {{ chosen.finding.projectName ?? "project" }}
            <ArrowRight class="h-3.5 w-3.5" />
          </Button>
          <Button
            v-else-if="chosen.finding.project"
            variant="outline"
            size="sm"
            @click="openProject(chosen.finding.project)"
          >
            Back to {{ chosen.finding.projectName ?? "project" }}
            <ArrowRight class="h-3.5 w-3.5" />
          </Button>
        </div>
      </section>
    </div>

    <div v-if="history && (history.runs.length || history.repairs.length)">
      <Button variant="ghost" size="sm" @click="showHistory = !showHistory">
        <History class="h-3.5 w-3.5" /> {{ showHistory ? "Hide" : "Show" }} history
      </Button>
      <div v-if="showHistory" class="mt-2 grid grid-cols-2 gap-3 text-xs">
        <div>
          <p class="font-medium text-slate-600 dark:text-slate-300">Runs</p>
          <ul class="mt-1 space-y-0.5 text-slate-500 dark:text-slate-400">
            <li v-for="run in history.runs.slice(0, 8)" :key="run.id">
              {{ when(run.takenUnix) }} —
              <span v-if="run.errors" class="text-red-600">{{ run.errors }}E</span>
              <span v-if="run.warnings" class="text-amber-600"> {{ run.warnings }}W</span>
              <span v-if="!run.errors && !run.warnings" class="text-emerald-600">clean</span>
            </li>
          </ul>
        </div>
        <div>
          <p class="font-medium text-slate-600 dark:text-slate-300">Repairs applied</p>
          <ul class="mt-1 space-y-0.5 text-slate-500 dark:text-slate-400">
            <li v-for="(repair, i) in history.repairs.slice(0, 8)" :key="i">
              {{ when(repair.appliedUnix) }} — {{ repair.repair
              }}<template v-if="repair.projectName"> ({{ repair.projectName }})</template> ·
              {{ repair.outcome }}
            </li>
            <li v-if="history.repairs.length === 0">none yet</li>
          </ul>
        </div>
      </div>
    </div>
  </div>
</template>
