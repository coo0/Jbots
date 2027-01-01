import { Scroll, Text, View, computed, signal } from "nsh";
import { formatCount } from "../../../format";
import { tr } from "../../../i18n";
import { designTokens } from "../../../generated/designTokens";
import { palette, radii, resolvedScheme, space, textStyle } from "../../../theme";
import { secondarySessionId, secondarySessionDevice, secondaryWorkspaceId, splitPaneOpen } from "../../../state";
import { Icon } from "../../../ui/icons";
import { ModalDialog, pushToast } from "../../../ui/overlays";
import { AgentAvatar, StatusDot, Button, IconButton, InputBox, focusRingStyle } from "../../../ui/primitives";
import { teamText } from "./messages";
import { TeamContext, type MemberDisplay, type TeamFence, type TeamMember } from "./store";
import { TeamPreview } from "./TeamPreview";
import { TeamTasks } from "./TeamTasks";

export function teamModeColor(): string {
  return designTokens[resolvedScheme()].skinPaintDefaults["color.identity.project.purple"];
}

export function teamMenuLabel(count: number | undefined): string {
  return count && count > 0 ? `${teamText("members")} · ${teamText("pending", formatCount(count))}` : teamText("members");
}

function TeamRow(props: { row: MemberDisplay; opening: boolean; open: () => void; edit: () => void }) {
  const team = TeamContext();
  const member = () => props.row.member;
  const selected = () => splitPaneOpen() && secondarySessionId() === member().binding.sessionId &&
    secondarySessionDevice() === team?.target()?.deviceId && secondaryWorkspaceId() === team?.target()?.workspaceId;
  const state = () => props.row.state;
  const mark = () => member().provisioningError || state() === "blocked" ? "danger" : state() === "awaiting_user" ? "warning" :
    state() === "working" ? "success" : state() === "technical_review" ? "accent" : "muted";
  const detail = () => !member().ready ? teamText(member().provisioningError ? "failed" : "preparing") :
    teamText(state() === "queued" ? "state.queued" : state() === "blocked" ? "state.blocked" : state() === "technical_review" ? "state.technical_review" :
      state() === "awaiting_user" ? "awaitingUser" : state() === "working" ? "working" : "idle");
  return <View style={{ flexDirection: "row", alignItems: "center", borderRadius: radii.sm,
    backgroundColor: selected() ? palette().accentSoft : undefined }} hoverStyle={{ backgroundColor: palette().surfaceSubtle }}>
    <View testID={`jbots-team-member-${member().id}`} role="button" disabled={props.opening || !member().ready || member().retired}
      onPress={props.open} accessibilityLabel={member().name} accessibilityDescription={member().provisioningError || detail()}
      focusVisibleStyle={focusRingStyle()} style={{ flex: 1, minWidth: 0, minHeight: 42, paddingLeft: space.xs,
        gap: space.xs, flexDirection: "row", alignItems: "center", borderRadius: radii.sm }}>
      <AgentAvatar label={member().id} size={26} />
      <Text style={{ ...textStyle("label"), flex: 1, minWidth: 0, numberOfLines: 1, textOverflow: "ellipsis", color: palette().text }}>
        {member().name}
      </Text>
      <StatusDot kind={mark()} size={6} pulse={state() === "working"} accessibilityLabel={detail()} />
      <Text style={{ ...textStyle("micro"), color: palette().textSecondary }}>{detail()}</Text>
    </View>
    <IconButton icon="edit" size="xs" testID={`jbots-team-edit-${member().id}`} disabled={team?.busy()}
      accessibilityLabel={teamText("edit")} tooltip={teamText("edit")} onPress={props.edit} />
  </View>;
}

export function TeamMenu(props: { maxHeight: number; close: () => void; openMember: (id: string) => Promise<boolean> }) {
  const team = TeamContext();
  const editor = signal<{ member?: TeamMember; fence: TeamFence } | null>(null);
  const removing = signal(false);
  const preview = signal<string[] | null>(null);
  const viewingTasks = signal(false);
  const name = signal("");
  const responsibility = signal("");
  const opening = signal(false);
  const rows = computed<readonly MemberDisplay[]>(() => {
    const lead = team?.lead();
    return lead?.memberRows ?? Object.values(lead?.team?.members ?? {}).filter(member => !member.retired).map(member => ({ member }));
  });
  const edit = (member?: TeamMember) => {
    const current = team?.lead()?.team;
    if (!current) return;
    name.set(member?.name ?? "");
    responsibility.set(member?.responsibility ?? "");
    removing.set(false);
    editor.set({ member, fence: { teamId: current.id, revision: current.revision } });
  };
  const submit = async () => {
    const draft = editor();
    if (!draft) return;
    const fields = { name: name().trim(), responsibility: responsibility().trim() };
    if (!removing() && (!fields.name || !fields.responsibility)) return;
    const memberId = draft.member?.id;
    const saved = await team?.mutate(!memberId ? { type: "add_member", ...fields } : removing()
      ? { type: "remove_member", memberId } : { type: "edit_member", memberId, ...fields }, draft.fence);
    if (saved && editor() === draft) editor.set(null);
  };
  const open = async (id: string) => {
    if (opening()) return;
    opening.set(true);
    try { if (await props.openMember(id)) props.close(); }
    finally { opening.set(false); }
  };
  return <View testID="jbots-team-menu" style={{ maxHeight: props.maxHeight, minHeight: 0, gap: space.xs, padding: space.xs }}>
    <View style={{ flexDirection: "row", flexShrink: 0, alignItems: "center", gap: space.xs }}>
      <If when={viewingTasks()}>
        <IconButton icon="arrow-left" testID="jbots-team-back-to-roster" accessibilityLabel={teamText("members")}
          tooltip={teamText("members")} onPress={() => viewingTasks.set(false)} />
      </If>
      <Text style={{ ...textStyle("label"), flex: 1, color: palette().text }}>
        {viewingTasks() ? teamText("tasks") : editor() ? teamText(editor()?.member ? "edit" : "add") : `${teamText("members")} · ${formatCount(rows().length)}`}
      </Text>
      <If when={!viewingTasks()}>
        <IconButton icon="file-text" size="sm" testID="jbots-team-documents" accessibilityLabel={teamText("documents")}
          tooltip={teamText("documents")} disabled={team?.busy()} onPress={() => preview.set([])} />
      </If>
      <If when={!viewingTasks() && !editor() && team?.lead()?.canAddMember !== false}>
        <IconButton icon="plus" size="sm" testID="jbots-team-add" accessibilityLabel={teamText("add")} tooltip={teamText("add")}
          disabled={team?.busy()} onPress={() => edit()} />
      </If>
      <IconButton icon="close" size="sm" accessibilityLabel={tr("common.close")} tooltip={tr("common.close")} onPress={props.close} />
    </View>
    <If when={preview()}>{ids => <TeamPreview ids={ids()} close={() => preview.set(null)} />}</If>
    <Scroll testID="jbots-team-menu-scroll" style={{ flexShrink: 1, minHeight: 0 }} scrollbar>
      <If when={viewingTasks()} else={<If when={editor()} else={
        <Each of={rows()} key={row => row.member.id}>{row => (
          <TeamRow row={row()} opening={opening()} edit={() => edit(row().member)} open={() => { void open(row().member.id); }} />
        )}</Each>
      }>
        <View style={{ gap: space.xs }}>
          <If when={removing()} else={<>
            <InputBox testID="jbots-team-member-name" accessibilityLabel={teamText("memberName")} placeholder={teamText("memberName")}
              value={name()} onChange={value => name.set(value)} />
            <InputBox testID="jbots-team-member-responsibility" accessibilityLabel={teamText("responsibility")} placeholder={teamText("responsibility")}
              value={responsibility()} onChange={value => responsibility.set(value)} />
          </>}>
            <Text style={textStyle("label", { color: palette().danger })}>{teamText("confirmRemove", editor()?.member?.name)}</Text>
          </If>
          <View style={{ flexDirection: "row", gap: space.xs, alignItems: "center" }}>
            <If when={editor()?.member && !removing()}>
              <IconButton icon="trash" size="sm" testID="jbots-team-remove" disabled={team?.busy()} accessibilityLabel={teamText("remove")}
                tooltip={teamText("remove")} onPress={() => removing.set(true)} />
            </If>
            <View style={{ flex: 1 }} />
            <Button size="sm" label={tr("common.cancel")} testID="jbots-team-cancel-edit" disabled={team?.busy()}
              onPress={() => removing() ? removing.set(false) : editor.set(null)} />
            <Button size="sm" label={removing() ? teamText("remove") : editor()?.member ? tr("common.save") : teamText("add")}
              tone={removing() ? "danger" : "neutral"} testID="jbots-team-submit-member"
              disabled={(!removing() && (!name().trim() || !responsibility().trim())) || team?.busy()} onPress={() => void submit()} />
          </View>
        </View>
      </If>}>
        <TeamTasks inspect={ids => preview.set(ids)} openMember={open} opening={opening()} />
      </If>
    </Scroll>
    <If when={!viewingTasks() && !editor()}>
      <View role="button" testID="jbots-team-show-tasks" accessibilityLabel={teamText("tasks")} focusVisibleStyle={focusRingStyle()}
        hoverStyle={{ backgroundColor: palette().surfaceSubtle }} onPress={() => { viewingTasks.set(true); void team?.refresh(); }}
        style={{ flexDirection: "row", alignItems: "center", gap: space.xs, paddingHorizontal: space.xs, minHeight: 36,
          borderTopWidth: 1, borderColor: palette().borderSubtle }}>
        <Icon name="list" size={15} color={palette().textSecondary} />
        <Text style={{ ...textStyle("label"), flex: 1 }}>{teamText("tasks")}</Text>
        <If when={team?.lead()?.taskCount !== undefined}>
          <Text style={textStyle("caption", { color: palette().textMuted })}>
            {`${formatCount(team?.lead()?.completedTaskCount ?? 0)}/${formatCount(team?.lead()?.taskCount ?? 0)}`}
          </Text>
        </If>
        <Icon name="chevron-right" size={14} color={palette().textMuted} />
      </View>
    </If>
  </View>;
}

export function TeamRosterDialog(props: { navigate: (id: string, device: string, workspace: string) => void }) {
  const team = TeamContext();
  const openMember = useTeamNavigation(props.navigate);
  const close = () => team?.rosterOpen.set(false);
  return <ModalDialog open={Boolean(team?.rosterOpen())} title={teamText("members")} onClose={close}>
    <TeamMenu maxHeight={360} close={close} openMember={openMember} />
  </ModalDialog>;
}

export function TeamReturn(props: { navigate: (id: string, device: string, workspace: string) => void }) {
  const team = TeamContext();
  return <If when={team?.memberLead()}>
    <View style={{ alignItems: "flex-start", paddingHorizontal: space.md }}>
      <Button size="sm" leadingIcon="arrow-left" label={teamText("backToLead")} testID="jbots-team-back-to-lead" onPress={async () => {
        const scope = team?.target();
        if (!team || !scope) return;
        if (!await team.refreshWorkspace() || team.target() !== scope) return;
        const sessionId = team.memberLead();
        if (sessionId) {
          props.navigate(sessionId, scope.deviceId, scope.workspaceId);
        }
      }} />
    </View>
  </If>;
}

export function useTeamNavigation(navigate: (id: string, device: string, workspace: string) => void) {
  const team = TeamContext();
  const openMember = async (id: string) => {
    const scope = team?.target();
    if (!team || !scope || !team.lead()) return false;
    const originalTeam = team.lead()?.team?.id;
    const view = await team.refresh();
    if (team.target() !== scope) return false;
    const lead = team.lead();
    const member = view?.team?.members[id];
    if (!view || lead !== view || view.team?.id !== originalTeam || !member?.ready || member.retired || !member.binding.sessionId) {
      pushToast(teamText("openFailed"), "error");
      return false;
    }
    navigate(member.binding.sessionId, scope.deviceId, scope.workspaceId);
    return true;
  };
  return openMember;
}
