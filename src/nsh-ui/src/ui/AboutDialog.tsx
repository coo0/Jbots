import { openUrl, signal, Text, View } from "nsh";
import { controllerAppVersion, hasLocalDesktopConnection, invokeCommand, jbotsDesktopUpdater, mobileJbotsUpdates, shellAppVersion } from "../bridge";
import { productLink } from "../productLinks";
import { formatCount, formatPercent, formatTimestamp } from "../format";
import {
  checkJbotsUpdate, hasJbotsAutoCheck, jbotsAutoCheck, jbotsAutoCheckBusy, jbotsAutoCheckError,
  canCancelJbotsDesktopDownload, canPrepareJbotsUpdate, cancelJbotsDesktopDownload, jbotsAwaitingInstall, jbotsDesktopActionError, jbotsDesktopCancelling,
  jbotsDesktopCheckError, jbotsDesktopProgress, jbotsDesktopRebootRequired, jbotsDesktopUpdateError, jbotsManualUpdateUrl, jbotsUpdateAction, jbotsUpdateChecking,
  jbotsUpdateReport, prepareJbotsUpdate, setJbotsAutoCheck,
} from "../jbots/shared/product/localUpdates";
import { localizeHostError, tr } from "../i18n";
import { compactLayout, controlHeight, palette, radii, space, textStyle, uiFontWeight } from "../theme";
import { Spinner } from "./motion";
import { ModalDialog, pushToast } from "./overlays";
import { Button, IconButton, SkeletonBlock, StatusDot, ToggleSwitch } from "./primitives";
import { controllerPort } from "../controller/controllerPort";
import { desktopArtwork } from "../productArtwork";
import { OpenBitFunLogoMark } from "./studio";
import { SidebarCapsule } from "./UpdateCapsule";

export const GITHUB_REPOSITORY_URL = "https://github.com/GCWing/OpenBitFun";
const RELEASE_NOTES_URL = `${GITHUB_REPOSITORY_URL}/releases`;
const LICENSES_URL = `${GITHUB_REPOSITORY_URL}/blob/main/LICENSE`;

// The desktop artwork column follows the 192 pt composition of the 1.x About dialog.
const ARTWORK_COLUMN_WIDTH = 192;
const MARK_SIZE = 160;

export type AboutUpdatePhase =
  | "idle"
  | "checking"
  | "available"
  | "connecting"
  | "downloading"
  | "retrying"
  | "verifying"
  | "ready"
  | "installing";

export interface AboutUpdateState {
  phase: AboutUpdatePhase;
  version: string;
  fraction: number | null;
  downloadLabel?: string;
  activityLabel?: string;
  retryAction?: boolean;
  checkFailed?: boolean;
  upToDate?: boolean;
  error?: string;
  onCheck: () => void;
  onDownload: () => void;
  onCancelDownload?: () => void;
  cancellingDownload?: boolean;
  onInstall: () => void;
}

interface AboutDialogProps {
  update?: AboutUpdateState;
}

interface AboutFacts {
  version: string;
  platform: string;
}

export const aboutOpen = signal(false);
const aboutFacts = signal<AboutFacts | null>(null);
const aboutLoading = signal(false);
const aboutError = signal("");

function formatAboutError(raw: string): string {
  const lower = raw.toLowerCase();
  if (
    lower.includes("development host has no fixture") ||
    lower.includes("not implemented") ||
    lower.includes("unknown command")
  ) {
    return tr("error.unsupported");
  }
  return tr("shell.about.readFailed", { error: localizeHostError(raw) });
}

function formatPlatformName(raw?: string): string {
  if (!raw) return "";
  const lower = raw.toLowerCase();
  if (lower === "macos" || lower === "darwin") return "macOS";
  if (lower === "windows" || lower === "win32") return "Windows";
  if (lower === "linux") return "Linux";
  return raw;
}

async function loadAboutFacts(): Promise<void> {
  aboutError.set("");
  aboutLoading.set(true);
  try {
    if (mobileJbotsUpdates()) {
      aboutFacts.set({ version: (await shellAppVersion()) ?? "", platform: "Android" });
      return;
    }
    const local = jbotsDesktopUpdater() ? { localDesktopOnly: true } : undefined;
    const [nativeVersion, system] = await Promise.all([
      local ? shellAppVersion() : controllerAppVersion(),
      invokeCommand<{ platform?: string; arch?: string }>(
        "get_system_info",
        {},
        local,
      ).catch(() => null),
    ]);
    const version = nativeVersion ?? (await invokeCommand<string>("get_app_version", {}, local));
    aboutFacts.set({
      version: typeof version === "string" ? version : "",
      platform: [formatPlatformName(system?.platform), system?.arch].filter(Boolean).join(" · "),
    });
  } catch (error) {
    aboutFacts.set(null);
    aboutError.set(error instanceof Error ? error.message : String(error));
  } finally {
    aboutLoading.set(false);
  }
}

export function openAboutDialog(): void {
  aboutOpen.set(true);
  void loadAboutFacts();
}

function openLink(url: string): void {
  void openUrl(url).catch(() => pushToast(tr("shell.about.openFailed"), "error"));
}

const UPDATE_DOT_SIZE = 6;

function AboutUpdatePanel(props: AboutDialogProps & { embedded?: boolean; errorTestID?: string }) {
  const state = () => props.update;
  const phase = () => state()?.phase ?? "idle";
  const version = () => state()?.version ?? "";
  const error = () => state()?.error ?? "";
  const showPanel = () => Boolean(state()) && (phase() !== "idle" && phase() !== "checking" || Boolean(error()));
  const percentText = () => {
    if (phase() === "verifying") return "100%";
    return formatPercent(state()?.fraction ?? null);
  };
  const progressRatio = () => {
    if (phase() === "verifying") return 1;
    const value = state()?.fraction;
    if (value === null || value === undefined || !Number.isFinite(value)) return null;
    return Math.max(0, Math.min(1, value));
  };
  const progressLabel = () => {
    if (phase() === "verifying") return tr("about.updateVerifying", { version: version() });
    return tr("about.updateDownloading", { version: version() });
  };

  return (
    <If when={showPanel()}>
      <View
        testID="about-update-panel"
        style={{
          marginTop: props.embedded ? 0 : space.lg,
          paddingTop: props.embedded ? 0 : space.lg,
          borderTopWidth: props.embedded ? 0 : 1,
          borderColor: palette().borderSubtle,
          gap: space.sm,
        }}
      >
        <If when={phase() === "available"}>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: space.md }}>
            <View style={{ flex: 1, minWidth: 0, gap: space.hair }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                <StatusDot kind="accent" size={UPDATE_DOT_SIZE} />
                <Text style={{ ...textStyle("label"), fontWeight: uiFontWeight("600"), flexShrink: 1, numberOfLines: 1, textOverflow: "ellipsis" }}>
                  {tr("about.updateAvailable")}
                </Text>
              </View>
              <Text
                style={{
                  ...textStyle("caption", { color: palette().textSecondary, tabular: true }),
                  paddingLeft: UPDATE_DOT_SIZE + space.sm,
                  userSelect: "text",
                }}
              >
                {version()}
              </Text>
            </View>
            <Button
              testID="about-update-action"
              label={state()?.downloadLabel ?? tr("about.updateDownloadAction")}
              accessibilityLabel={state()?.downloadLabel ?? tr("shell.updates.download", { version: version() })}
              leadingIcon="download"
              variant="primary"
              size="sm"
              style={{ paddingHorizontal: space.md, flexShrink: 0 }}
              onPress={() => state()?.onDownload()}
            />
          </View>
        </If>

        <If when={props.embedded && Boolean(state()?.activityLabel)}>
          <View style={{ alignItems: "flex-start" }}>
            <JbotsUpdateCapsule update={state()} testID="about-update-progress" />
          </View>
        </If>

        <If when={!props.embedded && (phase() === "downloading" || phase() === "verifying")}>
          <View
            role="progressbar"
            testID="about-update-progress"
            accessibilityLabel={percentText() ? `${progressLabel()} ${percentText()}` : progressLabel()}
            accessibilityValue={{ text: percentText() || progressLabel() }}
            style={{ gap: space.sm }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: space.sm }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm, flex: 1, minWidth: 0 }}>
                <Spinner size={12} color={palette().accent} />
                <Text style={{ ...textStyle("caption", { color: palette().text, tabular: true }), flexShrink: 1, numberOfLines: 1, textOverflow: "ellipsis" }}>
                  {progressLabel()}
                </Text>
              </View>
              <If when={percentText()}>
                {percent => (
                  <Text style={{ ...textStyle("caption", { color: palette().textSecondary, tabular: true }), fontWeight: uiFontWeight("500"), flexShrink: 0 }}>
                    {percent()}
                  </Text>
                )}
              </If>
            </View>
            <View
              style={{
                width: "100%",
                height: 4,
                borderRadius: radii.pill,
                backgroundColor: palette().segmentedTrackBg,
                overflow: "hidden",
              }}
            >
              <View
                style={{
                  width: progressRatio() === null ? "24%" : `${Math.round((progressRatio() ?? 0) * 100)}%`,
                  height: "100%",
                  borderRadius: radii.pill,
                  backgroundColor: palette().accent,
                  opacity: progressRatio() === null ? 0.45 : 1,
                }}
              />
            </View>
          </View>
        </If>

        <If when={(props.embedded || phase() === "downloading") && Boolean(state()?.onCancelDownload)}>
          <Button testID="about-update-cancel" label={tr("common.cancel")} variant="secondary" size="sm"
            style={{ alignSelf: "flex-end" }} disabled={state()?.cancellingDownload}
            onPress={() => state()?.onCancelDownload?.()} />
        </If>

        <If when={phase() === "ready"}>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: space.md }}>
            <View style={{ flex: 1, minWidth: 0, gap: space.hair }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                <StatusDot kind="success" size={UPDATE_DOT_SIZE} />
                <Text style={{ ...textStyle("label"), fontWeight: uiFontWeight("600"), flexShrink: 1, numberOfLines: 1, textOverflow: "ellipsis" }}>
                  {tr("about.updateReady")}
                </Text>
              </View>
              <Text
                style={{
                  ...textStyle("caption", { color: palette().textSecondary, tabular: true }),
                  paddingLeft: UPDATE_DOT_SIZE + space.sm,
                  userSelect: "text",
                }}
              >
                {version()}
              </Text>
            </View>
            <Button
              testID="about-update-action"
              label={state()?.retryAction ? tr("common.retry") : tr("about.updateRestartAction")}
              accessibilityLabel={state()?.retryAction ? tr("common.retry") : tr("shell.updates.install", { version: version() })}
              leadingIcon="refresh"
              variant="primary"
              size="sm"
              style={{ paddingHorizontal: space.md, flexShrink: 0 }}
              onPress={() => state()?.onInstall()}
            />
          </View>
        </If>

        <If when={!props.embedded && phase() === "installing"}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm, minHeight: controlHeight.sm }}>
            <Spinner size={12} color={palette().accent} />
            <Text style={{ ...textStyle("caption", { color: palette().text, tabular: true }), flexShrink: 1 }}>
              {tr("about.updateInstalling", { version: version() })}
            </Text>
          </View>
        </If>

        <If when={error()}>
          {message => (
            <Text testID={props.errorTestID ?? "about-update-error"} style={{ ...textStyle("caption", { color: palette().danger }), numberOfLines: 2 }}>
              {message()}
            </Text>
          )}
        </If>
      </View>
    </If>
  );
}

function jbotsUpdateStatusLabel(): string {
  if (jbotsUpdateAction() === "download") return tr("about.jbotsUpdate.downloading");
  if (jbotsUpdateAction() === "install") return tr("shell.updates.installing");
  if (jbotsUpdateChecking()) return tr("about.updateChecking");
  switch (jbotsUpdateReport()?.status) {
    case "disabled": return tr("about.jbotsUpdate.disabled");
    case "current": return tr("about.updateUpToDate");
    case "manual": return canPrepareJbotsUpdate() ? tr("about.updateAvailable") : tr("about.jbotsUpdate.manual");
    case "ready": return tr("about.updateReady");
    case "permission": return tr("about.jbotsUpdate.permission");
    case "submitted": return tr("about.jbotsUpdate.submitted");
    case "saved": return tr("about.jbotsUpdate.saved");
    case "paused": return tr("about.jbotsUpdate.paused");
    case "outsideRollout": return tr("about.jbotsUpdate.outsideRollout");
    case "failed": return tr("about.jbotsUpdate.failed");
    case "busy": return tr("about.updateChecking");
    default: return tr("about.jbotsUpdate.noReport");
  }
}

async function checkJbotsDesktopUpdate(): Promise<void> {
  const state = jbotsDesktopUpdateState();
  if (!state || state.rebootRequired || !["idle", "available", "ready"].includes(state.phase)) return;
  await checkJbotsUpdate(true);
  const result = jbotsDesktopUpdateState();
  // Errors and collapsed-sidebar actions already have a global notice.
  if (!result || result.error || result.phase === "checking" || result.phase === "available" || result.phase === "ready") return;
  pushToast(jbotsUpdateStatusLabel(), result.upToDate ? "success" : "info");
}

function runJbotsDesktopUpdate(install: boolean): void {
  const state = jbotsDesktopUpdateState();
  if (state && !state.rebootRequired && state.phase === (install ? "ready" : "available")) {
    void prepareJbotsUpdate(install);
  }
}

export function JbotsUpdateCapsule(props: { update?: AboutUpdateState; testID: string }) {
  const fraction = () => props.update?.phase === "downloading" && !props.update.cancellingDownload
    ? props.update.fraction : null;
  return <SidebarCapsule testID={props.testID} label={formatPercent(fraction()) || props.update?.activityLabel || ""}
    accessibilityLabel={props.update?.activityLabel} announce={fraction() === null}
    fraction={props.update?.phase === "installing" ? undefined : fraction()} />;
}

/** Presentation only: the shared JBots updater owns the report, actions and progress. */
export function jbotsDesktopUpdateState(): (AboutUpdateState & { rebootRequired: boolean }) | undefined {
  if (!jbotsDesktopUpdater() || !hasLocalDesktopConnection()) return undefined;
  const report = jbotsUpdateReport();
  const progress = jbotsDesktopProgress();
  const action = jbotsUpdateAction();
  const actionError = jbotsDesktopActionError();
  const rebootRequired = jbotsDesktopRebootRequired();
  const interactive = actionError !== "manual" && report?.interactive === true
    && Boolean(report.version && jbotsManualUpdateUrl(report)) && canPrepareJbotsUpdate();
  const ratio = progress?.fraction;
  const boundedRatio = ratio != null && Number.isFinite(ratio) ? Math.max(0, Math.min(1, ratio)) : null;
  const phase: AboutUpdatePhase = rebootRequired ? "idle" : action === "install" ? "installing"
    : progress?.phase === "downloading" && boundedRatio === null && !progress.downloaded ? "connecting"
    : progress?.phase ?? (action === "download" ? "connecting" : jbotsUpdateChecking() ? "checking"
      : interactive && report?.status === "manual" ? "available"
      : interactive && report?.status === "ready" ? "ready" : "idle");
  const checkError = jbotsDesktopCheckError();
  const error = rebootRequired ? jbotsDesktopUpdateError("rebootRequired") : phase === "checking" ? ""
    : jbotsDesktopUpdateError(checkError || actionError)
    || (report?.status === "failed" ? jbotsDesktopUpdateError(report.error ?? "") || tr("about.jbotsUpdate.failed") : "");
  const canCancel = canCancelJbotsDesktopDownload();
  const cancellingDownload = canCancel && jbotsDesktopCancelling();
  const fraction = phase === "downloading" ? boundedRatio : null;
  const activityLabel = cancellingDownload ? tr("about.jbotsUpdate.cancelling")
    : phase === "connecting" ? tr("about.jbotsUpdate.connecting")
    : phase === "retrying" ? tr("about.jbotsUpdate.retrying")
    : phase === "verifying" ? tr("shell.updates.verifying")
    : phase === "installing" ? tr("shell.updates.installing")
    : phase === "downloading" ? [tr("shell.updates.downloading"), formatPercent(fraction)].filter(Boolean).join(" ") : undefined;
  const retryAction = Boolean(actionError);
  return {
    phase, version: progress?.version ?? report?.version ?? "", fraction,
    error, rebootRequired, upToDate: report?.status === "current", activityLabel,
    retryAction, checkFailed: Boolean(checkError),
    downloadLabel: tr(retryAction ? "common.retry" : "about.jbotsUpdate.updateNow"),
    onCheck: () => void checkJbotsDesktopUpdate(),
    onDownload: () => runJbotsDesktopUpdate(false),
    onCancelDownload: canCancel ? () => void cancelJbotsDesktopDownload() : undefined,
    cancellingDownload,
    onInstall: () => runJbotsDesktopUpdate(true),
  };
}

function JbotsUpdatePanel() {
  const checkedAt = () => {
    const seconds = jbotsUpdateReport()?.checkedAt;
    return seconds == null ? "" : formatTimestamp(seconds * 1000);
  };
  const build = () => {
    const value = jbotsUpdateReport()?.build;
    return value == null ? "" : tr("about.jbotsUpdate.build", { build: formatCount(value) });
  };
  const desktop = jbotsDesktopUpdater() && !mobileJbotsUpdates();
  const desktopUpdate = jbotsDesktopUpdateState;
  const desktopPhase = () => desktopUpdate()?.phase ?? "idle";
  const rebootRequired = () => desktopUpdate()?.rebootRequired === true;
  const busy = () => jbotsUpdateChecking() || jbotsUpdateAction() !== null || desktop && Boolean(jbotsDesktopProgress());
  const manualUrl = () => (desktop && !desktopUpdate()) || busy() || rebootRequired() || desktopPhase() === "available" || desktopPhase() === "ready"
    ? "" : jbotsManualUpdateUrl(jbotsUpdateReport());
  const canPrepare = () => Boolean((!desktop || (jbotsDesktopActionError() !== "manual" && jbotsUpdateReport()?.error !== "manual"))
    && manualUrl() && jbotsUpdateReport()?.version && canPrepareJbotsUpdate());
  return (
    <View testID="about-jbots-update" style={{ marginTop: space.lg, paddingTop: space.lg, borderTopWidth: 1,
      borderColor: palette().borderSubtle, gap: space.sm }}>
      <If when={desktopPhase() === "idle" || desktopPhase() === "checking"}>
        <Text testID="about-jbots-update-status" style={textStyle("label")}>{jbotsUpdateStatusLabel()}</Text>
      </If>
      {desktop && <AboutUpdatePanel update={desktopUpdate()} embedded
        errorTestID={jbotsUpdateReport()?.status === "failed" && !jbotsDesktopActionError() && !rebootRequired()
          ? "about-jbots-update-error" : undefined} />}
      <If when={desktopPhase() === "available" || desktopPhase() === "ready"}>
        <Text style={textStyle("caption")}>{tr("about.jbotsUpdate.restartWarning")}</Text>
      </If>
      <If when={desktopPhase() === "idle" && (jbotsUpdateReport()?.version || build())}>
        <Text testID="about-jbots-update-version" style={textStyle("caption", { tabular: true })}>
          {[jbotsUpdateReport()?.version, build()].filter(Boolean).join(" · ")}
        </Text>
      </If>
      <If when={checkedAt()}>
        <Text testID="about-jbots-update-time" style={textStyle("caption", { color: palette().textSecondary })}>
          {tr("about.jbotsUpdate.checkedAt", { time: checkedAt() })}
        </Text>
      </If>
      <If when={jbotsUpdateReport()?.notes}>
        <Text testID="about-jbots-update-notes" style={{ ...textStyle("smallBody"), userSelect: "text" }}>
          {jbotsUpdateReport()?.notes}
        </Text>
      </If>
      <If when={!desktop && !jbotsUpdateChecking() && jbotsUpdateReport()?.status === "failed" && jbotsUpdateReport()?.error}>
        <Text testID="about-jbots-update-error" style={textStyle("caption", { color: palette().textSecondary })}>
          {localizeHostError(jbotsUpdateReport()?.error ?? "")}
        </Text>
      </If>
      <If when={hasJbotsAutoCheck()}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
          <Text style={{ ...textStyle("caption"), flex: 1 }}>{tr("about.jbotsUpdate.autoCheck")}</Text>
          <ToggleSwitch testID="about-jbots-update-auto" accessibilityLabel={tr("about.jbotsUpdate.autoCheck")}
            value={jbotsAutoCheck() === true} disabled={jbotsAutoCheckBusy()} onChange={setJbotsAutoCheck} />
        </View>
        <If when={jbotsAutoCheckError()}>
          <Text style={textStyle("caption")}>{tr("about.jbotsUpdate.autoCheckFailed")}</Text>
        </If>
      </If>
      <If when={canPrepare() && jbotsAwaitingInstall()}>
        <Text style={textStyle("caption")}>{tr("about.jbotsUpdate.warning")}</Text>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.sm }}>
          <Button testID="about-jbots-update-later" label={tr("shell.updates.later")} variant="secondary" size="sm"
            onPress={() => aboutOpen.set(false)} />
          <Button testID="about-jbots-update-install" label={tr("about.jbotsUpdate.confirm")} variant="primary" size="sm"
            onPress={() => void prepareJbotsUpdate(true)} />
        </View>
      </If>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.sm }}>
        <Button testID="about-jbots-update-check" label={jbotsUpdateReport()?.status === "failed" || desktopUpdate()?.checkFailed || desktopPhase() === "idle" && desktopUpdate()?.error
            ? tr("common.retry") : tr("shell.updates.check")}
          variant="secondary" size="sm" disabled={busy() || desktop && (!desktopUpdate() || rebootRequired())}
          onPress={() => desktop ? desktopUpdate()?.onCheck() : void checkJbotsUpdate(true)} />
        <If when={canPrepare() && jbotsUpdateReport()?.status === "manual"}>
          <Button testID="about-jbots-update-download" label={tr("about.updateDownloadAction")} variant="primary" size="sm"
            onPress={() => void prepareJbotsUpdate(false)} />
        </If>
        <If when={manualUrl()}>
          <Button testID="about-jbots-update-link" label={tr("about.jbotsUpdate.openDownload")} variant="ghost" size="sm"
            trailingIcon="external-link" onPress={() => { const url = manualUrl(); if (url) openLink(url); }} />
        </If>
      </View>
    </View>
  );
}

function AboutFactsPanel(props: AboutDialogProps) {
  const state = () => props.update;
  const phase = () => state()?.phase ?? "idle";

  return (
    <View style={{ marginTop: space.xl, gap: space.xs }}>
      <View style={{ flexDirection: "row", alignItems: "center", minHeight: controlHeight.sm, gap: space.md }}>
        <Text style={{ ...textStyle("label", { color: palette().textSecondary }), minWidth: space.x6l }}>
          {tr("about.version")}
        </Text>
        <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: space.sm }}>
          <If
            when={aboutLoading() && !aboutFacts()}
            else={
              <Text style={{ ...textStyle("body", { tabular: true }), flexShrink: 1, userSelect: "text" }}>
                {aboutFacts()?.version || tr("shell.about.notAvailable")}
              </Text>
            }
          >
            <SkeletonBlock width={space.x5l} height={space.md} />
          </If>
          <If when={Boolean(state()) && phase() === "checking"}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: space.chip }}>
              <Spinner size={12} color={palette().textMuted} />
              <Text style={textStyle("caption", { color: palette().textMuted })}>
                {tr("about.updateChecking")}
              </Text>
            </View>
          </If>
          <If when={Boolean(state()) && phase() === "idle"}>
            <Button
              testID="about-update-action"
              label={state()?.upToDate ? tr("about.updateUpToDate") : tr("shell.updates.check")}
              accessibilityLabel={tr("shell.updates.check")}
              leadingIcon={state()?.upToDate ? "check" : undefined}
              variant="ghost"
              size="xs"
              style={{ paddingHorizontal: space.sm }}
              onPress={() => state()?.onCheck()}
            />
          </If>
        </View>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", minHeight: controlHeight.sm, gap: space.md }}>
        <Text style={{ ...textStyle("label", { color: palette().textSecondary }), minWidth: space.x6l }}>
          {tr("shell.about.platform")}
        </Text>
        <Text style={{ ...textStyle("body"), flex: 1, minWidth: 0, userSelect: "text" }}>
          {aboutFacts()?.platform || tr("shell.about.notAvailable")}
        </Text>
      </View>
      {jbotsDesktopUpdater() || mobileJbotsUpdates()
        ? <JbotsUpdatePanel /> : <AboutUpdatePanel update={props.update} />}
      <If when={aboutError()}>
        {message => (
          <Text style={{ ...textStyle("caption", { color: palette().danger }), marginTop: space.sm }}>
            {formatAboutError(message())}
          </Text>
        )}
      </If>
    </View>
  );
}

export function AboutDialog(props: AboutDialogProps) {
  const links = {
    releases: productLink("releases", RELEASE_NOTES_URL),
    license: productLink("license", LICENSES_URL),
    repo: productLink("repo", GITHUB_REPOSITORY_URL),
    help: productLink("help"),
    feedback: productLink("feedback"),
  };
  const closeDialog = () => aboutOpen.set(false);

  return (
    <ModalDialog open={aboutOpen()} size="lg" accessibilityLabel={tr("shell.about.title")} onClose={closeDialog}>
      <View style={{ position: "relative", width: "100%", paddingHorizontal: compactLayout() ? 0 : space.sm }}>
        <IconButton
          icon="close"
          size="sm"
          tooltip={tr("common.close")}
          accessibilityLabel={tr("common.close")}
          testID="about-close"
          style={{ position: "absolute", top: -space.sm, right: -space.sm, zIndex: 1 }}
          onPress={closeDialog}
        />
        <View style={{
          flexDirection: compactLayout() ? "column" : "row",
          alignItems: compactLayout() ? "stretch" : "center",
          gap: compactLayout() ? space.xl : space.x4l,
          paddingTop: compactLayout() ? space.xs : space.lg,
          paddingBottom: compactLayout() ? space.xl : space.x3l,
        }}>
          <View style={{
            width: compactLayout() ? undefined : ARTWORK_COLUMN_WIDTH,
            flexShrink: 0,
            flexDirection: compactLayout() ? "row" : "column",
            alignItems: "center",
            gap: compactLayout() ? space.lg : space.xl,
          }}>
            <OpenBitFunLogoMark tile accessibilityLabel={tr("product.name")} size={compactLayout() ? space.x6l : MARK_SIZE} color={palette().text} />
            <Text style={{
              ...textStyle("micro", { color: palette().textSecondary, uppercase: true }),
              textAlign: compactLayout() ? "left" : "center",
            }}>
              {tr(controllerPort()?.bindNas ? "about.androidEdition" : desktopArtwork() ? "about.desktopEdition" : "about.brandStatement")}
            </Text>
          </View>
          <View style={{ flex: compactLayout() ? undefined : 1, minWidth: 0 }}>
            <Text style={{ ...textStyle("display"), paddingRight: compactLayout() ? 0 : space.xxl }}>
              {tr("product.name")}
            </Text>
            <Text style={{ ...textStyle("smallBody", { color: palette().textSecondary }), marginTop: space.xs }}>
              {tr(desktopArtwork() && !controllerPort()?.bindNas ? "about.desktopTagline" : "about.tagline")}
            </Text>
            <AboutFactsPanel update={props.update} />
          </View>
        </View>
        {Object.values(links).some(Boolean) && <View style={{
          borderTopWidth: 1,
          borderColor: palette().borderSubtle,
          paddingTop: space.lg,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: space.sm,
        }}>
          <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: space.sm }}>
            {links.releases && <Button label={tr("about.releaseNotes")} variant="ghost" size="sm" trailingIcon="external-link"
              style={{ paddingHorizontal: space.xs }} testID="about-release-notes" accessibilityLabel={tr("about.releaseNotes")}
              onPress={() => openLink(links.releases)} />}
            {links.license && <Button label={tr("about.licenses")} variant="ghost" size="sm" trailingIcon="external-link"
              style={{ paddingHorizontal: space.xs }} testID="about-licenses" accessibilityLabel={tr("about.licenses")}
              onPress={() => openLink(links.license)} />}
            {links.help && <Button label={tr("about.help")} variant="ghost" size="sm" trailingIcon="external-link"
              onPress={() => openLink(links.help)} />}
            {links.feedback && <Button label={tr("shell.feedback")} variant="ghost" size="sm" trailingIcon="external-link"
              onPress={() => openLink(links.feedback)} />}
          </View>
          {links.repo && <Button label={tr("about.github")} variant="outline" size="sm" leadingIcon="star"
            accessibilityLabel={tr("about.github")} onPress={() => openLink(links.repo)} />}
        </View>}
      </View>
    </ModalDialog>
  );
}
