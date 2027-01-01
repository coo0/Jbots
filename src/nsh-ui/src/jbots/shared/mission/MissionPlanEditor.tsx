import { cleanup, computed, effect, List, PanResponder, signal, Text, untracked, View, windowSize, type ListRef, type ViewRef } from "nsh";
import { formatCount } from "../../../format";
import { tr } from "../../../i18n";
import { compactLayout, layout, palette, radii, space, textStyle } from "../../../theme";
import { StateMark } from "../../../ui/fleet";
import { DropdownMenu } from "../../../ui/overlays";
import { Button, IconButton, InlineConfirmBar, TextField } from "../../../ui/primitives";
import { missionText } from "./messages";
import { missionPlanProblem, moveMissionPlanNode, removeMissionPlanNode, updateMissionPlanItem,
  type MissionPhase, type MissionPlan, type MissionPlanNode, type MissionTask } from "./model";

const line = { flexDirection: "row", alignItems: "center", gap: space.xs } as const;
const rowHeight = () => compactLayout() ? layout.touchTarget : 36;
type Row = { key: string; kind: "phase" | "task" | "addTask" | "addPhase"; phase?: MissionPhase; task?: MissionTask };
type AddTarget = { phaseId: string } | { index: number };
type Drop = { key: string; node: MissionPlanNode; after: boolean };

export function MissionPlanEditor(props: {
  plan: MissionPlan;
  prefix: string;
  open: boolean;
  enabled: boolean;
  stale: boolean;
  onCancel: () => void;
  onCount: (count: number) => void;
  onSave: (plan: MissionPlan) => Promise<void>;
}) {
  const initialPlan = props.plan;
  const draft = signal(initialPlan);
  // Do not reuse IDs removed from this draft, even before it is saved.
  const ids = new Set([...initialPlan.requirements.map(req => req.id), ...initialPlan.finalChecks.map(check => check.id),
    ...initialPlan.phases.flatMap(phase => [phase.id, ...phase.checks.map(check => check.id),
      ...phase.tasks.flatMap(task => [task.id, ...task.checks.map(check => check.id)])])]);
  const problem = signal("");
  const deleting = signal<{ node: MissionPlanNode; title: string } | null>(null);
  const adding = signal<AddTarget | null>(null);
  const menu = signal<{ id: string; anchor: ViewRef } | null>(null);
  const drop = signal<Drop | null>(null);
  const moving = signal<MissionPlanNode | null>(null);
  const count = computed(() => draft().phases.reduce((total, phase) => total + phase.tasks.length, 0));
  const saveProblem = computed(() => missionPlanProblem(draft(), true));
  const rows = computed<Row[]>(() => [...draft().phases.flatMap((phase): Row[] => [
    { key: phase.id, kind: "phase", phase },
    ...phase.tasks.map((task): Row => ({ key: task.id, kind: "task", phase, task })),
    { key: `+${phase.id}`, kind: "addTask", phase },
  ]), { key: "+", kind: "addPhase" }]);
  const mutable = () => props.enabled && !props.stale && !adding() && !deleting();
  let list: ListRef | undefined;
  let offset = 0;
  let scrollLimit = 0;
  let bounds: { x: number; y: number; width: number; height: number } | null = null;
  let pointer = { x: 0, y: 0 };
  let timer: ReturnType<typeof setInterval> | undefined;

  function stopDrag() {
    clearInterval(timer);
    timer = undefined;
    moving.set(null);
    drop.set(null);
    bounds = null;
  }
  cleanup(stopDrag);
  effect(() => {
    const total = count();
    untracked(() => props.onCount(total));
  });
  effect(() => {
    if (!props.open) untracked(() => { stopDrag(); menu.set(null); });
  });

  function apply(plan: MissionPlan) {
    const issue = missionPlanProblem(plan);
    problem.set(issue ? missionText(issue) : "");
    if (issue) return false;
    draft.set(plan);
    return true;
  }
  function selectDrop() {
    const source = moving();
    if (!bounds || !source || pointer.x < bounds.x || pointer.x > bounds.x + bounds.width ||
        pointer.y < bounds.y || pointer.y >= bounds.y + bounds.height) { drop.set(null); return; }
    const index = (pointer.y - bounds.y + offset) / rowHeight();
    const row = rows()[Math.floor(index)];
    if (!row) { drop.set(null); return; }
    const last = draft().phases.at(-1);
    const phase = row.phase ?? last;
    if (!phase) { drop.set(null); return; }
    const half = index % 1 >= 0.5;
    const after = source.taskId ? row.kind !== "phase" && (row.kind !== "task" || half) : row.kind !== "phase" || half;
    const key = source.taskId ? row.key : after ? `+${phase.id}` : phase.id;
    const target = { key, node: { phaseId: phase.id, taskId: source.taskId ? row.task?.id : undefined }, after };
    if (target.key !== drop()?.key || target.after !== drop()?.after) drop.set(target);
  }
  function startDrag(node: MissionPlanNode, x: number, y: number) {
    stopDrag();
    if (!mutable() || !list) return;
    pointer = { x, y };
    moving.set(node);
    void list.measure().then(box => {
      if (!box || moving() !== node || !props.open) return;
      bounds = { ...box.pagePosition, ...box.bounds.size };
      selectDrop();
      timer = setInterval(() => {
        if (!props.open || !mutable()) { stopDrag(); return; }
        if (!bounds || pointer.x < bounds.x || pointer.x > bounds.x + bounds.width ||
            pointer.y < bounds.y || pointer.y >= bounds.y + bounds.height) return;
        const edge = rowHeight() * 0.65;
        const speed = pointer.y < bounds.y + edge ? -10 : pointer.y > bounds.y + bounds.height - edge ? 10 : 0;
        const next = Math.max(0, Math.min(scrollLimit, offset + speed));
        if (speed && next !== offset) list?.scrollTo({ y: next, animated: false });
      }, 32);
    }).catch(() => { if (moving() === node) stopDrag(); });
  }
  function movePointer(x: number, y: number) {
    if (!moving()) return;
    pointer = { x, y };
    selectDrop();
  }
  function finishDrag() {
    const source = moving();
    const target = drop();
    stopDrag();
    if (source && target && mutable()) {
      const next = moveMissionPlanNode(draft(), source, target.node, target.after);
      if (next !== draft()) apply(next);
    }
  }
  function openPhaseMenu(phase: MissionPhase, anchor: ViewRef) {
    if (mutable()) menu.set({ id: phase.id, anchor });
  }
  function addNode(target: AddTarget, title: string, acceptance: string, requirementId: string, phaseTitle: string, phaseAcceptance: string) {
    const current = draft();
    if (!props.enabled || props.stale || !current.requirements.some(req => req.id === requirementId)) return;
    const id = (kind: string) => {
      let i = 1;
      while (ids.has(`user-${kind}-${i}`)) i += 1;
      const next = `user-${kind}-${i}`;
      ids.add(next);
      return next;
    };
    const task: MissionTask = { id: id("task"), title, requirementIds: [requirementId], dependsOn: [],
      checks: [{ id: id("check"), kind: "review", acceptance }] };
    const phases = [...current.phases];
    if ("phaseId" in target) {
      const index = phases.findIndex(phase => phase.id === target.phaseId);
      if (index < 0) return;
      const phase = phases[index]!;
      phases[index] = { ...phase, tasks: [...phase.tasks, task] };
    } else {
      phases.splice(target.index, 0, { id: id("phase"), title: phaseTitle, dependsOn: [], tasks: [task],
        checks: [{ id: id("check"), kind: "review", acceptance: phaseAcceptance }] });
    }
    if (apply({ ...current, phases })) adding.set(null);
  }

  return <>
    <List<Row> ref={node => { list = node; }} testID={props.prefix + "mission-edit-list"} each={rows()}
      keyExtractor={row => row.key} estimatedItemSize={rowHeight()}
      style={{ height: Math.min(rows().length * rowHeight(), Math.max(rowHeight() * 2, Math.min(330, windowSize().height * 0.34))) }}
      onScroll={event => { offset = event.offset.y; scrollLimit = Math.max(0, event.contentSize.height - event.size.height); selectDrop(); }}>
      {row => <MissionEditRow row={row} prefix={props.prefix} enabled={mutable()} stale={props.stale}
        drop={drop()?.key === row().key ? drop()?.after ? "after" : "before" : undefined}
        dragging={moving()?.taskId ? moving()?.taskId === row().key : moving()?.phaseId === row().key}
        onStartDrag={startDrag} onMoveDrag={movePointer} onDrop={finishDrag} onCancelDrag={stopDrag}
        onTitle={title => {
          const { phase, task } = row();
          if (phase) { problem.set(""); draft.update(plan => updateMissionPlanItem(plan, phase.id, { ...(task ?? phase), title })); }
        }} onMenu={openPhaseMenu} onAdd={() => {
          problem.set("");
          const phaseId = row().phase?.id;
          adding.set(phaseId ? { phaseId } : { index: draft().phases.length });
        }} onDelete={() => {
          const { phase, task } = row();
          if (phase && task) deleting.set({ node: { phaseId: phase.id, taskId: task.id }, title: task.title });
        }} />}
    </List>
    <DropdownMenu open={Boolean(menu())} anchor={menu()?.anchor ?? null} placement="top" align="end"
      items={phaseMenuItems(menu()?.id)} onClose={() => menu.set(null)} />
    <If when={adding()}>
      {target => <AddPlanNode target={target()} requirements={draft().requirements} enabled={props.enabled && !props.stale} prefix={props.prefix}
        open={props.open} onCancel={() => adding.set(null)} onAdd={(title, acceptance, requirementId, phaseTitle, phaseAcceptance) =>
          addNode(target(), title, acceptance, requirementId, phaseTitle, phaseAcceptance)} />}
    </If>
    <If when={deleting()}>
      {entry => <InlineConfirmBar danger message={`${missionText(entry().node.taskId ? "deleteTaskPrompt" : "deletePhasePrompt")} ${entry().title}`}
        confirmLabel={tr("common.delete")} confirmTestID={props.prefix + "mission-confirm-delete-node"}
        onCancel={() => deleting.set(null)} onConfirm={() => {
          const pending = entry();
          deleting.set(null);
          if (props.enabled && !props.stale) apply(removeMissionPlanNode(draft(), pending.node));
        }} />}
    </If>
    <View style={{ gap: space.xs, paddingTop: space.sm, borderTopWidth: 1, borderColor: palette().borderSubtle }}>
      <If when={props.stale || problem() || (draft() !== initialPlan && saveProblem())}>
        <Text accessibilityLiveRegion="polite" style={textStyle("caption", { color: palette().warning })}>
          {props.stale ? missionText("staleManualDraft") : problem() || missionText(saveProblem() ?? "incompletePlan")}
        </Text>
      </If>
      <View style={{ ...line, flexWrap: "wrap" }}>
        <Text testID={props.prefix + "mission-editor-count"} style={{ ...textStyle("caption", { color: palette().textMuted }), flexGrow: 1 }}>
          {missionText("planCount", { done: formatCount(draft().phases.length), total: formatCount(count()) })}
        </Text>
        <Button label={tr("common.cancel")} testID={props.prefix + "mission-cancel-edit"} size="sm" onPress={props.onCancel} />
        <Button label={missionText("savePlan")} testID={props.prefix + "mission-save-plan"} size="sm" variant="primary"
          disabled={!mutable() || draft() === initialPlan || Boolean(saveProblem()) || Boolean(moving())}
          onPress={() => { if (mutable() && !saveProblem()) void props.onSave(draft()); }} />
      </View>
    </View>
  </>;

  function phaseMenuItems(id: string | undefined) {
    if (!id) return [];
    const insertAt = (delta: number) => {
      const index = draft().phases.findIndex(phase => phase.id === id);
      if (index >= 0 && mutable()) adding.set({ index: index + delta });
    };
    return [
      { id: "above", label: missionText("insertAbove"), onSelect: () => insertAt(0) },
      { id: "below", label: missionText("insertBelow"), onSelect: () => insertAt(1) },
      { id: "delete", label: missionText("deletePhase"), danger: true, onSelect: () => {
        const phase = draft().phases.find(item => item.id === id);
        if (phase && mutable()) deleting.set({ node: { phaseId: phase.id }, title: phase.title });
      } },
    ];
  }
}

function MissionEditRow(props: {
  row: () => Row; prefix: string; enabled: boolean; stale: boolean; dragging: boolean; drop?: "before" | "after";
  onStartDrag: (node: MissionPlanNode, x: number, y: number) => void; onMoveDrag: (x: number, y: number) => void;
  onDrop: () => void; onCancelDrag: () => void; onTitle: (title: string) => void;
  onMenu: (phase: MissionPhase, anchor: ViewRef) => void; onAdd: () => void; onDelete: () => void;
}) {
  let anchor: ViewRef | undefined;
  const pan = PanResponder.create({
    onStartShouldSetPanResponder: () => props.enabled,
    onPanResponderGrant: (_event, state) => {
      const { phase, task } = props.row();
      if (phase) props.onStartDrag({ phaseId: phase.id, taskId: task?.id }, state.x0, state.y0);
    },
    onPanResponderMove: (_event, state) => props.onMoveDrag(state.moveX, state.moveY),
    onPanResponderRelease: props.onDrop,
    onPanResponderTerminate: props.onCancelDrag,
  });
  return <View style={{ ...line, height: rowHeight(), minWidth: 0, borderRadius: radii.sm, paddingHorizontal: space.xs,
    backgroundColor: props.dragging ? palette().accentSoft : props.row().kind === "phase" ? palette().surfaceSubtle : undefined }}>
    <If when={props.drop}>
      {edge => <View style={{ pointerEvents: "none", position: "absolute", left: 0, right: 0,
        top: edge() === "before" ? 0 : undefined, bottom: edge() === "after" ? 0 : undefined,
        height: 2, backgroundColor: palette().accent }} />}
    </If>
    <If when={props.row().kind === "phase" || props.row().kind === "task"} else={
      <Button label={missionText(props.row().kind === "addTask" ? "addTask" : "addPhase")} leadingIcon="plus" size="sm" variant="quiet"
        testID={props.prefix + (props.row().phase ? `mission-add-task-${props.row().phase?.id}` : "mission-add-phase")}
        disabled={!props.enabled} onPress={props.onAdd} />
    }>
      <View {...pan.panHandlers} testID={props.prefix + `mission-drag-${props.row().key}`}
        accessibilityLabel={missionText(props.row().kind === "phase" ? "dragPhase" : "dragTask")}
        style={{ justifyContent: "center", alignItems: "center", width: compactLayout() ? rowHeight() : 23, height: rowHeight(), cursor: "grab" }}>
        <Each of={[0, 1, 2]} key="index">
          {() => <View style={{ flexDirection: "row", gap: 3, marginVertical: 1 }}>
            <View style={{ width: 2, height: 2, borderRadius: 1, backgroundColor: palette().textMuted }} />
            <View style={{ width: 2, height: 2, borderRadius: 1, backgroundColor: palette().textMuted }} />
          </View>}
        </Each>
      </View>
      <If when={props.row().kind === "task"}><StateMark state="idle" /></If>
      <TextField value={props.row().task?.title ?? props.row().phase?.title ?? ""} size="sm" variant="soft"
        style={{ flex: 1, minWidth: 0 }} accessibilityLabel={missionText(props.row().kind === "phase" ? "phaseTitle" : "taskTitle")}
        testID={props.prefix + `mission-edit-title-${props.row().key}`} readonly={props.stale}
        disabled={!props.enabled && !props.stale} onChange={props.onTitle} />
      <If when={props.row().kind === "phase"} else={
        <IconButton icon="close" tooltip={missionText("deleteTask")} accessibilityLabel={missionText("deleteTask")} size="xs"
          testID={props.prefix + `mission-remove-${props.row().key}`} disabled={!props.enabled} onPress={props.onDelete} />
      }>
        <Text style={textStyle("caption", { color: palette().textMuted })}>{formatCount(props.row().phase?.tasks.length ?? 0)}</Text>
        <View ref={node => { anchor = node; }}>
          <IconButton icon="more" size="xs" tooltip={missionText("phaseActions")} accessibilityLabel={missionText("phaseActions")}
            testID={props.prefix + `mission-phase-menu-${props.row().key}`} disabled={!props.enabled} onPress={() => {
              const phase = props.row().phase;
              if (phase && anchor) props.onMenu(phase, anchor);
            }} />
        </View>
      </If>
    </If>
  </View>;
}

function AddPlanNode(props: {
  target: AddTarget; requirements: MissionPlan["requirements"]; open: boolean; enabled: boolean; prefix: string;
  onCancel: () => void; onAdd: (title: string, acceptance: string, requirementId: string, phaseTitle: string, phaseAcceptance: string) => void;
}) {
  const title = signal("");
  const acceptance = signal("");
  const phaseTitle = signal("");
  const phaseAcceptance = signal("");
  const requirement = signal("");
  const picking = signal(false);
  const anchor = signal<ViewRef | null>(null);
  const isPhase = "index" in props.target;
  const canAdd = () => props.enabled && Boolean(requirement() && title().trim() && acceptance().trim() &&
    (!isPhase || (phaseTitle().trim() && phaseAcceptance().trim())));
  return <View style={{ gap: space.xs }}>
    <If when={isPhase}>
      <TextField size="sm" value={phaseTitle()} placeholder={missionText("phaseTitle")} accessibilityLabel={missionText("phaseTitle")} onChange={phaseTitle.set} />
      <TextField size="sm" value={phaseAcceptance()} placeholder={missionText("phaseCriterion")} accessibilityLabel={missionText("phaseCriterion")} onChange={phaseAcceptance.set} />
    </If>
    <TextField testID={props.prefix + "mission-new-task-title"} size="sm" value={title()} placeholder={missionText("taskTitle")} accessibilityLabel={missionText("taskTitle")} onChange={title.set} />
    <TextField testID={props.prefix + "mission-new-task-criterion"} size="sm" value={acceptance()} placeholder={missionText("taskCriterion")} accessibilityLabel={missionText("taskCriterion")} onChange={acceptance.set} />
    <View style={{ ...line, flexWrap: "wrap" }}>
      <View ref={node => anchor.set(node ?? null)}>
        <Button label={requirement() || missionText("pickRequirement")} size="sm" leadingIcon="chevron-down"
          accessibilityLabel={missionText("pickRequirement")} onPress={() => picking.update(open => !open)} />
      </View>
      <DropdownMenu open={props.open && picking()} anchor={anchor()} placement="top" onClose={() => picking.set(false)}
        items={props.requirements.map(req => ({ id: req.id, label: req.text, hint: req.id, onSelect: () => requirement.set(req.id) }))} />
      <Button label={tr("common.cancel")} size="sm" onPress={props.onCancel} />
      <Button label={missionText(isPhase ? "addPhase" : "addTask")} testID={props.prefix + "mission-confirm-add-node"} size="sm"
        disabled={!canAdd()} onPress={() => {
          if (canAdd()) props.onAdd(title().trim(), acceptance().trim(), requirement(), phaseTitle().trim(), phaseAcceptance().trim());
        }} />
    </View>
  </View>;
}
