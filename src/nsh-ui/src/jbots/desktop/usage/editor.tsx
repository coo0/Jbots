import { batch, cleanup, computed, effect, Scroll, signal, Text, untracked, View, type JSX } from "nsh";
import { backendConnection, localTextFileExport } from "../../../bridge";
import { designTokens } from "../../../generated/designTokens";
import { tr } from "../../../i18n";
import { openSettingsPage } from "../../../settingsNav";
import { activeScene, deviceContext, navigateScene } from "../../../state";
import { palette, space, textStyle } from "../../../theme";
import { copyTextToClipboard, ModalDialog, SelectDropdown } from "../../../ui/overlays";
import { Button, IconButton, InputBox, ToggleSwitch } from "../../../ui/primitives";
import { balanceColor } from "../../shared/usage/format";
import { canEditUsage, getUsage, saveUsage, testUsage, usageEnabled, usageLabel, usageRows } from "../../shared/usage/store";
import type { UsageConfig, UsageEditor, UsageTemplate, UsageTrial } from "../../shared/usage/types";
import { exportUsageTemplate, formatUsageCode, importUsageTemplate, publicUsageTemplate, restoreScript, scriptCode, usageNumber, type ScriptDrafts } from "./editorDraft";
import type { editorMessages } from "./editor.en-US";

type Word = keyof typeof editorMessages extends `jbots.usageEditor.${infer K}` ? K : never;
const msg = (key: Word, params?: Record<string, string | number>) => tr(`jbots.usageEditor.${key}`, params);
type EditorTarget = { sourceId: string; name: string; connection: ReturnType<typeof backendConnection>; device: string };
const target = signal<EditorTarget | null>(null);
let leaveEditor: ((proceed: () => void) => boolean) | undefined;

function currentTarget(entry: EditorTarget): boolean {
  return canEditUsage() && usageEnabled() && entry.connection === backendConnection() && entry.device === deviceContext();
}

export function openUsageEditor(sourceId: string, name: string): void {
  const entry = { sourceId, name, connection: backendConnection(), device: deviceContext() };
  if (!sourceId || target() || !currentTarget(entry)) return;
  if (activeScene() === "settings") target.set(entry);
  else navigateScene("settings", () => {
    if (!target() && currentTarget(entry)) {
      openSettingsPage("models");
      target.set(entry);
    }
  });
}

/** Returns true while the current Settings navigation must be held. */
export function requestUsageEditorLeave(proceed: () => void): boolean {
  return leaveEditor?.(proceed) ?? false;
}

const templateName = (id: string): string => {
  switch (id) {
    case "sub2api": case "newapi": case "general": case "custom": case "official": return msg(id);
    default: return id;
  }
};

function rowState(state?: string): Word {
  switch (state) {
    case undefined: return "off";
    case "stale": return "pending";
    case "ready": case "pending": case "failed": case "auth": case "unsupported": case "expired": return state;
    default: return "unknown";
  }
}

export function ProviderUsageAction(props: { sourceId: string; name: string; host?: string; disabled?: boolean }) {
  const row = computed(() => usageRows().find(entry => entry.sourceId === props.sourceId));
  const primary = () => {
    const entry = row();
    return entry?.state === "ready" && entry.primary != null ? entry.items[entry.primary] : undefined;
  };
  return <If when={usageEnabled() && canEditUsage()}>
    <If when={primary()}>
      {item => <Text style={{ ...textStyle("caption", { color: balanceColor(item()) }), numberOfLines: 1, flexShrink: 1 }}>{usageLabel(item())}</Text>}
    </If>
    <If when={primary() && row()?.severity !== "normal"}>
      <Text style={textStyle("caption", { color: palette().warning })}>{tr("jbots.capsules.low")}</Text>
    </If>
    <IconButton icon="bar-chart" size="sm" iconColor={row() ? palette().accent : palette().textMuted}
      tooltip={`${msg("title")} · ${msg(rowState(row()?.state))}`} accessibilityLabel={msg("openFor", { name: props.name })}
      testID={`provider-usage-${props.sourceId}`} disabled={props.disabled}
      onPress={() => openUsageEditor(props.sourceId, [props.name, props.host !== props.name && props.host].filter(Boolean).join(" · "))} />
  </If>;
}

function noticeColor(word: Word) {
  switch (word) {
    case "tested": return palette().success;
    case "testFailed": case "loadFailed": case "saveFailed": case "exportFailed":
    case "badNumber": case "badImport": return palette().danger;
    default: return palette().textMuted;
  }
}

function Caption(props: { children: JSX.Element }) {
  return <Text style={textStyle("caption", { color: palette().textMuted })}>{props.children}</Text>;
}

function CodePreview(props: { text: string }) {
  return <Text style={{ ...textStyle("mono", { color: palette().text }), userSelect: "text",
    backgroundColor: palette().inputBg, padding: space.sm }}>{props.text}</Text>;
}

function Fold(props: { label: string; children: JSX.Element }) {
  const open = signal(false);
  return <View style={{ gap: space.sm }}>
    <Button size="sm" variant="ghost" label={`${open() ? "▾" : "▸"} ${props.label}`} onPress={() => open.set(!open())} />
    <If when={open()}>{props.children}</If>
  </View>;
}

function UsageGuide(props: { template: UsageTemplate; onExample: () => void }) {
  const details = () => {
    switch (props.template.id) {
      case "sub2api": return msg("sub2apiGuide");
      case "newapi": return msg("newapiGuide");
      case "official": return msg("officialGuide");
      default: return msg("generalGuide");
    }
  };
  return <View style={{ gap: space.sm }}>
    <Caption>{msg("requestGuide")}</Caption>
    <Caption>{details()}</Caption>
    <Caption>{msg("fieldsGuide")}</Caption>
    <Caption>{msg("debugGuide")}</Caption>
    <If when={props.template.code}>
      <Caption>{msg("exampleConfig")}</Caption>
      <CodePreview text={props.template.code} />
      <Button label={msg("useExample")} size="sm" onPress={props.onExample} />
    </If>
    <If when={props.template.sample}>
      <Caption>{msg("exampleResponse")}</Caption>
      <CodePreview text={props.template.sample} />
    </If>
  </View>;
}

export function UsageEditorModal() {
  const loaded = signal<UsageEditor | null>(null);
  const enabled = signal(false);
  const templateId = signal("");
  const scripts = signal<ScriptDrafts>({});
  const timeout = signal("");
  const interval = signal("");
  const display = signal("auto");
  const threshold = signal("");
  const userId = signal("");
  const token = signal("");
  const busy = signal<"load" | "test" | "save" | null>(null);
  const expanded = signal(false);
  const importing = signal(false);
  const importText = signal("");
  const notice = signal<Word | null>(null);
  const trial = signal<UsageTrial | null>(null);
  const confirmLeave = signal(false);
  let afterDiscard: (() => void) | undefined;

  const templates = () => loaded()?.templates ?? [];
  const selected = computed(() => templates().find(item => item.id === templateId()));
  const code = () => scripts()[templateId()]?.code ?? selected()?.code ?? "";
  const showsCredentials = () => templateId() === "newapi";
  const row = computed(() => usageRows().find(entry => entry.sourceId === target()?.sourceId));
  const items = () => trial()?.items ?? row()?.items ?? [];
  const baseline = () => loaded()?.config;
  const dirty = computed(() => {
    const initial = baseline();
    if (!initial) return false;
    return enabled() !== initial.enabled || templateId() !== initial.template || timeout() !== String(initial.timeout)
      || interval() !== String(initial.interval) || display() !== initial.display || threshold() !== String(initial.threshold ?? "")
      || userId() !== (initial.userId ?? "") || token() !== "" || importText() !== ""
      || Object.entries(scripts()).some(([id, draft]) => draft.code !== (id === initial.template
        ? initial.code : templates().find(item => item.id === id)?.code ?? ""));
  });

  let requested: EditorTarget | null = null;
  const close = () => {
    afterDiscard = undefined;
    requested = null;
    // Clear credential inputs, drafts, and response text even if the modal animates out.
    batch(() => {
      target.set(null); loaded.set(null); scripts.set({}); token.set(""); userId.set(""); importText.set("");
      trial.set(null); busy.set(null); notice.set(null); confirmLeave.set(false);
      expanded.set(false); importing.set(false);
    });
  };
  const requestClose = (proceed?: () => void): boolean => {
    if (!target()) return false;
    if (busy() === "save") return true;
    if (!dirty()) { close(); return false; }
    if (proceed || !confirmLeave()) afterDiscard = proceed;
    confirmLeave.set(true);
    return true;
  };
  leaveEditor = requestClose;
  cleanup(() => {
    if (leaveEditor === requestClose) {
      leaveEditor = undefined;
      close();
    }
  });
  effect(() => {
    const entry = target();
    if (!entry) return;
    if (!currentTarget(entry)) { close(); return; }
    if (requested === entry) return;
    requested = entry;
    untracked(() => {
      busy.set("load");
      void getUsage(entry.sourceId).then(result => {
        if (target() !== entry || !currentTarget(entry)) return;
        const config = result.config;
        batch(() => {
          // The credential is write-only. Do not keep a value even if returned by an older backend.
          loaded.set({ templates: result.templates, config: { ...config, accessToken: undefined } });
          enabled.set(config.enabled); templateId.set(config.template);
          scripts.set({ [config.template]: { code: config.code } });
          timeout.set(String(config.timeout)); interval.set(String(config.interval));
          display.set(config.display); threshold.set(String(config.threshold ?? ""));
          userId.set(config.userId ?? "");
          busy.set(null);
        });
      }).catch(() => {
        if (target() !== entry) return;
        notice.set("loadFailed"); busy.set(null);
      });
    });
  });

  const change = (write: () => void) => {
    if (busy()) return;
    batch(() => { write(); trial.set(null); notice.set(null); });
  };
  const writeCode = (value: string) => change(() => scripts.update(all => ({ ...all, [templateId()]: { code: value } })));
  const chooseTemplate = (id: string) => change(() => templateId.set(id));
  const applyExample = (template: UsageTemplate) => change(() => scripts.update(all => ({ ...all,
    [template.id]: { code: template.code, beforeRestore: scriptCode(all, template) },
  })));
  const applyImport = () => {
    const template = importUsageTemplate(templates(), importText());
    if (!template) { importText.set(""); notice.set("badImport"); return; }
    change(() => {
      scripts.update(all => ({ ...all, [template.id]: { code: template.code, beforeRestore: scriptCode(all, template) } }));
      templateId.set(template.id); importing.set(false); importText.set("");
    });
  };
  const copy = async (asPackage: boolean) => {
    const entry = target();
    if (!entry || !currentTarget(entry) || busy()) return;
    const text = asPackage ? exportUsageTemplate(templates(), templateId(), code())
      : publicUsageTemplate(templates(), templateId(), code())?.code;
    if (text === undefined) { notice.set("notPublic"); return; }
    const exporter = asPackage ? localTextFileExport() : undefined;
    if (exporter?.kind === "save") {
      try {
        const status = await exporter.run({ title: msg("export"), fileName: `usage-${templateId()}.json`, text, mimeType: "application/json" });
        if (status === "saved" && target() === entry) notice.set("fileExported");
      } catch {
        if (target() === entry) notice.set("exportFailed");
      }
      return;
    }
    if (await copyTextToClipboard(text) && target() === entry) notice.set(asPackage ? "exported" : "copied");
  };
  const configFor = (): UsageConfig | undefined => {
    const initial = baseline();
    const timeoutNumber = usageNumber(timeout()), intervalNumber = usageNumber(interval());
    const thresholdNumber = threshold().trim() === "" ? null : usageNumber(threshold());
    if (!initial || !Number.isSafeInteger(timeoutNumber) || !Number.isSafeInteger(intervalNumber)
      || timeoutNumber === undefined || timeoutNumber <= 0 || intervalNumber === undefined || thresholdNumber === undefined) return undefined;
    return {
      enabled: enabled(), template: templateId(), code: code(), timeout: timeoutNumber, interval: intervalNumber,
      display: display(), threshold: thresholdNumber,
      ...(showsCredentials() ? { userId: userId().trim(), accessToken: token() || undefined } : {}),
    };
  };
  const run = async (kind: "save" | "test") => {
    const entry = target();
    if (!entry || busy() || !currentTarget(entry)) return;
    const config = configFor();
    if (!config) { notice.set("badNumber"); return; }
    busy.set(kind); notice.set(null); trial.set(null);
    try {
      if (kind === "save") {
        await saveUsage(entry.sourceId, config);
        if (target() === entry) close();
      } else {
        const result = await testUsage(entry.sourceId, config);
        if (target() === entry && currentTarget(entry)) {
          trial.set({ items: result.items, raw: result.raw.slice(0, 16 * 1024) });
          notice.set("tested");
        }
      }
    } catch {
      // Do not render a transport exception: it can contain request URLs or credentials.
      if (target() === entry) notice.set(kind === "save" ? "saveFailed" : "testFailed");
    } finally {
      if (target() === entry) busy.set(null);
    }
  };
  const displayOptions = () => {
    const options = [
      { value: "auto", label: msg("auto") }, { value: "hide", label: msg("hide") },
      ...items().map((item, index) => ({ value: String(index), label: msg("item", { index: index + 1, name: item.planName || usageLabel(item) }) })),
    ];
    if (!options.some(option => option.value === display())) options.push({ value: display(), label: `${msg("unknown")} (${display()})` });
    return options;
  };

  return <ModalDialog open={!!target()} title={msg("title")} subtitle={target()?.name} size={expanded() ? "xl" : "lg"}
    height={designTokens.metrics.dialog.panelBlockSize} accessibilityLabel="jbots-usage-editor" keepsInputOnClose
    closeOnBackdropPress={false} onClose={() => requestClose()}
    footer={<View style={{ flex: 1, gap: space.sm }}>
      <If when={confirmLeave()}>
        <Caption>{msg("discardPrompt")}</Caption>
        <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "flex-end", gap: space.sm }}>
          <Button label={msg("keepEditing")} onPress={() => { confirmLeave.set(false); afterDiscard = undefined; }} />
          <Button label={msg("discard")} onPress={() => { const proceed = afterDiscard; close(); proceed?.(); }} />
        </View>
      </If>
      <If when={!confirmLeave()}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.sm, justifyContent: "space-between" }}>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.sm }}>
            <Button label={msg("test")} loading={busy() === "test"} disabled={!loaded() || !!busy()} onPress={() => void run("test")} />
            <Button label={msg("format")} disabled={!loaded() || !!busy()} onPress={() => {
              const next = formatUsageCode(code());
              if (next !== code()) writeCode(next);
              notice.set(next === code() ? "formatted" : null);
            }} />
          </View>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.sm }}>
            <Button label={tr("common.cancel")} disabled={busy() === "save"} onPress={() => requestClose()} />
            <Button label={tr("common.save")} variant="primary" loading={busy() === "save"} disabled={!loaded() || !!busy()} onPress={() => void run("save")} />
          </View>
        </View>
        <If when={notice()}>{word => <Text style={textStyle("caption", { color: noticeColor(word()) })}>{msg(word())}</Text>}</If>
        <If when={trial()}>
          {result => <Scroll style={{ maxHeight: 160, minHeight: 0 }} scrollbar={true} contentStyle={{ gap: space.xs }}>
            <Caption>{msg(result().items.length ? "trialItems" : "noTrialItems")}</Caption>
            <Each of={result().items} key={(_, index) => index}>
              {item => <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: space.sm }}>
                <If when={item().planName}><Text style={textStyle("body", { color: palette().text })}>{item().planName}</Text></If>
                <Text style={textStyle("label", { color: balanceColor(item()) })}>{usageLabel(item())}</Text>
                <If when={item().remaining != null && item().remaining! < (usageNumber(threshold()) ?? -Infinity)}>
                  <Text style={textStyle("caption", { color: palette().warning })}>{tr("jbots.capsules.low")}</Text>
                </If>
                <If when={item().extra}><Caption>{item().extra}</Caption></If>
              </View>}
            </Each>
            <Fold label={msg("redacted")}>
              <Caption>{msg("redactedHint")}</Caption>
              <CodePreview text={result().raw || msg("emptyResponse")} />
            </Fold>
          </Scroll>}
        </If>
      </If>
    </View>}>
    <If when={busy() === "load"}><Caption>{msg("loading")}</Caption></If>
    <If when={loaded()}>
      <View style={{ gap: space.md }}>
        <View style={{ flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: space.sm }}>
          <Text style={textStyle("label", { color: palette().text })}>{msg("enable")}</Text>
          <ToggleSwitch value={enabled()} disabled={!!busy()} accessibilityLabel={msg("enable")} onChange={value => change(() => enabled.set(value))} />
        </View>
        <Caption>{msg("remoteHint")}</Caption>
        <If when={row()}>{entry => <Caption>{msg(rowState(entry().state))}</Caption>}</If>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
          <Each of={templates()} key={item => item.id}>
            {item => <Button size="sm" variant={item().id === templateId() ? "primary" : "outline"} label={templateName(item().id)}
              disabled={!!busy()} onPress={() => chooseTemplate(item().id)} />}
          </Each>
        </View>
        <Caption>{msg("templateHint")}</Caption>
        <View style={{ flexDirection: "row", gap: space.sm }}>
          <View style={{ flex: 1, minWidth: 0 }}><InputBox label={msg("timeout")} value={timeout()} disabled={!!busy()} onChange={value => change(() => timeout.set(value))} /></View>
          <View style={{ flex: 1, minWidth: 0 }}><InputBox label={msg("interval")} value={interval()} disabled={!!busy()} onChange={value => change(() => interval.set(value))} /></View>
        </View>
        <If when={showsCredentials()}>
          <View style={{ gap: space.sm }}>
            <InputBox label={msg("userId")} value={userId()} disabled={!!busy()} onChange={value => change(() => userId.set(value))} />
            <InputBox label={msg("token")} value={token()} masked disabled={!!busy()}
              placeholder={baseline()?.hasToken ? msg("tokenStored") : undefined} onChange={value => change(() => token.set(value))} />
          </View>
        </If>
        <View style={{ gap: space.sm }}>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
            <Button size="sm" label={msg("import")} disabled={!!busy()} onPress={() => { importing.set(!importing()); importText.set(""); }} />
            <Button size="sm" label={msg("export")} disabled={!!busy()} onPress={() => void copy(true)} />
            <Button size="sm" label={msg("copy")} disabled={!!busy()} onPress={() => void copy(false)} />
            <Button size="sm" label={msg(scripts()[templateId()]?.beforeRestore !== undefined ? "undoRestore" : "restore")}
              disabled={!!busy() || !selected()} onPress={() => {
                const template = selected(); if (template) change(() => scripts.update(all => restoreScript(all, template)));
              }} />
          </View>
          <If when={importing()}>
            <InputBox label={msg("pasteTemplate")} value={importText()} multiline minHeight={space.x6l} monospace disabled={!!busy()} onChange={value => importText.set(value.slice(0, 64 * 1024 + 1))} />
            <Button size="sm" label={msg("applyImport")} disabled={!!busy() || !importText().trim()} onPress={applyImport} />
          </If>
          <InputBox label={msg("code")} accessibilityLabel="jbots-usage-code" value={code()} multiline monospace minHeight={expanded() ? space.x6l * 4 : space.x6l * 2}
            disabled={!!busy()} onChange={writeCode} />
          <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: space.sm }}>
            <Caption>{msg("placeholders")}</Caption>
            <Button variant="ghost" size="sm" label={msg(expanded() ? "collapse" : "expand")} onPress={() => expanded.set(!expanded())} />
          </View>
        </View>
        <Fold label={msg("guide")}>
          <If when={selected()}>{template => <UsageGuide template={template()} onExample={() => applyExample(template())} />}</If>
        </Fold>
        <Fold label={msg("advanced")}>
          <Caption>{msg("display")}</Caption>
          <SelectDropdown accessibilityLabel={msg("display")} options={displayOptions()} value={display()} disabled={!!busy()} onChange={value => change(() => display.set(value))} />
          <InputBox label={msg("threshold")} value={threshold()} disabled={!!busy()} onChange={value => change(() => threshold.set(value))} />
          <Caption>{msg("thresholdHint")}</Caption>
        </Fold>
      </View>
    </If>
  </ModalDialog>;
}
