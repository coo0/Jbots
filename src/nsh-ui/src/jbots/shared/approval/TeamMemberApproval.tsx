import { Scroll, Text, View, cleanup, signal, windowSize } from "nsh";
import { ANSWERED_HOLD_MS, answerPrompt, promptStatus, type PromptAnswer } from "../../../attentionStore";
import { connectionState, entryDeviceId, fleetActive, hasLocalDesktopConnection, invokeCommand } from "../../../bridge";
import type { FleetPrompt } from "../../../fleetTypes";
import { formatCount } from "../../../format";
import { dropPermission, pendingPermissions } from "../../../permissionStore";
import { palette, radii, space, textStyle } from "../../../theme";
import { ChoiceCheckbox } from "../../../ui/ChoiceIndicator";
import { Icon } from "../../../ui/icons";
import { Button, IconButton, InputBox } from "../../../ui/primitives";
import { memberResources, validSelection, type Candidate } from "./members";
import { approvalText as t } from "./messages";

interface Row extends Candidate { id: number; checked: boolean; editing: boolean }

export function TeamMemberApproval(props: {
  prompt: FleetPrompt;
  testID?: string;
  fromSession: boolean;
  onAnswered?: (answer: PromptAnswer) => void;
  onSettled?: () => void;
}) {
  const resources = memberResources((props.prompt.payload ?? {}) as Record<string, unknown>);
  const initial = Array.from({ length: resources.length / 2 }, (_, id) => ({
    id, name: resources[id * 2], responsibility: resources[id * 2 + 1], checked: true, editing: false,
  }));
  const rows = signal<Row[]>(initial);
  const batch = () => rows().length > 1;
  const selected = () => rows().filter(row => row.checked).map(row => ({
    name: row.name.trim(), responsibility: row.responsibility.trim(),
  }));
  const patch = (id: number, update: Partial<Row>) => rows.update(list => list.map(row => row.id === id ? { ...row, ...update } : row));
  const status = () => promptStatus(props.prompt);
  const busy = () => status()?.phase === "answering" || status()?.phase === "answered";
  const local = () => hasLocalDesktopConnection() && connectionState() === "connected" && props.prompt.answerable &&
    (!props.prompt.answerRoute || props.prompt.answerRoute === "runtime") &&
    (props.prompt.deviceId ? props.prompt.deviceId === entryDeviceId() : !fleetActive());
  const complete = () => !!initial.length && !props.prompt.payloadTruncated;
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => { if (timer) clearTimeout(timer); });

  async function submit(reply: "once" | "reject") {
    const prompt = props.prompt;
    const members = selected();
    if (!local() || busy() || (reply === "once" && (!complete() || !validSelection(members)))) return;
    const answer: PromptAnswer = { kind: "permission", reply };
    // The generic session callback forwards only the reply, losing the reviewed list.
    const ok = await answerPrompt(prompt, answer, async () => {
      if (!local() || (props.fromSession && !pendingPermissions().some(item => item.action === "add_team_member" &&
        item.deviceId === prompt.deviceId && item.sessionId === prompt.sessionId && item.requestId === prompt.promptId &&
        JSON.stringify(item.resources) === JSON.stringify(resources)))) throw new Error(t("incomplete"));
      await invokeCommand("respond_permission", {
        requestId: prompt.promptId, reply, ...(reply === "once" ? { updatedInput: { members } } : {}),
      }, { localDesktopOnly: true });
    });
    if (!ok) return;
    props.onAnswered?.(answer);
    if (props.onSettled) timer = setTimeout(props.onSettled, ANSWERED_HOLD_MS);
    dropPermission(prompt.promptId, prompt.deviceId);
  }

  return <View testID={props.testID ?? `prompt-${props.prompt.promptId}`} style={{ gap: space.sm, padding: space.md,
    borderRadius: radii.lg, borderWidth: 1, borderColor: palette().borderSubtle, backgroundColor: palette().canvas }}>
    <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
      <Icon name="users" size={16} color={palette().accent} />
      <Text style={{ ...textStyle("label"), flex: 1 }}>{t(batch() ? "batch" : "single")}</Text>
      <If when={batch()}><Text style={textStyle("caption")}>{`${t("selected")} ${formatCount(selected().length)}/${formatCount(rows().length)}`}</Text></If>
    </View>
    <If when={local()} else={<Text style={textStyle("body")}>{props.prompt.unanswerableReason || t("local")}</Text>}>
      <If when={complete()} else={<Text style={textStyle("caption", { color: palette().danger })}>{t("incomplete")}</Text>}>
        <Scroll scrollbar style={{ maxHeight: Math.min(320, windowSize().height / 3), minHeight: 0 }}>
          <Each of={rows()} key={row => row.id}>{row => (
            <View style={{ flexDirection: "row", alignItems: "flex-start", gap: space.sm, paddingVertical: space.sm }}>
              <If when={batch()} else={<View style={{ width: 32, height: 32, borderRadius: radii.pill,
                backgroundColor: palette().accentSoft, alignItems: "center", justifyContent: "center" }}>
                <Icon name="user" size={18} color={palette().accent} />
              </View>}>
                <ChoiceCheckbox checked={row().checked} disabled={busy()} accessibilityLabel={row().name || t("name")}
                  testID={`team-check-${row().id}`} onChange={checked => patch(row().id, { checked })} />
              </If>
              <View style={{ flex: 1, minWidth: 0, gap: space.xs }}>
                <If when={row().editing} else={<>
                  <Text style={textStyle("label", { color: row().checked ? palette().text : palette().textMuted })}>{row().name}</Text>
                  <Text style={textStyle("body", { color: palette().textSecondary })}>{row().responsibility}</Text>
                </>}>
                  <InputBox testID={`team-name-${row().id}`} accessibilityLabel={t("name")} placeholder={t("name")} disabled={busy()}
                    value={row().name} onChange={name => patch(row().id, { name })} />
                  <InputBox testID={`team-role-${row().id}`} accessibilityLabel={t("role")} placeholder={t("role")} disabled={busy()}
                    value={row().responsibility} onChange={responsibility => patch(row().id, { responsibility })} />
                </If>
              </View>
              <IconButton icon={row().editing ? "check" : "edit"} size="sm" testID={`team-edit-${row().id}`} disabled={busy()}
                accessibilityLabel={t(row().editing ? "done" : "edit")} tooltip={t(row().editing ? "done" : "edit")}
                onPress={() => patch(row().id, { editing: !row().editing })} />
            </View>
          )}</Each>
          <If when={batch()}>
            <Button testID="team-add-row" label={t("add")} leadingIcon="plus" variant="ghost" disabled={busy()}
              onPress={() => rows.update(list => [...list, { id: list.length, name: "", responsibility: "", checked: true, editing: true }])} />
          </If>
        </Scroll>
        <If when={selected().length > 0 && !validSelection(selected())}>
          <Text style={textStyle("caption", { color: palette().danger })}>{t("invalid")}</Text>
        </If>
      </If>
      <If when={status()?.error || status()?.answeredLabel}>{message => <Text style={textStyle("caption")}>{message()}</Text>}</If>
      <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: space.sm, flexShrink: 0 }}>
        <Button label={t("cancel")} testID="team-cancel" disabled={busy()} onPress={() => { void submit("reject"); }} />
        <Button label={!batch() ? t("confirm") : t(selected().length === 1 ? "one" : "submit", formatCount(selected().length))}
          testID="team-confirm" variant="primary" disabled={busy() || !complete() || !validSelection(selected())}
          loading={status()?.phase === "answering" && status()?.reply === "once"} onPress={() => { void submit("once"); }} />
      </View>
    </If>
  </View>;
}
