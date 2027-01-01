import { cleanup, computed, effect, List, signal, Text, untracked, View, windowSize, type JSX, type ViewRef } from "nsh";
import { formatCount } from "../../../format";
import { tr, type MessageKey } from "../../../i18n";
import { compactLayout, layout, palette, radii, space, textStyle } from "../../../theme";
import { StateMark, type MarkState } from "../../../ui/fleet";
import { Icon } from "../../../ui/icons";
import { DropdownMenu } from "../../../ui/overlays";
import { PlanCardSurface } from "../../../ui/PlanArtifactCard";
import { Button, IconButton, InlineConfirmBar, TextField, focusRingStyle, resolveTooltip } from "../../../ui/primitives";
import { MissionPlanEditor } from "./MissionPlanEditor";
import { missionProblemText, missionText } from "./messages";

const rowHeight = layout.touchTarget;
const actions = { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: space.sm } as const;
import type { MissionCheck, MissionControl, MissionEvidence, MissionPhaseSummary, MissionPlan, MissionTask, MissionView } from "./model";
import type { MissionController } from "./store";

const goalWords: Record<string, MessageKey> = {
  paused: "goal.status.paused", blocked: "goal.status.blocked",
  usageLimited: "goal.status.usageLimited", budgetLimited: "goal.status.budgetLimited",
};

function status(view: MissionView): string {
  if (view.step === "delivered" || view.step === "terminated" || view.step === "cleared") return missionText(view.step);
  if (view.allowedActions.includes("confirm_evidence")) return missionText("verifyPending");
  const goal = view.goalStatus ? goalWords[view.goalStatus] : undefined;
  if (goal) return tr(goal);
  if (view.blocker) return tr("goal.status.blocked");
  if (view.step === "execute_task") {
    const phase = view.phases.find(row => row.id === view.currentPhaseId);
    if (phase) return phase.title;
  }
  return missionText(view.step);
}

function progress(kind: "tasks" | "phases", done: number, total: number): string {
  return missionText(kind, { done: formatCount(done), total: formatCount(total) });
}

function stripVisual(view: MissionView) {
  if (view.step === "delivered") return { icon: "check", color: palette().success, bg: palette().successSoft } as const;
  if (view.goalStatus === "paused" && !view.blocker && !view.allowedActions.includes("confirm_evidence") && view.step !== "terminated") {
    return { icon: "pause", color: palette().warning, bg: palette().warningSoft } as const;
  }
  if (view.step === "terminated" || currentMark(view) === "stopped" || view.allowedActions.includes("confirm_evidence")) {
    return { icon: "warning", color: palette().warning, bg: palette().warningSoft } as const;
  }
  return { icon: "circle-dot", color: palette().accent, bg: palette().accentSoft } as const;
}

function currentMark(view: MissionView): MarkState {
  if (view.step === "delivered" || view.step === "terminated" || view.step === "cleared") return "idle";
  if (view.allowedActions.includes("confirm_evidence")) return "needs_you";
  if (view.blocker || (view.goalStatus && goalWords[view.goalStatus])) return "stopped";
  return view.goalStatus === "active" && view.step === "execute_task" ? "working" : "idle";
}

/** Occupies the existing Goal slot. An active Mission never gets ordinary Goal controls alongside it. */
export function MissionSlot(props: { controller: MissionController; ordinaryGoal: () => JSX.Element; prefix?: string }) {
  const mission = props.controller;
  const prefix = props.prefix ?? "";
  return <>
    <If when={!mission.target() || (!mission.view() && (mission.readStatus() === "idle" || mission.readStatus() === "unsupported"))}>
      {() => props.ordinaryGoal()}
    </If>
    <Each of={mission.view()?.missionId ? [mission.view()!.missionId] : []} key={id => id}>
      {() => <MissionDetails mission={mission} prefix={prefix} />}
    </Each>
    <If when={mission.target() && !mission.view() && (mission.open() || mission.readStatus() === "error")}>
      <View style={{ ...actions, paddingHorizontal: space.md, paddingVertical: space.xs }}>
        <Text style={textStyle("caption")}>{mission.readStatus() === "error" ? missionText("readFailed") :
          mission.readStatus() === "unsupported" || mission.readStatus() === "unread" ? missionText("unavailable") :
          mission.readStatus() === "loading" ? tr("common.loading") : missionText("noMission")}</Text>
        <Button label={tr("common.refresh")} size="sm" disabled={mission.readStatus() === "loading"} onPress={() => void mission.refresh()} />
        <If when={mission.open()}><Button label={missionText("collapse")} size="sm" variant="quiet" onPress={mission.close} /></If>
      </View>
    </If>
  </>;
}

function CheckList(props: { checks: readonly MissionCheck[]; evidence: readonly MissionEvidence[]; onConfirm?: (check: MissionCheck) => void }) {
  return <If when={props.checks.length > 0 || props.evidence.length > 0}>
    <View style={{ gap: space.sm }}>
      <Text style={textStyle("label")}>{missionText("checks")}</Text>
      <Each of={props.checks} key={(check: MissionCheck) => check.id}>
        {check => <View style={{ gap: space.xs }}>
          <Text style={textStyle("body")}>{check().acceptance}</Text>
          <Text style={textStyle("caption", { color: palette().textMuted })}>{missionText(check().kind)}</Text>
          <If when={Boolean(props.onConfirm) && check().kind !== "review"}>
            <View style={{ alignItems: "flex-start" }}>
              <Button label={missionText("confirm_evidence")} onPress={() => props.onConfirm?.(check())} />
            </View>
          </If>
        </View>}
      </Each>
      <If when={props.evidence.length > 0}><Text style={textStyle("label")}>{missionText("evidence")}</Text></If>
      <Each of={props.evidence} key={(item: MissionEvidence) => item.checkId}>
        {item => <View style={{ gap: space.xs }}>
          <Text style={textStyle("caption", { color: palette().textMuted })}>{missionText(item().kind)} · {item().checkId}</Text>
          <Text style={textStyle("body")}>{item().summary}</Text>
          <If when={item().artifactRef}>{ref => <Text style={textStyle("caption")}>{ref()}</Text>}</If>
        </View>}
      </Each>
    </View>
  </If>;
}

function MissionDetails(props: { mission: MissionController; prefix: string }) {
  const mission = props.mission;
  // Follow the backend cursor unless inspecting a specific phase or task.
  const phase = signal<string | undefined>(undefined);
  const showDetails = signal(false);
  const editing = signal<{ view: MissionView; plan: MissionPlan } | null>(null);
  const editorParked = signal(false);
  const editorVisible = () => Boolean(editing()) && !editorParked();
  const editorCount = signal(0);
  const expandedDraft = () => mission.view()?.step === "awaiting_approval" ? mission.view()?.draftPlan ?? null : null;
  const candidate = () => mission.view()?.step === "awaiting_approval" ? mission.view()?.draftPreview ?? null : null;
  const originalRevision = signal<number | undefined>(undefined);
  const showingCandidate = () => Boolean(candidate()) && originalRevision() !== mission.view()?.revision;
  const task = signal<string | undefined>(undefined);
  const showScoped = () => !showingCandidate() && (!expandedDraft() || task() !== undefined || phase() !== undefined);
  const detail = signal<MissionView | null>(null);
  const detailFailed = signal(false);
  const detailRetry = signal(0);
  const error = signal("");
  const verify = signal<{ check: MissionCheck; view: MissionView } | null>(null);
  const summary = signal("");
  const menuOpen = signal(false);
  const menuAnchor = signal<ViewRef | null>(null);
  const confirm = signal<{ action: "terminate" | "clear"; view: MissionView } | null>(null);
  const phaseId = () => phase() ?? mission.view()?.currentPhaseId ?? undefined;
  const usable = () => mission.readStatus() === "idle" && !mission.busy() && !mission.readOnly();
  const sameRevision = (expected: MissionView) => mission.view()?.missionId === expected.missionId && mission.view()?.revision === expected.revision;
  const allows = (action: MissionControl["action"]) => !mission.readOnly() && Boolean(mission.view()?.allowedActions.includes(action));
  const rows = () => mission.view()?.phases ?? [];
  const overview = () => showScoped() && phase() === undefined && !task() && rows().length > 0;
  const currentDetail = () => {
    const loaded = detail();
    const current = mission.view();
    return loaded && current && loaded.missionId === current.missionId && loaded.revision === current.revision &&
      loaded.phase?.id === phaseId() && loaded.task?.id === task() ? loaded : null;
  };

  effect(() => {
    if (!mission.open() || editorVisible() || showingCandidate()) return;
    const view = mission.view();
    const id = phaseId();
    const taskId = task();
    if (expandedDraft() && !taskId && phase() === undefined) return;
    detailRetry();
    let current = true;
    cleanup(() => { current = false; });
    untracked(() => {
      detailFailed.set(false);
      if (!view || !id) return;
      void mission.detail(view, { phaseId: id, taskId }, () => current).then(result => {
        if (current && result) detail.set(result);
      }, () => { if (current) detailFailed.set(true); });
    });
  });

  function choosePhase(id: string | undefined) {
    task.set(undefined);
    phase.set(id);
  }
  function inspectCheck(check: MissionCheck, view: MissionView) {
    summary.set("");
    verify.set({ check, view });
  }
  let disposed = false;
  cleanup(() => { disposed = true; });
  async function act(intent: MissionControl, expected: MissionView) {
    error.set("");
    const result = await mission.control(intent, expected);
    if (disposed) return false;
    if (!result.ok) error.set(missionProblemText(result));
    else if (intent.action === "confirm_evidence") verify.set(null);
    return result.ok;
  }
  function toggle() {
    if (!mission.open()) { mission.show(); return; }
    choosePhase(undefined);
    confirm.set(null);
    verify.set(null);
    showDetails.set(false);
    mission.close();
  }
  const readyChecks = () => allows("confirm_evidence") ? mission.view()?.pendingChecks.filter(check => check.kind !== "review") ?? [] : [];
  const activePhase = () => rows().find(row => row.id === phaseId());
  const short = () => ({ ...textStyle("caption"), numberOfLines: 1, textOverflow: "ellipsis" } as const);

  return <If when={mission.view()}>
    {view => {
      const visual = () => stripVisual(view());
      const pauseAction = (): "pause" | "resume" | null => allows("pause") ? "pause" : allows("resume") ? "resume" : null;
      return <View style={{ minWidth: 0 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm,
          minHeight: compactLayout() ? layout.touchTarget : 38, paddingHorizontal: space.md, paddingVertical: space.chip,
          backgroundColor: visual().bg }}>
          <View role="button" testID={props.prefix + "session-mission-strip"}
            tooltip={resolveTooltip(missionText(mission.open() ? "collapse" : "open"))}
            accessibilityLabel={missionText(mission.open() ? "collapse" : "open")}
            accessibilityState={{ expanded: mission.open() }} onPress={toggle}
            focusVisibleStyle={focusRingStyle()} hoverStyle={{ opacity: 0.86 }}
            style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: space.sm, cursor: "pointer", borderRadius: radii.sm }}>
            <Icon name={visual().icon} size={13} color={visual().color} />
            <Text style={{ ...short(), flexShrink: 1, minWidth: 0, maxWidth: "42%" }}>
              {view().title?.trim() || view().objective.trim().split("\n")[0]}
            </Text>
            <Text style={{ ...short(), flexShrink: 0 }}>{`· ${missionText("title")}`}</Text>
            <Text style={{ ...short(), color: visual().color, flex: 1, minWidth: 0, textAlign: "right" }}>
              {editorVisible() ? missionText("editing") : status(view())}
            </Text>
            <Text style={{ ...short(), color: visual().color, flexShrink: 0 }}
              accessibilityLabel={progress("tasks", view().acceptedTasks, editorVisible() ? editorCount() : view().totalTasks)}>
              {formatCount(view().acceptedTasks)}/{formatCount(editorVisible() ? editorCount() : view().totalTasks)}
            </Text>
            <Icon name={mission.open() ? "chevron-up" : "chevron-down"} size={space.md} color={visual().color} />
          </View>
          <If when={pauseAction()}>
            {action => <IconButton icon={action() === "pause" ? "pause" : "play"} size="xs" variant="annotation"
              testID={props.prefix + `mission-${action()}`} accessibilityLabel={missionText(action())} tooltip={missionText(action())}
              style={compactLayout() ? { width: layout.touchTarget, height: layout.touchTarget } : undefined}
              disabled={!usable()} onPress={() => void act({ action: action() }, view())} />}
          </If>
          <If when={allows("clear") || allows("terminate")}>
            <View ref={el => menuAnchor.set(el)}>
              <IconButton icon="more" size="xs" variant="annotation" tooltip={tr("common.more")}
                accessibilityLabel={props.prefix + "session-mission-menu"} disabled={!usable() || Boolean(editing())}
                style={compactLayout() ? { width: layout.touchTarget, height: layout.touchTarget } : undefined}
                onPress={() => menuOpen.set(!menuOpen())} />
            </View>
          </If>
        </View>
        <DropdownMenu open={menuOpen()} anchor={menuAnchor()} placement="top" align="end"
          onClose={() => menuOpen.set(false)}
          items={(["terminate", "clear"] as const).filter(allows).map(action => ({
            id: `mission-${action}`, label: missionText(action), danger: true,
            icon: action === "clear" ? "trash" : "stop",
            accessibilityLabel: props.prefix + `mission-menu-${action}`,
            onSelect: () => confirm.set({ action, view: view() }),
          }))} />
        <If when={confirm()}>
          {entry => <InlineConfirmBar danger message={missionText(!sameRevision(entry().view) ? "changed" :
            entry().action === "clear" ? "clearPrompt" : "terminatePrompt")}
            confirmLabel={missionText(entry().action)} confirmTestID={props.prefix + `mission-confirm-${entry().action}`}
            onCancel={() => confirm.set(null)} onConfirm={() => {
              const pending = entry();
              if (!usable() || !sameRevision(pending.view) || !allows(pending.action)) {
                error.set(missionText("changed"));
                return;
              }
              confirm.set(null);
              void act({ action: pending.action }, pending.view);
            }} />}
        </If>
        <If when={error() || mission.readStatus() === "error" || mission.readStatus() === "unsupported"}>
          <View style={{ ...actions, paddingHorizontal: space.md, paddingVertical: space.xs }}>
            <Text style={textStyle("caption", { color: palette().warning })}>{error() || missionText(mission.readStatus() === "unsupported" ? "unavailable" : "readFailed")}</Text>
            <If when={mission.readStatus() === "error" || mission.readStatus() === "unsupported"}>
              <Button label={tr("common.refresh")} size="sm" variant="quiet" onPress={() => void mission.refresh()} />
            </If>
          </View>
        </If>
        <If when={editing()}>
          {entry => <View style={{ paddingHorizontal: space.sm, paddingVertical: space.xs,
            display: mission.open() && editorVisible() ? "flex" : "none" }}>
            <PlanCardSurface accessibilityLabel={props.prefix + "session-mission-editor"}>
              <View style={{ padding: space.sm, gap: space.sm }}>
                <If when={!sameRevision(entry().view)}>
                  <Button label={missionText("viewLatest")} testID={props.prefix + "mission-view-latest"} size="sm" variant="quiet"
                    onPress={() => { choosePhase(undefined); originalRevision.set(undefined); editorParked.set(true); }} />
                </If>
                <MissionPlanEditor plan={entry().plan} prefix={props.prefix} open={mission.open() && editorVisible()}
                  enabled={usable() && view().step === "awaiting_approval" && allows("adjust")} stale={!sameRevision(entry().view)}
                  onCount={editorCount.set} onCancel={() => editing.set(null)} onSave={async plan => {
                    if (await act({ action: "adjust", plan }, entry().view)) {
                      choosePhase(undefined);
                      editing.set(null);
                    }
                  }} />
              </View>
            </PlanCardSurface>
          </View>}
        </If>
        <If when={mission.open() && !editorVisible()}>
          <View style={{ paddingHorizontal: space.sm, paddingVertical: space.xs }}>
            <PlanCardSurface accessibilityLabel={props.prefix + "session-mission-details"}>
              <View style={{ padding: space.sm, gap: space.sm }}>
                <If when={editing()}>
                  <View style={actions}>
                    <Text style={textStyle("caption", { color: palette().warning })}>{missionText("localDraftRetained")}</Text>
                    <Button label={missionText("returnToDraft")} testID={props.prefix + "mission-return-to-draft"} size="sm" variant="quiet"
                      onPress={() => editorParked.set(false)} />
                  </View>
                </If>
                <If when={candidate()}>
                  <View style={actions}>
                    <Text role="header" style={textStyle("label")}>{missionText(showingCandidate() ? "candidatePlan" : "originalPlan")}</Text>
                    <Button label={missionText(showingCandidate() ? "viewOriginal" : "viewCandidate")}
                      testID={props.prefix + "mission-toggle-preview"} size="sm" variant="quiet" onPress={() => {
                        choosePhase(undefined);
                        originalRevision.set(showingCandidate() ? view().revision : undefined);
                      }} />
                  </View>
                </If>
                <If when={showScoped() && !overview() && rows().length > 0}>
                  <View style={actions}>
                    <Text role="header" style={{ ...textStyle("label"), flex: 1, minWidth: 0 }}>
                      {currentDetail()?.task?.title ?? activePhase()?.title ?? missionText("phaseList")}
                    </Text>
                    <Button label={missionText(task() && !expandedDraft() ? "taskList" : "fullPlan")}
                      size="sm" variant="quiet"
                      onPress={() => task() && !expandedDraft() ? task.set(undefined) : choosePhase(undefined)} />
                  </View>
                </If>
                <If when={mission.readOnly()}><Text style={textStyle("caption")}>{missionText("readOnly")}</Text></If>
                <If when={view().blocker}>{text => <Text style={textStyle("body")}>{text()}</Text>}</If>
                <If when={allows("retry")}>
                  <Button label={missionText("retry")} testID={props.prefix + "mission-retry"} size="sm"
                    disabled={!usable()} onPress={() => void act({ action: "retry" }, view())} />
                </If>
                <If when={showingCandidate() ? candidate() : null}>
                  {plan => <MissionChecklist phases={plan().phases} prefix={props.prefix + "candidate-"} />}
                </If>
                <If when={!showingCandidate() && !showScoped() ? expandedDraft() : null}>
                  {plan => <MissionChecklist phases={plan().phases} prefix={props.prefix}
                    onInspect={(phaseId, taskId) => { phase.set(phaseId); task.set(taskId); }} />}
                </If>
                <If when={readyChecks().length > 0 && !verify()}>
                  <CheckList checks={readyChecks()} evidence={[]} onConfirm={usable() ? check => inspectCheck(check, view()) : undefined} />
                </If>
                <If when={verify()}>
                  {pending => <View style={{ gap: space.sm }}>
                    <Text style={textStyle("body")}>{pending().check.acceptance}</Text>
                    <If when={!sameRevision(pending().view)}><Text style={textStyle("caption")}>{missionText("changed")}</Text></If>
                    <TextField value={summary()} placeholder={missionText("evidenceSummary")} accessibilityLabel={missionText("evidenceSummary")}
                      onChange={value => summary.set(value)} />
                    <View style={actions}>
                      <Button label={missionText("confirm_evidence")} size="sm" variant="primary"
                        testID={props.prefix + "mission-submit-evidence"}
                        disabled={!summary().trim() || !usable() || !allows("confirm_evidence") || !sameRevision(pending().view)}
                        onPress={() => void act({ action: "confirm_evidence", checkId: pending().check.id, summary: summary().trim() }, pending().view)} />
                      <Button label={tr("common.cancel")} size="sm" onPress={() => verify.set(null)} />
                    </View>
                  </View>}
                </If>
                <If when={overview()}>
                  <MissionChecklist phases={rows()} view={view()} prefix={props.prefix} detail={currentDetail()?.phase}
                    onInspect={(id, taskId) => { phase.set(id); task.set(taskId); }} />
                </If>
                <If when={showScoped() && phaseId() && !currentDetail()}>
                  <If when={detailFailed()} else={<Text style={textStyle("caption")}>{tr("common.loading")}</Text>}>
                    <View style={actions}>
                      <Text style={textStyle("caption")}>{missionText("readFailed")}</Text>
                      <Button label={tr("common.refresh")} size="sm" onPress={() => detailRetry.update(n => n + 1)} />
                    </View>
                  </If>
                </If>
                <If when={showScoped() ? currentDetail() : null}>
                  {entry => <>
                    <If when={task() || showDetails()}>
                      <If when={entry().task?.requirementIds.join(", ")}>
                        {refs => <Text style={textStyle("caption")}>{missionText("requirements")}: {refs()}</Text>}
                      </If>
                      <If when={(entry().task ?? entry().phase)?.dependsOn.join(", ")}>
                        {refs => <Text style={textStyle("caption")}>{missionText("dependencies")}: {refs()}</Text>}
                      </If>
                      <CheckList checks={(entry().task ?? entry().phase)?.checks ?? []} evidence={entry().evidence} />
                    </If>
                    <If when={!overview() && !task() ? entry().phase : null}>
                      {selected => <MissionChecklist phases={[selected()]} view={view()} prefix={props.prefix} tasksOnly
                        onInspect={(_, taskId) => task.set(taskId)} />}
                    </If>
                  </>}
                </If>
                <Button label={missionText(showDetails() ? "hideDetails" : "details")} testID={props.prefix + "mission-more"}
                  size="sm" variant="quiet" onPress={() => { showDetails.update(open => !open); confirm.set(null); }} />
                <If when={showDetails()}>
                  <Text style={textStyle("body")}>{view().objective}</Text>
                  <Text style={textStyle("caption")}>{progress("phases", view().acceptedPhases, view().totalPhases)}</Text>
                  <If when={view().sources.length > 0}>
                    <Text style={textStyle("label")}>{missionText("sources")}</Text>
                    <Each of={view().sources} key="index">
                      {source => <Text style={textStyle("caption")}>{source().path}</Text>}
                    </Each>
                  </If>
                  <CheckList checks={showingCandidate() ? candidate()?.finalChecks ?? [] :
                    readyChecks().length ? view().pendingChecks.filter(check => check.kind === "review") : view().pendingChecks}
                    evidence={showingCandidate() ? [] : view().evidence} />
                </If>
                <If when={candidate() && (allows("apply_preview") || allows("discard_preview"))}>
                  <View style={{ ...actions, justifyContent: "flex-end", borderTopWidth: 1, borderColor: palette().borderSubtle, paddingTop: space.sm }}>
                    <Each of={(["discard_preview", "apply_preview"] as const)} key="index">
                      {action => <If when={allows(action())}>
                        <Button label={missionText(action())} testID={props.prefix + `mission-${action()}`} size="sm"
                          variant={action() === "apply_preview" ? "primary" : undefined} disabled={!usable()}
                          onPress={async () => {
                            if (await act({ action: action() }, view())) choosePhase(undefined);
                          }} />
                      </If>}
                    </Each>
                  </View>
                </If>
                <If when={!candidate() && !editing() && (allows("adjust") || allows("approve"))}>
                  <If when={allows("adjust") && !expandedDraft()}>
                    <Text style={textStyle("caption", { color: palette().textMuted })}>{missionText("editUnavailable")}</Text>
                  </If>
                  <View style={{ ...actions, justifyContent: "flex-end", borderTopWidth: 1, borderColor: palette().borderSubtle, paddingTop: space.sm }}>
                    <If when={allows("adjust") ? expandedDraft() : null}>
                      {plan => <Button label={missionText("adjust")} testID={props.prefix + "mission-adjust"} size="sm"
                        disabled={!usable()} onPress={() => { error.set(""); editing.set({ view: view(), plan: plan() }); }} />}
                    </If>
                    <If when={allows("approve")}>
                      <Button label={missionText("approve")} testID={props.prefix + "mission-approve"} size="sm" variant="primary"
                        disabled={!usable()} onPress={async () => { if (await act({ action: "approve" }, view())) choosePhase(undefined); }} />
                    </If>
                  </View>
                </If>
              </View>
            </PlanCardSurface>
          </View>
        </If>
      </View>;
    }}
  </If>;
}

type TaskLabel = Pick<MissionTask, "id" | "title">;
type PhaseLabel = Pick<MissionPhaseSummary, "id" | "title"> & { tasks?: TaskLabel[] };

function MissionChecklist(props: {
  phases: PhaseLabel[]; prefix: string; onInspect?: (phaseId: string, taskId?: string) => void;
  view?: MissionView; detail?: PhaseLabel | null; tasksOnly?: boolean;
}) {
  type Row = { phase: PhaseLabel; task?: TaskLabel };
  const list = computed(() => props.phases.flatMap((phase): Row[] => {
    // Execution summaries omit tasks. Read only the selected phase, never fan out on expand.
    const tasks = phase.tasks ?? (phase.id === props.detail?.id ? props.detail?.tasks : undefined) ?? [];
    return [...(props.tasksOnly ? [] : [{ phase }]), ...tasks.map(task => ({ phase, task }))];
  }));
  const height = () => compactLayout() ? rowHeight : 34;
  const label = (row: Row) => row.task?.title ?? row.phase.title;
  const mark = (row: Row): MarkState => {
    const view = props.view;
    if (!view || !row.task) return "idle";
    if (view.acceptedTaskIds.includes(row.task.id)) return "done";
    if (row.phase.id !== view.currentPhaseId || view.step !== "execute_task") return "idle";
    const active = view.activeTaskIds?.includes(row.task.id) ?? (view.currentTaskId === row.task.id);
    return active ? currentMark(view) : "idle";
  };
  const count = (phase: PhaseLabel) => {
    const summary = props.view?.phases.find(row => row.id === phase.id);
    return summary ? `${formatCount(summary.acceptedTasks)}/${formatCount(summary.totalTasks)}` : formatCount(phase.tasks?.length ?? 0);
  };
  return <List<Row> each={list()} keyExtractor={row => row.task ? `task:${row.task.id}` : `phase:${row.phase.id}`} estimatedItemSize={height()}
    style={{ height: Math.min(list().length * height(), Math.min(340, windowSize().height * 0.38)) }}>
    {row => <View role={props.onInspect ? "button" : undefined} accessibilityLabel={label(row())}
      testID={props.prefix + (row().task ? `mission-task-${row().task?.id}` : `mission-${props.view ? "" : "draft-"}phase-${row().phase.id}`)}
      onPress={props.onInspect ? () => props.onInspect?.(row().phase.id, row().task?.id) : undefined}
      focusVisibleStyle={props.onInspect ? focusRingStyle() : undefined}
      hoverStyle={props.onInspect ? { backgroundColor: palette().surfaceSubtle } : undefined}
      style={{ height: height(), flexDirection: "row", alignItems: "center", gap: space.sm,
        borderTopWidth: !row().task && row().phase.id !== props.phases[0]?.id ? 1 : 0, borderColor: palette().borderSubtle,
        paddingHorizontal: space.xs, cursor: props.onInspect ? "pointer" : undefined }}>
      <If when={row().task}><StateMark state={mark(row())} /></If>
      <Text style={{ ...textStyle(row().task ? "body" : "label", { color: mark(row()) === "done" ? palette().textMuted : palette().text }),
        numberOfLines: 1, textOverflow: "ellipsis", flex: 1, minWidth: 0 }}>
        {label(row())}
      </Text>
      <If when={mark(row()) === "working"}>
        <Text testID={props.prefix + `mission-running-${row().task?.id}`} style={textStyle("caption", { color: palette().accent })}>
          {missionText("inProgress")}
        </Text>
      </If>
      <If when={!row().task}>
        <Text style={textStyle("caption", { color: palette().textMuted })}>{count(row().phase)}</Text>
      </If>
    </View>}
  </List>;
}
