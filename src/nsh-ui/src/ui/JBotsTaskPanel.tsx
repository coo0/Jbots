import { computed, Scroll, signal, View } from "nsh";
import { TextLabel } from "../../../../design-system/packages/nsh-ui/src/appearance";
import { Button } from "../../../../design-system/packages/nsh-ui/src/controls";
import { ChatComposerQueue, ChatComposerQueueItem } from "../../../../design-system/packages/nsh-ui/src/flowChat";
import { backendConnection } from "../bridge";
import { primaryComposerDraft, type ComposerDraft } from "../composerDraftStore";
import { formatCount } from "../format";
import { currentLocale, tr } from "../i18n";
import { clearFinishedTasks, hideTask, jbotsTasks, markTaskRead } from "../jbotsTaskStore";
import { activeSessionDevice, activeSessionKey } from "../sessionIdentity";
import { activeWorkspaceKey } from "../state";
import { selectSecondarySession } from "../splitSessionStore";
import { compactLayout } from "../theme";
import { pushToast } from "./overlays";
import { taskTitle, taskCounts, statuses } from "../jbotsTaskPresentation";

type Task = ReturnType<typeof jbotsTasks>[number];
type DraftAction = "revise" | "cancel" | "retry";

const statusLabels = {
  running: "common.running",
  completed: "state.done",
  failed: "common.failed",
  cancelled: "common.cancelled",
  interrupted: "background.status.interrupted",
} as const satisfies Record<Task["status"], string>;

function localLabel(simplified: string, traditional: string, english: string) {
  const locale = currentLocale();
  return locale === "zh-CN" ? simplified : locale === "zh-TW" ? traditional : english;
}

const unreadLabel = () => localLabel("未读", "未讀", "Unread");

function draftOccupied(draft: ComposerDraft): boolean {
  return Boolean(draft.text || draft.acpHandoff || draft.images.length || draft.files.length || draft.references.length);
}

function taskIdentity(task: Task): string {
  return JSON.stringify([task.owner, task.task]);
}

function taskDraft(task: Task, action: DraftAction): string {
  const name = JSON.stringify(task.task);
  if (action === "revise") {
    return `请修改后台任务 ${name}（版本 ${task.version}），保留未变更的原始约束。新的要求：\n`;
  }
  if (action === "cancel") {
    return `请取消后台任务 ${name}（版本 ${task.version}）。`;
  }
  // A stopped task cannot be revised or created again with its registered name.
  return `请重试后台任务 ${name}（版本 ${task.version}）。先确认原目标、约束和工作区，再用新的唯一任务名重新创建，不要重复派发仍在运行的任务；无法确认原要求时先向我核实。`;
}

function TaskRow(props: {
  task: Task;
  notification?: boolean;
  draftBusy?: boolean;
  onView: (task: Task) => void;
  onDraft?: (task: Task, action: DraftAction) => void;
  onHide?: (task: Task) => void;
}) {
  const title = () => taskTitle(props.task);
  const status = () => tr(statusLabels[props.task.status]);
  const actionWidth = () => currentLocale().startsWith("zh") ? 44 : 64;
  const running = () => props.task.status === "running";
  const draftHint = () => props.draftBusy
    ? localLabel("请先处理主输入框中的草稿", "請先處理主輸入框中的草稿", "Finish the existing draft first")
    : undefined;
  return (
    <ChatComposerQueueItem
      integrated
      message={<TextLabel size={12} weight={props.task.unread ? "600" : "400"}
        style={{ minWidth: 0, numberOfLines: 1, textOverflow: "ellipsis" }}>{title()}</TextLabel>}
      status={<View style={{ width: currentLocale().startsWith("zh") ? 52 : 86, flexShrink: 0, alignItems: "flex-end" }}>
        <TextLabel size={11} tone={props.task.unread ? "accent" : "muted"}>
        {props.task.unread && !props.notification ? `• ${status()}` : status()}
        </TextLabel>
      </View>}
      actions={
        <View style={{ flexDirection: "row", alignItems: "center", flexShrink: 0 }}>
          <Button size="xs" variant="quiet" style={{ width: actionWidth() }} label={tr("common.inspect")}
            accessibilityLabel={`${tr("common.inspect")} · ${title()}`}
            disabled={!props.task.workerId} onPress={() => props.onView(props.task)} />
          <If when={!props.notification && running()}>
            <Button size="xs" variant="quiet" style={{ width: actionWidth() }} label={tr("common.edit")}
              disabled={props.draftBusy} tooltip={draftHint()} onPress={() => props.onDraft?.(props.task, "revise")} />
            <Button size="xs" variant="quiet" style={{ width: actionWidth() }} label={tr("common.cancel")}
              disabled={props.draftBusy} tooltip={draftHint()} onPress={() => props.onDraft?.(props.task, "cancel")} />
          </If>
          <If when={!props.notification && !running()}>
            <If when={props.task.status === "completed"}>
              <View style={{ width: actionWidth(), flexShrink: 0 }} />
            </If>
            <If when={props.task.status !== "completed"}>
              <Button size="xs" variant="quiet" style={{ width: actionWidth() }} label={tr("common.retry")}
                disabled={props.draftBusy} tooltip={draftHint()} onPress={() => props.onDraft?.(props.task, "retry")} />
            </If>
            <Button size="xs" variant="quiet" style={{ width: actionWidth() }} label={tr("common.dismiss")} onPress={() => props.onHide?.(props.task)} />
          </If>
        </View>
      }
    />
  );
}

export function JBotsTaskPanel() {
  const scope = computed(() => {
    const session = activeSessionKey();
    return session ? JSON.stringify([session, activeWorkspaceKey()?.workspaceId]) : null;
  });
  const tasks = computed(() => scope() ? jbotsTasks() : []);
  const expanded = signal<{ scope: string; connection: ReturnType<typeof backendConnection> } | null>(null);
  const open = () => expanded()?.scope === scope() && expanded()?.connection === backendConnection();
  const toggle = (value: boolean) => {
    const current = scope();
    expanded.set(value && current ? { scope: current, connection: backendConnection() } : null);
  };
  const draftBusy = computed(() => tasks().length > 0 && draftOccupied(primaryComposerDraft.capture().read()));
  const heading = computed(() => {
    const counts = taskCounts(tasks());
    const parts = [tr("background.title")];
    if (!open()) {
      for (const status of statuses) {
        if (counts[status]) parts.push(`${tr(statusLabels[status])} ${formatCount(counts[status])}`);
      }
    }
    if (counts.unread) parts.push(`${unreadLabel()} ${formatCount(counts.unread)}`);
    return parts.join(" · ");
  });
  const newestCompletion = computed(() => {
    let newest: Task | undefined;
    for (const task of tasks()) {
      if (task.unread && task.status === "completed" && (!newest || task.updatedAt > newest.updatedAt)) newest = task;
    }
    return newest;
  });
  const visibleTask = (task: Task) => tasks().find(current =>
    current.owner === task.owner && current.task === task.task
      && current.workerId === task.workerId && current.turnId === task.turnId && current.version === task.version);

  const view = (task: Task) => {
    const current = visibleTask(task);
    if (!current?.workerId) return;
    const device = activeSessionDevice();
    if (compactLayout()) {
      pushToast(localLabel("请加宽窗口后查看右侧会话", "請加寬視窗後查看右側會話", "Widen the window to view the side pane"), "info");
      return;
    }
    selectSecondarySession(current.workerId, device, current.workspaceId, {
      onSelected: () => {
        const selected = visibleTask(current);
        if (selected?.unread) markTaskRead(selected);
      },
    });
  };
  const stage = (task: Task, action: DraftAction) => {
    const current = visibleTask(task);
    if (!current || (action === "retry" ? current.status === "running" || current.status === "completed"
      : current.status !== "running")) return;
    const target = primaryComposerDraft.capture();
    if (target.isVisible()) {
      target.update(draft => draftOccupied(draft) ? draft : { ...draft, text: taskDraft(current, action) });
    }
  };
  const hide = (task: Task) => {
    const current = visibleTask(task);
    if (current && current.status !== "running") hideTask(current);
  };

  return (
    <If when={tasks().length > 0}>
      <View testID="jbots-task-panel" style={{ minWidth: 0, flexShrink: 0 }}>
        <If when={tasks().length === 1}>
          {() => <View accessibilityLiveRegion="polite" style={{ minWidth: 0 }}>
            <TaskRow task={tasks()[0]!} draftBusy={draftBusy()} onView={view} onDraft={stage} onHide={hide} />
          </View>}
        </If>
        <If when={tasks().length > 1}>
          <If when={!open() && newestCompletion() != null}>
            {() => <View testID="jbots-task-completion" accessibilityLiveRegion="polite" style={{ minWidth: 0 }}>
              <TaskRow task={newestCompletion()!} notification onView={view} />
            </View>}
          </If>
          <ChatComposerQueue integrated label="jbots-task-queue" toggleLabel={heading()}
            title={heading()}
            count={formatCount(tasks().length)} open={open()} onOpenChange={toggle}
            actions={<If when={open() && tasks().some(task => task.status !== "running")}>
              <Button size="xs" variant="quiet" testID="jbots-task-clear-finished"
                label={localLabel("清除已结束", "清除已結束", "Clear finished")}
                onPress={() => clearFinishedTasks()} />
            </If>}>
            <Scroll style={{ maxHeight: 168, minHeight: 0 }} scrollbar={true}>
              <Each of={tasks()} key={taskIdentity}>
                {task => <TaskRow task={task()} draftBusy={draftBusy()} onView={view} onDraft={stage} onHide={hide} />}
              </Each>
            </Scroll>
          </ChatComposerQueue>
        </If>
      </View>
    </If>
  );
}
