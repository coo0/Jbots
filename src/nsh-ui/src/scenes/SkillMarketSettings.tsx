import { cleanup, signal, Text, View } from "nsh";
import { accountRecords, loadAccountRecords } from "../accountRecordsStore";
import { backendConnection, fleetActive } from "../bridge";
import { fleetDeviceById } from "../fleetStore";
import { localizeHostError, tr } from "../i18n";
import { errorText, invokeSettingsMutation } from "../settingsMutations";
import { deviceContext } from "../state";
import { palette, space, textStyle } from "../theme";
import { Icon } from "../ui/icons";
import { ModalDialog } from "../ui/overlays";
import { Badge, Button, IconButton, InlineBanner, InputBox, SegmentedTabs, ToggleSwitch } from "../ui/primitives";
import { ResourceRow } from "../ui/ResourceList";
import { InsetGroup } from "../ui/studio";
import { LibraryModalField } from "./LibraryChrome";

interface SourceFields {
  name: string;
  provider: string;
  url: string;
  enabled: boolean;
}

interface SourceView extends SourceFields {
  id: string;
  hasToken: boolean;
  tokenRevision?: string;
}

interface MarketSettings {
  sources: SourceView[];
  newSource: SourceFields;
}

interface Draft extends SourceFields {
  key: number;
  id?: string;
  hasToken?: boolean;
  apiToken?: string;
}

type SaveResult =
  | { status: "saved"; settings: MarketSettings }
  | { status: "conflict" }
  | { status: "invalidUrl" | "invalidProvider" | "confirmToken"; index: number };

function providerLabel(provider: string): string {
  return provider === "skills-sh" ? "skills.sh" : provider === "skillhub" ? "SkillHub" : provider;
}

/** The draft and any newly entered credentials live only as long as this dialog. */
export function SkillMarketSettings(props: { onClose: () => void; onSaved: () => void }) {
  const target = deviceContext();
  const connection = backendConnection();
  let active = true;
  cleanup(() => { active = false; });
  const isCurrent = () => active && target === deviceContext() && connection === backendConnection();
  const route = { target, requireFleet: Boolean(target), isCurrent };
  const host = () => fleetDeviceById(target);
  const settings = signal<MarketSettings | null>(null);
  const rows = signal<Draft[]>([]);
  const expanded = signal<number | null>(null);
  const busy = signal(false);
  const error = signal<{ message: string; source?: string } | null>(null);
  const conflict = signal(false);
  let nextKey = 0;

  async function load() {
    if (busy() || !isCurrent()) return;
    if (fleetActive() && !host()?.hostCapabilities.includes("skill_market_settings_v1")) {
      error.set({ message: tr("settings.notice.hostUpdateRequired") });
      return;
    }
    busy.set(true);
    error.set(null);
    try {
      const view = await invokeSettingsMutation<MarketSettings>("get_skill_market_settings", {}, route);
      if (!isCurrent()) return;
      if (!Array.isArray(view?.sources) || !view.newSource) throw new Error(tr("settings.notice.hostUpdateRequired"));
      void loadAccountRecords(target);
      settings.set(view);
      rows.set(view.sources.map(({ tokenRevision, ...source }) => ({ ...source, key: nextKey++ })));
      expanded.set(null);
      conflict.set(false);
    } catch (cause) {
      if (isCurrent()) error.set({ message: localizeHostError(errorText(cause)) });
    } finally {
      if (isCurrent()) busy.set(false);
    }
  }
  void load();

  function update(key: number, changes: Partial<Draft>) {
    error.set(null);
    rows.update(list => list.map(row => row.key === key ? { ...row, ...changes } : row));
  }

  async function save() {
    const original = settings();
    if (!original || busy() || conflict() || !isCurrent()) return;
    busy.set(true);
    error.set(null);
    try {
      const result = await invokeSettingsMutation<SaveResult>("set_skill_market_sources", {
        expected: original.sources,
        sources: rows().map(({ key, hasToken, ...edit }) => edit),
      }, route);
      if (!isCurrent()) return;
      if (result.status === "saved") {
        props.onSaved();
      } else if (result.status === "conflict") {
        conflict.set(true);
      } else {
        const source = rows()[result.index];
        expanded.set(source.key);
        error.set({
          source: source.name.trim() || tr("skills.marketNewSource"),
          message: tr(result.status === "invalidUrl" ? "skills.marketInvalidUrl"
            : result.status === "confirmToken" ? "skills.marketConfirmToken" : "skills.marketInvalidProvider"),
        });
      }
    } catch (cause) {
      if (isCurrent()) error.set({ message: localizeHostError(errorText(cause)) });
    } finally {
      if (isCurrent()) busy.set(false);
    }
  }

  return (
    <ModalDialog open size="md" title={tr("skills.marketSources")} accessibilityLabel="market-sources-dialog"
      subtitle={host()?.name ? tr("library.on", { device: host()!.name }) : undefined}
      closeOnBackdropPress={false} closeOnEscape={!busy()} hideCloseButton={busy() && Boolean(settings())}
      onClose={() => { if (!busy() || !settings()) props.onClose(); }} onSubmit={() => void save()}
      footer={<>
        <If when={conflict()}>
          <InlineBanner tone="warning" message={tr("skills.marketConflict")} style={{ width: "100%" }} />
        </If>
        <If when={error()}>{issue => (
          <InlineBanner tone="danger" title={issue().source} message={issue().message} style={{ width: "100%" }} />
        )}</If>
        <Button label={tr("common.cancel")} size="sm" variant="ghost" accessibilityLabel="market-sources-cancel"
          disabled={busy() && Boolean(settings())} onPress={props.onClose} />
        <If when={settings() && !conflict()} else={
          <Button label={tr(conflict() ? "common.reload" : "common.retry")} variant="secondary" size="sm"
            accessibilityLabel="market-sources-reload" disabled={busy()} onPress={() => void load()} />
        }>
          <Button label={tr(busy() ? "common.saving" : "common.save")} variant="primary" size="sm"
            accessibilityLabel="market-sources-save" disabled={busy()} loading={busy()} onPress={() => void save()} />
        </If>
      </>}
    >
      <View style={{ gap: space.md }}>
        <If when={busy() && !settings()}><Text style={textStyle("body")}>{tr("common.loading")}</Text></If>
        <If when={settings()}>{view => <>
          <If when={rows().length === 0}><Text style={textStyle("body")}>{tr("skills.marketNoSources")}</Text></If>
          <Each of={rows()} key={row => row.key}>{row => (
            <InsetGroup>
              <ResourceRow
                title={row().name.trim() || tr("skills.marketNewSource")}
                testID={`market-source-${row().key}`}
                muted={!row().enabled}
                selected={expanded() === row().key}
                leading={<Icon name={expanded() === row().key ? "chevron-down" : "chevron-right"}
                  size={space.lg} color={palette().textMuted} />}
                metadata={<View style={{ flexDirection: "row" }}><Badge size="xs" label={providerLabel(row().provider)} /></View>}
                notice={<If when={!row().hasToken && !row().apiToken && accountRecords()?.skillMarketsNeedToken?.includes(row().id ?? "")}>
                  <Text style={textStyle("caption")}>{tr("skills.marketNeedsToken")}</Text>
                </If>}
                onOpen={() => { if (!busy()) expanded.update(key => key === row().key ? null : row().key); }}
                actions={<View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                  <ToggleSwitch value={row().enabled} disabled={busy()} accessibilityLabel={`market-source-enabled-${row().key}`}
                    onChange={enabled => update(row().key, { enabled })} />
                  <IconButton icon="trash" size="sm" tooltip={tr("common.remove")} disabled={busy()}
                    accessibilityLabel={`market-source-remove-${row().key}`} onPress={() => {
                      error.set(null);
                      const key = row().key;
                      if (expanded() === key) expanded.set(null);
                      rows.update(list => list.filter(item => item.key !== key));
                    }} />
                </View>}
              />
              <If when={expanded() === row().key}>
                <View style={{ gap: space.md, padding: space.md }}>
                  <InputBox label={tr("common.name")} value={row().name} placeholder={tr("skills.marketNameHint")}
                    readonly={busy()} accessibilityLabel="market-source-name" onChange={name => update(row().key, { name })} />
                  <LibraryModalField label={tr("skills.marketFormat")}>
                    <SegmentedTabs fill disabled={busy()} value={row().provider}
                      options={["skills-sh", "skillhub"].map(value => ({ value, label: providerLabel(value), accessibilityLabel: `market-provider-${value}` }))}
                      onChange={provider => update(row().key, { provider })} />
                  </LibraryModalField>
                  <InputBox label={tr("skills.marketUrl")} hint={tr("skills.marketUrlHint")} value={row().url}
                    placeholder="https://skills.example.com" readonly={busy()} accessibilityLabel="market-source-url"
                    onChange={url => update(row().key, { url })} />
                  <LibraryModalField label={tr("skills.marketToken")} hint={tr("skills.marketTokenHint")} right={
                    <If when={row().hasToken}>
                      <Button size="xs" variant="ghost" disabled={busy()} accessibilityLabel="market-token-clear"
                        label={tr(row().apiToken === "" ? "skills.marketKeepToken" : "skills.marketClearToken")}
                        onPress={() => update(row().key, { apiToken: row().apiToken === "" ? undefined : "" })} />
                    </If>
                  }>
                    <InputBox masked readonly={busy()} value={row().apiToken ?? ""} accessibilityLabel="market-source-token"
                      placeholder={tr(row().hasToken && row().apiToken !== "" ? "skills.marketStoredToken" : "common.optional")}
                      onChange={value => update(row().key, { apiToken: value || undefined })} />
                  </LibraryModalField>
                </View>
              </If>
            </InsetGroup>
          )}</Each>
          <View style={{ alignItems: "flex-start" }}>
            <Button label={tr("skills.marketAddSource")} leadingIcon="plus" variant="secondary" size="sm"
              disabled={busy()} accessibilityLabel="market-source-add"
              onPress={() => rows.update(list => [...list, { ...view().newSource, key: nextKey++ }])} />
          </View>
        </>}</If>
      </View>
    </ModalDialog>
  );
}
