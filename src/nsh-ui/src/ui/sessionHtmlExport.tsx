// The dialog owns only the draft. The session owner applies visibility and
// privacy policy and renders the file. A controller shell chooses where it goes.
import { signal, Text, View, type JSX } from "nsh";
import { invokeCommand, localStreamFileExport, localTextFileExport } from "../bridge";
import { fleetDeviceById } from "../fleetStore";
import { formatBytes, formatCount } from "../format";
import { tr, localizeHostError } from "../i18n";
import { palette, space, textStyle } from "../theme";
import { FloatingNotice, ModalDialog, pushToast } from "./overlays";
import { Button, SegmentedTabs, ToggleSwitch } from "./primitives";
import type { SessionActionTarget } from "./sessionActions";

type Scope = "full" | "answers" | "final";
type Route = { target: string } | undefined;
type Export = { kind: "inline"; html: string; missing: number }
  | { kind: "file"; id: string; size: number; missing: number };
type Chunk = { kind: "chunk"; offset: number; next: number; base64: string };
const current = signal<{ target: SessionActionTarget; route: Route; name: string } | null>(null);
const scope = signal<Scope>("full");
const images = signal(true);
const tools = signal(true);
const details = signal(false);
const thinking = signal(false);
const packaging = signal<"html" | "zip">("html");
const busy = signal(false);
const error = signal("");
const progress = signal("");

export function openHtmlExport(target: SessionActionTarget, route: Route, local: boolean, name: string): void {
  if (busy()) return;
  if (!local && route && !fleetDeviceById(route.target)?.hostCapabilities.includes("session_html_export_v1")) {
    pushToast(tr("shell.html.upgrade"), "error");
    return;
  }
  if (!localTextFileExport()) {
    pushToast(tr("error.unsupported"), "error");
    return;
  }
  scope.set("full");
  images.set(true);
  tools.set(true);
  details.set(false);
  thinking.set(false);
  packaging.set("html");
  error.set("");
  progress.set("");
  current.set({ target, route, name });
}

async function submit(): Promise<void> {
  const selection = current();
  if (!selection || busy()) return;
  const { route, target, name } = selection;
  const zip = packaging() === "zip";
  const fileName = zip ? name.replace(/\.html$/, ".zip") : name;
  const title = tr("shell.session.exportHtml");
  const request = <T,>(operation: object) => invokeCommand<T>("render_session_html", {
    session_id: target.sessionId, workspace_id: target.workspaceId, operation,
  }, route);
  busy.set(true);
  error.set("");
  progress.set(tr("shell.html.preparing"));
  let result: Export | undefined;
  try {
    const full = scope() === "full";
    result = await request<Export>({ action: "start", options: {
      scope: scope(), images: images(), tools: full && tools(), details: full && tools() && details(),
      thinking: full && thinking(), zip, labels: {
        user: tr("shell.html.user"), assistant: tr("sessions.assistantRole"), thinking: tr("chat.thinking"),
        missing: tr("shell.html.missing"), static_only: tr("shell.html.static"), contents: tr("shell.html.contents"),
        turns: tr("shell.html.turns"), tools: tr("settings.execution.toolCalls"),
      },
    } });
    let outcome;
    if (result.kind === "inline" && !zip) {
      outcome = await localTextFileExport()!.run({ fileName, title, text: result.html, mimeType: "text/html;charset=utf-8" });
    } else if (result.kind === "file" && result.id && Number.isSafeInteger(result.size) && result.size > 0) {
      const save = localStreamFileExport();
      if (!save) throw new Error(tr("shell.html.streamUnsupported"));
      const { id, size } = result;
      progress.set(formatBytes(size));
      outcome = await save({ fileName, title, size, mimeType: zip ? "application/zip" : "text/html;charset=utf-8",
        async read(offset) {
          const chunk = await request<Chunk>({ action: "read", id, offset });
          if (chunk.kind !== "chunk" || chunk.offset !== offset || !Number.isSafeInteger(chunk.next)
            || chunk.next <= offset || chunk.next > size) throw new Error(tr("shell.html.incomplete"));
          progress.set(formatBytes(chunk.next) + " / " + formatBytes(size));
          return chunk;
        },
      });
    } else throw new Error(tr("shell.html.incomplete"));
    if (outcome === "cancelled") return;
    current.set(null);
    if (result.missing) pushToast(tr("shell.html.partial", { count: formatCount(result.missing) }), "warning");
    else if (outcome === "started") pushToast(tr("files.downloadStarted", { name: fileName }), "info");
    else pushToast(tr(outcome === "shared" ? "files.shared" : "shell.html.done", { name: fileName }), "success");
  } catch (e) {
    error.set(tr("shell.session.exportFailed", { error: localizeHostError(e instanceof Error ? e.message : String(e)) }));
  } finally {
    if (result?.kind === "file") void request({ action: "release", id: result.id }).catch(() => undefined);
    busy.set(false);
    progress.set("");
  }
}

export function HtmlExportDialog(): JSX.Element {
  const close = () => { if (!busy()) current.set(null); };
  return <ModalDialog open={Boolean(current())} title={tr("shell.session.exportHtml")} size="md"
    accessibilityLabel="session-html-dialog" onClose={close}
    footer={<View style={{ flexDirection: "row", gap: space.sm, alignItems: "center" }}>
      <If when={progress()}>{value => <Text style={textStyle("caption")}>{value()}</Text>}</If>
      <Button label={tr("common.cancel")} disabled={busy()} variant="secondary" size="sm" onPress={close} />
      <Button label={tr("shell.html.submit")} loading={busy()} variant="primary" size="sm"
        accessibilityLabel="session-html-save" onPress={() => void submit()} />
    </View>}>
    <View style={{ gap: space.md }}>
      <View style={{ gap: space.sm }}>
        <Text style={textStyle("label")}>{tr("shell.html.scope")}</Text>
        <SegmentedTabs<Scope> fill wrap disabled={busy()} value={scope()} onChange={value => scope.set(value)}
          options={[
            { value: "full", label: tr("shell.html.full"), accessibilityLabel: "session-html-full" },
            { value: "answers", label: tr("shell.html.answers"), accessibilityLabel: "session-html-answers" },
            { value: "final", label: tr("shell.html.final"), accessibilityLabel: "session-html-final" },
          ]} />
        <Text style={textStyle("caption", { color: palette().textSecondary })}>{tr(scope() === "full"
          ? "shell.html.fullHint" : scope() === "answers" ? "shell.html.answersHint" : "shell.html.finalHint")}</Text>
      </View>
      <ToggleSwitch value={images()} label={tr("shell.html.images")} disabled={busy()} accessibilityLabel="session-html-images" onChange={v => images.set(v)} />
      <If when={scope() === "full"}>{() => <View style={{ gap: space.md }}>
        <ToggleSwitch value={tools()} label={tr("shell.html.tools")} disabled={busy()} accessibilityLabel="session-html-tools" onChange={v => tools.set(v)} />
        <If when={tools()}>{() => <ToggleSwitch value={details()} label={tr("shell.html.details")} disabled={busy()}
          accessibilityLabel="session-html-details" onChange={v => details.set(v)} />}</If>
        <ToggleSwitch value={thinking()} label={tr("shell.html.thinking")} disabled={busy()}
          accessibilityLabel="session-html-thinking" onChange={v => thinking.set(v)} />
      </View>}</If>
      <If when={Boolean(localStreamFileExport())}>{() => <View style={{ gap: space.sm }}>
        <Text style={textStyle("label")}>{tr("shell.html.packaging")}</Text>
        <SegmentedTabs<"html" | "zip"> fill disabled={busy()} value={packaging()} onChange={v => packaging.set(v)}
          options={[
            { value: "html", label: tr("shell.html.single"), accessibilityLabel: "session-html-single" },
            { value: "zip", label: tr("shell.html.zip"), accessibilityLabel: "session-html-zip" },
          ]} />
        <Text style={textStyle("caption", { color: palette().textSecondary })}>
          {tr(packaging() === "zip" ? "shell.html.zipHint" : "shell.html.singleHint")}</Text>
      </View>}</If>
      <If when={error()}>{message => <FloatingNotice tone="danger" message={message()} />}</If>
    </View>
  </ModalDialog>;
}
