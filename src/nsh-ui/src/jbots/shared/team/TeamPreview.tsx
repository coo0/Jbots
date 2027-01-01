import { Text, View, cleanup, computed, signal } from "nsh";
import { DiffView, TextView } from "nsh/base";
import { formatCount } from "../../../format";
import { fontMono, palette, space, textStyle } from "../../../theme";
import { createDiffViewStyles, createMarkdownStyles, STATIC_MARKDOWN_OPTIONS } from "../../../ui/markdown";
import { ModalDialog, pushToast } from "../../../ui/overlays";
import { Button } from "../../../ui/primitives";
import { teamText } from "./messages";
import { TeamContext } from "./store";

export function TeamPreview(props: { ids: string[]; close: () => void }) {
  const team = TeamContext();
  const scope = team?.target();
  const model = () => team?.lead()?.team;
  const original = model();
  const ids = props.ids;
  const docs = ids.length === 0;
  const stale = () => !original || team?.target() !== scope || original.id !== model()?.id ||
    original.lead.epoch !== model()?.lead.epoch || (!docs && original.revision !== model()?.revision);
  const candidateDigest = signal("");
  const versions = Object.fromEntries(ids.map(id => [id, original?.tasks?.[id]?.deliveries.at(-1)?.version ?? 0]));
  const canConfirm = () => ids.length > 1 && !stale() && Boolean(candidateDigest()) && ids.every(id => {
    const task = model()?.tasks?.[id];
    return task?.state === "awaiting_user" && versions[id] > 0 && task.deliveries.at(-1)?.version === versions[id];
  });
  const pending = signal(false);
  const text = signal("");
  const error = signal("");
  const raw = signal(false);
  let disposed = false;
  cleanup(() => { disposed = true; });
  async function load(initialize = false) {
    if (!team || pending() || stale()) return;
    candidateDigest.set("");
    pending.set(true);
    error.set("");
    try {
      const value = await team.preview(!docs ? { inspect: { taskIds: ids } } : initialize ? { initializeDocuments: true } : { documents: true });
      if (disposed) return;
      text.set(value.text);
      if (!docs && value.text.trim() && typeof value.candidateDigest === "string" && /^[0-9a-f]{64}$/.test(value.candidateDigest)) {
        candidateDigest.set(value.candidateDigest);
      }
    } catch (e) {
      if (!disposed) error.set(e instanceof Error ? e.message : teamText("failed"));
    } finally {
      if (!disposed) pending.set(false);
    }
  }
  async function confirm() {
    if (!team || !original || pending() || team.busy() || !canConfirm()) return;
    const saved = await team.mutate({ type: "accept_candidate", versions, candidateDigest: candidateDigest() },
      { teamId: original.id, revision: original.revision });
    if (disposed) return;
    candidateDigest.set("");
    if (saved) {
      pushToast(teamText("candidateSaved"), "success");
      props.close();
    }
  }
  void load();
  // The first line contains the sealed baseline and candidate digest, not a Git hunk.
  const patch = computed(() => text().slice(text().indexOf("\n") + 1));
  return <ModalDialog open title={teamText(docs ? "documents" : "inspect")} size="lg" height={580} onClose={props.close}
    footer={canConfirm() ? (
      <View style={{ gap: space.xs }}>
        <Text style={textStyle("caption", { color: palette().textSecondary })}>{teamText("candidateHint")}</Text>
        <Button variant="primary" label={teamText("confirmCandidate")} testID="jbots-team-confirm-candidate"
          disabled={pending() || team?.busy()} onPress={() => { void confirm(); }} />
      </View>
    ) : undefined}
    headerActions={<Button size="sm" testID="jbots-team-reload" label={teamText("reload")} disabled={pending() || stale() || team?.busy()}
      loading={pending()} onPress={() => { void load(); }} />}>
    <View testID="jbots-team-preview" style={{ gap: space.sm }}>
      <If when={stale()} else={<>
        <If when={docs} else={<>
          <Text style={textStyle("caption", { color: palette().textSecondary })}>{teamText("inspectHint")}</Text>
          <Each of={ids} key={id => id}>{id => {
            const task = () => model()?.tasks?.[id()];
            const delivery = () => task()?.deliveries.at(-1);
            return <View style={{ gap: space.xs }}>
              <Text style={textStyle("label")}>{[model()?.members[task()?.spec.memberId ?? ""]?.name, task()?.spec.objective,
                teamText("version", formatCount(delivery()?.version ?? 0))].filter(Boolean).join(" · ")}</Text>
              <Text style={textStyle("caption")}>{delivery()?.evidence.summary}</Text>
              <Text style={textStyle("caption")}>{`${teamText("checks")} · ${delivery()?.evidence.checks.join("\n") || teamText("unchecked")}`}</Text>
            </View>;
          }}</Each>
        </>}>
          <Text style={textStyle("caption", { color: palette().textSecondary })}>{teamText("docHint")}</Text>
          <Button label={teamText("initialize")} testID="jbots-team-initialize" disabled={pending() || team?.busy()}
            onPress={() => { void load(true); }} />
        </If>
        <If when={error()}>{message => <Text testID="jbots-team-preview-error" style={textStyle("caption", { color: palette().danger })}>{message()}</Text>}</If>
        <If when={!pending() && !error()}>
          <If when={docs} else={<>
            <Button size="sm" testID="jbots-team-raw" label={teamText(raw() ? "inspect" : "raw")} onPress={() => raw.update(value => !value)} />
            <If when={raw() || !patch().startsWith("diff --git ")} else={<>
              <Text style={textStyle("caption")}>{text().slice(0, text().indexOf("\n"))}</Text>
              <DiffView patch={patch()} language="text" layout="unified" lineNumbers indicators="bars"
                fontFamily={fontMono()} styles={createDiffViewStyles()} style={{ minWidth: 0, height: 340 }} />
            </>}><Text style={{ ...textStyle("caption"), fontFamily: fontMono() }}>{text()}</Text></If>
          </>}>
            <TextView markdown={text() || teamText("emptyDocs")} selectable links="report" options={STATIC_MARKDOWN_OPTIONS}
              styles={createMarkdownStyles({ compact: true, baseFontSize: 13 })} />
          </If>
        </If>
      </>}><Text testID="jbots-team-preview-stale" style={textStyle("caption")}>{teamText("changed")}</Text></If>
    </View>
  </ModalDialog>;
}
