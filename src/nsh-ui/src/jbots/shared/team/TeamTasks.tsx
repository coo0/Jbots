import { Text, View, signal } from "nsh";
import { formatCount } from "../../../format";
import { tr } from "../../../i18n";
import { palette, space, textStyle } from "../../../theme";
import { Button, IconButton, InputBox } from "../../../ui/primitives";
import { teamText } from "./messages";
import { TeamContext, type TeamFence, type TeamTask } from "./store";

const status = (task: TeamTask) => teamText(`state.${task.state}`);
const muted = () => ({ ...textStyle("caption"), color: palette().textSecondary });
type Delivery = TeamTask["deliveries"][number];
type Decision = { kind: "accept" | "reject"; fence: TeamFence; delivery: Delivery };

export function TeamTasks(props: { inspect: (ids: string[]) => void; openMember: (id: string) => Promise<void>; opening: boolean }) {
  const team = TeamContext();
  const checked = signal<string[]>([]);
  const toggle = (id: string) => checked.update(ids => ids.includes(id) ? ids.filter(value => value !== id) : [...ids, id]);
  const selected = signal<string | null>(null);
  const model = () => team?.lead()?.team;
  const tasks = () => Object.values(model()?.tasks ?? {});
  const inspectable = (item: TeamTask) => Boolean(item.deliveries.at(-1)?.evidence.sourceDigest);
  const selection = () => checked().filter(id => {
    const item = model()?.tasks?.[id];
    return item && inspectable(item);
  });
  const task = () => model()?.tasks?.[selected() ?? ""];
  return <View testID="jbots-team-tasks" style={{ gap: space.xs }}>
    <If when={task()} else={<>
      <If when={tasks().length === 0}><Text style={muted()}>{teamText("noTasks")}</Text></If>
      <If when={selection().length > 0}>
        <Button label={teamText("inspectSelected", formatCount(selection().length))} testID="jbots-team-inspect-selected"
          disabled={team?.busy()} onPress={() => props.inspect(selection())} />
      </If>
      <Each of={tasks()} key={item => item.id}>{item => (
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
          <If when={inspectable(item())}>
            <IconButton icon="check" shape="square" active={checked().includes(item().id)} variant="outline"
              accessibilityLabel={`${teamText("selectDiff")} · ${item().spec.objective}`} tooltip={teamText("selectDiff")}
              testID={`jbots-team-select-${item().id}`} onPress={() => toggle(item().id)} />
          </If>
          <Button label={`${status(item())} · ${item().spec.objective}`} testID={`jbots-team-task-${item().id}`}
            size="sm" style={{ flex: 1, minWidth: 0 }} onPress={() => selected.set(item().id)} />
        </View>
      )}</Each>
    </>}>
      {item => <TeamTaskDetail inspect={() => props.inspect([item().id])} task={item()} openMember={props.openMember} opening={props.opening} back={() => selected.set(null)} />}
    </If>
  </View>;
}

function TeamTaskDetail(props: { inspect: () => void; task: TeamTask; openMember: (id: string) => Promise<void>; opening: boolean; back: () => void }) {
  const team = TeamContext();
  const decision = signal<Decision | null>(null);
  const history = signal(false);
  const feedback = signal("");
  const model = () => team?.lead()?.team;
  const member = () => model()?.members[props.task.spec.memberId];
  // The core checks the final delivery, not the most recent matching digest.
  const delivery = () => props.task.deliveries.at(-1);
  const canDecide = () => props.task.state === "awaiting_user" && Boolean(delivery());
  const begin = (kind: Decision["kind"]) => {
    const view = model();
    const current = delivery();
    if (!view || !current || !canDecide() || (kind === "accept" && !current.evidence.sourceDigest)) return;
    feedback.set("");
    decision.set({ kind, fence: { teamId: view.id, revision: view.revision }, delivery: current });
  };
  const stale = () => {
    const captured = decision();
    const current = delivery();
    return !captured || !canDecide() || captured.fence.teamId !== model()?.id || captured.fence.revision !== model()?.revision ||
      captured.delivery.version !== current?.version || captured.delivery.evidence.sourceDigest !== current?.evidence.sourceDigest ||
      captured.delivery.evidence.artifactDigest !== current?.evidence.artifactDigest;
  };
  const submit = async () => {
    const choice = decision();
    if (!team || !choice || stale()) return;
    const { version, evidence } = choice.delivery;
    const taskId = props.task.id;
    if (choice.kind === "accept" && evidence.sourceDigest) {
      if (await team.mutate({ type: "accept", taskId, version, sourceDigest: evidence.sourceDigest,
        artifactDigest: evidence.artifactDigest }, choice.fence)) decision.set(null);
    } else if (choice.kind === "reject" && feedback().trim()) {
      if (await team.mutate({ type: "reject", taskId, version, feedback: feedback().trim() }, choice.fence)) decision.set(null);
    }
  };
  return <View testID="jbots-team-task-detail" style={{ gap: space.xs }}>
    <Button size="sm" label={teamText("tasks")} leadingIcon="arrow-left" onPress={props.back} />
    <Text style={{ ...textStyle("label"), color: palette().text }}>{props.task.spec.objective}</Text>
    <Text testID="jbots-team-task-state" style={muted()}>{status(props.task)}</Text>
    <If when={props.task.attempt > 0}><Text style={muted()}>{teamText("attempt", formatCount(props.task.attempt))}</Text></If>
    <If when={props.task.note !== delivery()?.review?.note && props.task.note !== delivery()?.feedback && props.task.note}>{note => <Text style={muted()}>{note()}</Text>}</If>
    <If when={props.task.effectError}>{error => <Text style={muted()}>{error()}</Text>}</If>
    <If when={props.task.commit}>{commit => <Text style={muted()}>{teamText("commit", commit().commitId)}</Text>}</If>
    <If when={member()?.ready && !member()?.retired}>
      <Button size="sm" label={`${teamText("openMember")} · ${member()?.name ?? ""}`} testID="jbots-team-open-task-member"
        disabled={props.opening} onPress={() => { void props.openMember(props.task.spec.memberId); }} />
    </If>
    <If when={decision()} else={<>
      <If when={delivery()?.evidence.sourceDigest}>
        <Button testID="jbots-team-inspect" label={teamText("inspect")} leadingIcon="file-code" disabled={team?.busy()} onPress={props.inspect} />
      </If>
      <If when={props.task.deliveries.length > 1}>
        <Button label={teamText("history")} expanded={history()} testID="jbots-team-history" onPress={() => history.update(value => !value)} />
        <If when={history()}>
          <Each of={props.task.deliveries.slice(0, -1)} key={item => item.version}>{item => <DeliveryDetails delivery={item()} />}</Each>
        </If>
      </If>
      <If when={delivery()}>{item => <DeliveryDetails delivery={item()} />}</If>
      <If when={canDecide()}>
        <Button size="sm" label={teamText("accept")} testID="jbots-team-accept"
          disabled={team?.busy() || !delivery()?.evidence.sourceDigest} onPress={() => begin("accept")} />
        <Button size="sm" label={teamText("reject")} testID="jbots-team-reject" disabled={team?.busy()} onPress={() => begin("reject")} />
      </If>
    </>}>
      {choice => <>
        <DeliveryDetails delivery={choice().delivery} />
        <If when={stale()} else={<>
          <If when={choice().kind === "accept"} else={
            <InputBox testID="jbots-team-feedback" accessibilityLabel={teamText("feedback")} placeholder={teamText("feedback")}
              value={feedback()} onChange={value => feedback.set(value)} />
          }><Text style={muted()}>{teamText("acceptDetail")}</Text></If>
          <Button size="sm" variant="primary" label={teamText(choice().kind)} testID="jbots-team-submit-decision"
            disabled={team?.busy() || (choice().kind === "reject" && !feedback().trim())} onPress={() => { void submit(); }} />
        </>}><Text testID="jbots-team-decision-stale" style={muted()}>{teamText("changed")}</Text></If>
        <Button size="sm" label={tr("common.cancel")} testID="jbots-team-cancel-decision" onPress={() => decision.set(null)} />
      </>}
    </If>
  </View>;
}

function DeliveryDetails(props: { delivery: Delivery }) {
  const evidence = () => props.delivery.evidence;
  return <View style={{ gap: space.xs }}>
    <Text testID="jbots-team-delivery-version" style={{ ...textStyle("label"), color: palette().text }}>
      {`${teamText("version", formatCount(props.delivery.version))} · ${teamText("attempt", formatCount(props.delivery.attempt))}`}
    </Text>
    <Text style={muted()}>{evidence().summary}</Text>
    <If when={props.delivery.review}>{review => <Text style={muted()}>
      {`${teamText(review().passed ? "reviewed" : "returnedLead")} · ${review().note}`}
    </Text>}</If>
    <If when={props.delivery.feedback}>{note => <Text style={muted()}>{`${teamText("returnedUser")} · ${note()}`}</Text>}</If>
    <If when={props.delivery.feedback || props.delivery.review?.passed === false}>
      <Text style={muted()}>{teamText("unconfirmed")}</Text>
    </If>
    <If when={evidence().checks.length > 0}>
      <Text style={muted()}>{teamText("checks")}</Text>
      <Text style={muted()}>{evidence().checks.join("\n")}</Text>
    </If>
    <If when={evidence().sourceDigest}>{digest => <Text style={muted()}>{teamText("sourceDigest", digest())}</Text>}</If>
    <If when={evidence().artifactDigest}>{digest => <Text style={muted()}>{teamText("artifactDigest", digest())}</Text>}</If>
    <If when={evidence().artifacts.length > 0}>
      <Text style={muted()}>{teamText("artifactRefs")}</Text>
      <Text style={muted()}>{evidence().artifacts.join("\n")}</Text>
    </If>
  </View>;
}
