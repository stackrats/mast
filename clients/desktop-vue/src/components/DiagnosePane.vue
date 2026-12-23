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
  ScrollText,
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
import {
  groupIssues,
  type Issue,
  orderIssues,
  riskBadge,
  runSummary,
  stillReported,
} from "../lib/diagnose";
import { runActionCollecting } from "../lib/operations";
import { walkRows } from "../lib/outlineKeys";
import { groupLabelClass, panelTitleClass } from "../lib/surface";
import { diagnosticsHistory, repairPreview, runDiagnostics } from "../lib/transport";
import { useEngineStore } from "../stores/engine";
import Badge from "./ui/Badge.vue";
import Button from "./ui/Button.vue";
import Checkbox from "./ui/Checkbox.vue";
import OutlineRow from "./ui/OutlineRow.vue";
import OutlineSection from "./ui/OutlineSection.vue";
import PageHeader from "./ui/PageHeader.vue";
import SidePanel from "./ui/SidePanel.vue";
import SidePanelTitle from "./ui/SidePanelTitle.vue";
import Tooltip from "./ui/Tooltip.vue";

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

const groups = computed(() => groupIssues(issues.value));

// The choice is a key, not an index, so a re-check that reorders the list
// does not move you to a different issue.
const chosenKey = ref<string | null>(null);
const picked = computed(() => issues.value.find((i) => i.key === chosenKey.value) ?? null);
const chosen = computed<Issue | null>(() => picked.value ?? issues.value[0] ?? null);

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

function severityLabel(issue: Issue): string {
  if (issue.fromOperation) return "Failed operation";
  return { error: "Error", warning: "Warning", info: "Note" }[issue.finding.severity];
}

/** The last few full runs, for the folded History line. */
const historySummary = computed(() => {
  const last = history.value?.runs[0];
  return last ? `last run ${when(last.takenUnix)}, ${runSummary(last)}` : "";
});

/** Nobody can pick an issue mid-repair: the panel is showing its output. */
function choose(issue: Issue) {
  if (!applying.value) chosenKey.value = issue.key;
}
</script>

<template>
  <!-- The same shape as a project or workspace: the list of issues on the
       left, the chosen one and its repair on the right. -->
  <div class="@container flex min-h-0 flex-1 flex-col">
    <PageHeader title="Diagnose">
      <template #lead><Activity class="h-4 w-4 shrink-0 text-slate-400" /></template>
      <template #sub>
        <span v-if="running">Running checks…</span>
        <span v-else-if="report">
          Checked {{ clock(report.takenUnix) }} · {{ report.checksRun }} checks ·
          {{ project ? `only ${scope?.name ?? "this project"}` : "every project and this machine" }}
        </span>
        <button
          v-if="project"
          type="button"
          class="shrink-0 rounded px-1 font-medium text-slate-700 underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-slate-400 dark:text-slate-200"
          @click="store.selection = { kind: 'diagnose', project: null }"
        >
          Check everything
        </button>
      </template>
      <template #actions>
        <Tooltip text="Check again">
          <Button
            variant="outline"
            size="icon"
            aria-label="Check again"
            :disabled="running"
            @click="refresh"
          >
            <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': running }" />
          </Button>
        </Tooltip>
      </template>
    </PageHeader>

    <!-- The last repair's result, over both columns: a narrow window shows only
         one of them. Fixed is said only after a fresh run. -->
    <div
      v-if="outcome"
      class="mx-5 mt-3 flex shrink-0 items-start gap-2 rounded-lg px-3 py-2 text-xs"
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
          "{{ outcome.title }}" is still reported after the repair. The output is with the issue.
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

    <div class="flex min-h-0 flex-1 flex-col overflow-y-auto @3xl:flex-row @3xl:overflow-hidden">
      <!-- The issues. Hidden in a narrow window once one is picked, which then
           has the width to itself. -->
      <div
        class="min-w-0 flex-col gap-3 px-5 py-3 @3xl:flex-1 @3xl:overflow-y-auto"
        :class="picked ? 'hidden @3xl:flex' : 'flex'"
        @keydown="walkRows"
      >
        <div
          v-if="report && issues.length === 0 && !running"
          class="m-auto flex flex-col items-center gap-2 py-10 text-center"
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
            {{ report.checksRun }} checks passed. Mast runs them again whenever you come back here,
            and after every repair.
          </p>
        </div>

        <OutlineSection
          v-for="group in groups"
          :id="`diagnose-${group.id}`"
          :key="group.id"
          :title="group.title"
          :summary="String(group.issues.length)"
          :hint="group.hint"
        >
          <OutlineRow
            v-for="issue in group.issues"
            :key="issue.key"
            :name="issue.finding.title"
            :sub="issue.finding.projectName ?? 'This machine'"
            wrap
            :selected="chosen?.key === issue.key"
            @select="choose(issue)"
          >
            <template #icon>
              <XCircle v-if="group.id === 'errors'" class="h-3.5 w-3.5 text-red-500" />
              <TriangleAlert
                v-else-if="group.id === 'warnings'"
                class="h-3.5 w-3.5 text-amber-500"
              />
              <Info v-else class="h-3.5 w-3.5" />
            </template>
            <template v-if="issue.finding.repair" #status>
              <Tooltip text="Mast can repair this">
                <Wrench class="h-3 w-3 shrink-0 text-slate-400" />
              </Tooltip>
            </template>
          </OutlineRow>
        </OutlineSection>

        <OutlineSection
          v-if="history && (history.runs.length || history.repairs.length)"
          id="diagnose-history"
          title="History"
          :summary="historySummary"
          default-folded
        >
          <div
            class="grid grid-cols-[repeat(auto-fit,minmax(14rem,1fr))] gap-4 px-2.5 py-1 text-xs text-slate-500 dark:text-slate-400"
          >
            <div>
              <p :class="panelTitleClass">Runs</p>
              <ul class="mt-1 space-y-0.5">
                <li v-for="run in history.runs.slice(0, 8)" :key="run.id">
                  {{ when(run.takenUnix) }} ·
                  <span
                    :class="
                      run.errors
                        ? 'text-red-600 dark:text-red-400'
                        : run.warnings
                          ? 'text-amber-600 dark:text-amber-400'
                          : 'text-emerald-600 dark:text-emerald-400'
                    "
                  >
                    {{ runSummary(run) }}
                  </span>
                </li>
              </ul>
            </div>
            <div>
              <p :class="panelTitleClass">Repairs applied</p>
              <ul class="mt-1 space-y-0.5">
                <li v-for="(repair, i) in history.repairs.slice(0, 8)" :key="i">
                  {{ when(repair.appliedUnix) }} · {{ repair.repair
                  }}<template v-if="repair.projectName"> ({{ repair.projectName }})</template> ·
                  {{ repair.outcome }}
                </li>
                <li v-if="history.repairs.length === 0">none yet</li>
              </ul>
            </div>
          </div>
        </OutlineSection>
      </div>

      <!-- The chosen issue: what was seen, what the repair does, and doing it. -->
      <SidePanel
        v-if="chosen"
        :back="picked ? 'Back to every issue' : undefined"
        @back="chosenKey = null"
      >
        <SidePanelTitle :name="chosen.finding.title" :closable="false">
          <template #icon>
            <XCircle v-if="chosen.finding.severity === 'error'" class="h-4 w-4 text-red-500" />
            <TriangleAlert
              v-else-if="chosen.finding.severity === 'warning'"
              class="h-4 w-4 text-amber-500"
            />
            <Info v-else class="h-4 w-4" />
          </template>
          <template #sub>
            {{ severityLabel(chosen) }} · {{ chosen.finding.projectName ?? "This machine" }}
          </template>
        </SidePanelTitle>

        <div v-if="chosen.finding.detail" class="space-y-1.5">
          <p :class="panelTitleClass"><Info class="h-3.5 w-3.5 text-slate-400" /> Observed</p>
          <p
            class="rounded-md bg-white p-2 break-words whitespace-pre-wrap text-slate-700 shadow-xs dark:bg-slate-950 dark:text-slate-300"
            :class="{ 'font-mono text-[11px]': chosen.fromOperation }"
            v-text="chosen.finding.detail"
          />
        </div>

        <template v-if="chosen.finding.repair">
          <div class="space-y-1.5">
            <p :class="panelTitleClass">
              <Wrench class="h-3.5 w-3.5 text-slate-400" /> The repair
              <Badge
                :variant="riskBadge[chosen.finding.repair.risk].variant"
                class="text-[11px] normal-case"
              >
                {{ riskBadge[chosen.finding.repair.risk].label }}
              </Badge>
            </p>
            <p class="text-slate-600 dark:text-slate-300">
              {{ chosen.finding.repair.description }}
            </p>
            <p v-if="planLoading" class="flex items-center gap-1.5 text-slate-500">
              <Loader2 class="h-3 w-3 animate-spin" /> Working out the steps…
            </p>
            <ul v-else-if="plan" class="space-y-1">
              <li
                v-for="line in plan.summary"
                :key="line"
                class="font-mono text-[11px] break-words text-slate-600 dark:text-slate-300"
              >
                {{ line }}
              </li>
            </ul>
          </div>

          <template v-if="plan">
            <p
              v-if="plan.noOp"
              class="flex items-center gap-2 rounded-md bg-emerald-50 p-2 text-emerald-800 dark:bg-emerald-950/40 dark:text-emerald-300"
            >
              <Check class="h-3.5 w-3.5" /> Nothing to change. Check again to clear it.
            </p>

            <template v-if="plan.filePreview && !plan.noOp">
              <Button variant="outline" size="sm" @click="showDiff = !showDiff">
                {{ showDiff ? "Hide" : "Show" }} changes to {{ plan.filePreview.file }}
              </Button>
              <!-- Side by side once the panel is dragged wide enough for it. -->
              <div v-if="showDiff" class="@container">
                <div class="grid gap-2 @md:grid-cols-2">
                  <div class="min-w-0 space-y-1">
                    <p :class="groupLabelClass">Before</p>
                    <pre
                      class="max-h-56 overflow-auto rounded-md border border-slate-200 bg-white p-2 font-mono text-[11px] leading-4 whitespace-pre dark:border-slate-800 dark:bg-slate-950"
                      >{{ plan.filePreview.before }}</pre>
                  </div>
                  <div class="min-w-0 space-y-1">
                    <p :class="groupLabelClass">After</p>
                    <pre
                      class="max-h-56 overflow-auto rounded-md border border-emerald-200 bg-emerald-50/50 p-2 font-mono text-[11px] leading-4 whitespace-pre dark:border-emerald-900 dark:bg-emerald-950/30"
                      >{{ plan.filePreview.after }}</pre>
                  </div>
                </div>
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

        <div v-if="applyLines.length" class="space-y-1.5">
          <p :class="panelTitleClass"><ScrollText class="h-3.5 w-3.5 text-slate-400" /> Output</p>
          <div
            class="max-h-44 overflow-y-auto rounded-md bg-white p-2 font-mono text-[11px] leading-4 shadow-xs dark:bg-slate-950"
          >
            <div
              v-for="(line, i) in applyLines"
              :key="i"
              class="break-words"
              :class="{ 'text-amber-700 dark:text-amber-400': line.stderr }"
            >
              {{ line.line }}
            </div>
          </div>
        </div>
        <p v-if="applyError" class="text-red-700 dark:text-red-300">{{ applyError }}</p>

        <div class="flex flex-wrap items-center gap-1.5">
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
            v-if="chosen.finding.project"
            variant="outline"
            size="sm"
            class="max-w-full"
            @click="openProject(chosen.finding.project)"
          >
            <span class="truncate">
              {{ chosen.finding.project === project ? "Back to" : "Open" }}
              {{ chosen.finding.projectName ?? "project" }}
            </span>
            <ArrowRight class="h-3.5 w-3.5 shrink-0" />
          </Button>
        </div>
      </SidePanel>
    </div>
  </div>
</template>
