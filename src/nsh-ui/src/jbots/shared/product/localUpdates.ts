import { cleanup, effect, lifecycle, signal, untracked } from "nsh";
import { entryDeviceId, hasLocalDesktopConnection, invokeCommand, jbotsDesktopUpdater, listenEvent, mobileJbotsUpdates } from "../../../bridge";
import { localizeHostError, tr } from "../../../i18n";
import { errorMessageOf } from "../../../shared/errorUtils";

export type UpdateDownload = { version: string; phase: "downloading" | "verifying"; fraction: number | null };
export type JbotsDesktopDownload = Omit<UpdateDownload, "phase"> & {
  phase: UpdateDownload["phase"] | "retrying";
  downloaded?: number;
};

function isDesktopDownload(progress?: JbotsDesktopDownload | null): progress is JbotsDesktopDownload {
  return Boolean(progress?.version && ["downloading", "verifying", "retrying"].includes(progress.phase));
}

export interface JbotsUpdateReport {
  status: "disabled" | "current" | "manual" | "paused" | "outsideRollout" | "failed" | "busy"
    | "ready" | "permission" | "submitted" | "saved";
  interactive?: boolean;
  checkedAt: number | null;
  version: string | null;
  build: number | null;
  notes: string | null;
  url: string | null;
  error: string | null;
}

export const jbotsUpdateReport = signal<JbotsUpdateReport | null>(null);
export const jbotsUpdateChecking = signal(false);
export const jbotsAutoCheck = signal<boolean | null>(null);
export const jbotsAutoCheckBusy = signal(false);
export const jbotsAutoCheckError = signal(false);
let reportRevision = 0;
let desktopReportReading = false;
let desktopReportRefreshPending = false;

export const jbotsUpdateAction = signal<"download" | "install" | null>(null);
export const jbotsDesktopProgress = signal<JbotsDesktopDownload | null>(null);
export const jbotsDesktopActionError = signal("");
export const jbotsDesktopCheckError = signal("");

type DesktopUpdateReply = { jbotsUpdate?: JbotsUpdateReport | null };
type DesktopUpdateSnapshot = DesktopUpdateReply & {
  download?: JbotsDesktopDownload | null;
  pending?: { version: string; installError?: string; rebootRequired?: boolean } | null;
};

const localDesktopOnly = { localDesktopOnly: true };
const desktopCancelRequest = signal<symbol | null>(null);
const desktopRebootRequired = signal(false);
let desktopCancelInFlight = false;
let desktopCancelIntent = false;
let desktopDownloadEnded = false;
let desktopPendingError = "";

export function jbotsDesktopRebootRequired(): boolean {
  return desktopRebootRequired();
}

export function jbotsDesktopCancelling(): boolean {
  return desktopCancelRequest() !== null;
}

export function canCancelJbotsDesktopDownload(): boolean {
  const phase = jbotsDesktopProgress()?.phase;
  return phase === "downloading" || phase === "retrying";
}

export async function cancelJbotsDesktopDownload(): Promise<void> {
  if (!jbotsDesktopUpdater() || mobileJbotsUpdates() || !hasLocalDesktopConnection()
      || !canCancelJbotsDesktopDownload() || jbotsDesktopCancelling() || desktopCancelInFlight) return;
  // Even a failed or late cancellation revokes auto-install for this download.
  desktopCancelIntent = true;
  desktopCancelInFlight = true;
  const request = Symbol();
  desktopCancelRequest.set(request);
  try {
    // The command only signals cancellation; the download result or host state ends the operation.
    await invokeCommand<void>("cancel_app_update_download", {}, localDesktopOnly);
  } catch (error) {
    if (desktopCancelRequest() !== request) return;
    desktopCancelRequest.set(null);
    if (jbotsDesktopProgress()) jbotsDesktopActionError.set(errorMessageOf(error));
  } finally {
    desktopCancelInFlight = false;
  }
}

export function jbotsDesktopUpdateError(error: string): string {
  if (!error) return "";
  switch (error) {
    case "activity": case "busy": case "cancelled": case "catalog": case "changed":
    case "configuration": case "connections": case "install": case "installed": case "manual":
    case "network": case "package": case "restart": case "reveal": case "rollback":
    case "shell": case "signature": case "storage": case "tasks": case "time":
    case "rebootRequired": case "installFailed": case "restartFailed": case "repair": case "restoreBackup":
      return tr(`about.jbotsUpdate.error.${error}`);
    default: return localizeHostError(error);
  }
}

function applyDesktopProgress(progress: JbotsDesktopDownload): boolean {
  if (!isDesktopDownload(progress)) return false;
  const previous = jbotsDesktopProgress();
  if (previous?.version === progress.version && (
    (previous.phase === "verifying" && progress.phase !== "verifying")
    || (previous.phase === progress.phase && previous.fraction !== null
      && (progress.fraction === null || progress.fraction < previous.fraction))
  )) return false;
  if (previous?.version === progress.version && previous.phase === progress.phase
      && previous.fraction === progress.fraction
      && Boolean(previous.downloaded) === Boolean(progress.downloaded)) return false;
  jbotsDesktopProgress.set(progress);
  return true;
}

function setDesktopInstallError(error: string): void {
  if (error === "rebootRequired") {
    desktopPendingError = error;
    desktopRebootRequired.set(true);
  }
  jbotsDesktopActionError.set(error);
}

async function prepareDesktopUpdate(report: JbotsUpdateReport, url: string, install: boolean): Promise<void> {
  if (desktopCancelInFlight || jbotsDesktopProgress()
      || (install && (report.status !== "ready" || report.interactive !== true || jbotsDesktopRebootRequired()))) return;
  desktopCancelIntent = false;
  desktopDownloadEnded = false;
  reportRevision++;
  jbotsDesktopActionError.set("");
  jbotsDesktopCheckError.set("");
  jbotsUpdateAction.set(install ? "install" : "download");
  try {
    if (!install) {
      const result = (await invokeCommand<DesktopUpdateReply>("download_update", { jbotsUrl: url }, localDesktopOnly))?.jbotsUpdate;
      if (!result || result.status === "failed") {
        jbotsDesktopActionError.set(result?.error || jbotsDesktopActionError() || "package");
        if (result?.error === "changed") jbotsUpdateReport.set(null);
        return;
      }
      // Only the signed offer that initiated this download may trigger a restart.
      if (result.status === "ready" && (result.version !== report.version || jbotsManualUpdateUrl(result) !== url)) {
        jbotsUpdateReport.set(null);
        jbotsDesktopActionError.set("changed");
        return;
      }
      jbotsUpdateReport.set(result);
      // If cancellation raced with a verified package, keep it ready for explicit installation.
      if (result.status !== "ready" || report.interactive !== true || result.interactive !== true
          || desktopCancelIntent || jbotsDesktopRebootRequired()
          || !hasLocalDesktopConnection()) return;
      reportRevision++;
      jbotsDesktopProgress.set(null);
      jbotsUpdateAction.set("install");
    }
    // The native command revalidates the package and refuses to restart while
    // local tasks or remote connections are active. Never quit from the UI.
    const result = (await invokeCommand<DesktopUpdateReply>("install_pending_update", { jbotsUrl: url }, localDesktopOnly))?.jbotsUpdate;
    if (!result || result.status === "failed") {
      const error = result?.error || "install";
      setDesktopInstallError(error);
      // A withdrawn or invalid package needs another check, not an install retry.
      if (["changed", "package", "storage"].includes(error)) jbotsUpdateReport.set(result ?? null);
    } else {
      jbotsUpdateReport.set(result);
    }
  } catch (error) {
    const installing = jbotsUpdateAction() === "install";
    const message = errorMessageOf(error) || (installing ? "install" : "network");
    if (installing) setDesktopInstallError(message);
    else jbotsDesktopActionError.set(message);
  } finally {
    reportRevision++;
    jbotsDesktopProgress.set(null);
    desktopCancelRequest.set(null);
    jbotsUpdateAction.set(null);
    if (desktopReportRefreshPending) void readDesktopUpdateReport();
  }
}

export function jbotsAwaitingInstall(): boolean {
  const status = jbotsUpdateReport()?.status;
  return status === "ready" || status === "permission";
}

// Returning from Android settings or reopening About must not discard a verified
// package. Only an explicit recheck replaces this prompt; installation revalidates.
function holdUpdatePrompt(): boolean {
  const status = jbotsUpdateReport()?.status;
  return jbotsAwaitingInstall() || status === "submitted" || status === "saved";
}

export function canPrepareJbotsUpdate(): boolean {
  const mobile = mobileJbotsUpdates();
  const report = jbotsUpdateReport();
  if (mobile) return Boolean(mobile.prepare && report?.interactive === true);
  // Desktop can save a verified manual package even if installation is not permitted.
  return jbotsDesktopUpdater() && hasLocalDesktopConnection()
    && (report?.status === "manual" || report?.interactive === true);
}

export async function prepareJbotsUpdate(install: boolean): Promise<void> {
  const report = jbotsUpdateReport();
  const url = jbotsManualUpdateUrl(report);
  if (!url || !report?.version || jbotsUpdateChecking() || jbotsUpdateAction() || !canPrepareJbotsUpdate()) return;
  if (install ? !jbotsAwaitingInstall() : report.status !== "manual") return;
  const mobile = mobileJbotsUpdates();
  if (!mobile) return prepareDesktopUpdate(report, url, install);
  reportRevision++;
  jbotsUpdateAction.set(install ? "install" : "download");
  try {
    const result = await mobile.prepare?.(url, install);
    jbotsUpdateReport.set(result ?? { ...report, status: "failed", error: null });
  } catch (error) {
    jbotsUpdateReport.set({ ...report, status: "failed", error: errorMessageOf(error) || null });
  } finally {
    jbotsUpdateAction.set(null);
  }
}

export async function checkJbotsUpdate(force: boolean): Promise<void> {
  const mobile = mobileJbotsUpdates();
  if (jbotsUpdateAction() || (!force && holdUpdatePrompt())) return;
  if ((!mobile && (!(force && jbotsDesktopUpdater() && hasLocalDesktopConnection()) || jbotsDesktopProgress()))
      || jbotsUpdateChecking()) return;
  reportRevision++;
  jbotsUpdateChecking.set(true);
  if (!mobile) jbotsDesktopCheckError.set("");
  try {
    const report = mobile
      ? await mobile.check(force)
      : (await invokeCommand<DesktopUpdateReply>("check_for_updates", {}, localDesktopOnly))?.jbotsUpdate;
    if (!mobile && report?.status === "failed" && report.error === "network" && jbotsManualUpdateUrl(jbotsUpdateReport())) {
      jbotsDesktopCheckError.set("network");
      return;
    }
    if (!mobile) {
      jbotsDesktopActionError.set("");
      desktopPendingError = "";
      if (report?.status !== "ready" || report.version !== jbotsUpdateReport()?.version) desktopRebootRequired.set(false);
    }
    jbotsUpdateReport.set(report ?? null);
  } catch (error) {
    if (!mobile && jbotsManualUpdateUrl(jbotsUpdateReport())) {
      jbotsDesktopCheckError.set(errorMessageOf(error) || "network");
      return;
    }
    if (!mobile) {
      jbotsDesktopActionError.set("");
      desktopPendingError = "";
      desktopRebootRequired.set(false);
    }
    jbotsUpdateReport.set({ status: "failed", checkedAt: null, version: null, build: null,
      notes: null, url: null, error: errorMessageOf(error) || null });
  } finally {
    jbotsUpdateChecking.set(false);
    if (!mobile && desktopReportRefreshPending) void readDesktopUpdateReport();
  }
}

async function readDesktopUpdateReport(): Promise<void> {
  if (!hasLocalDesktopConnection()) return;
  if (jbotsUpdateChecking() || desktopReportReading || jbotsUpdateAction() === "install") {
    desktopReportRefreshPending = true;
    return;
  }
  desktopReportRefreshPending = false;
  desktopReportReading = true;
  const revision = reportRevision;
  try {
    const status = await invokeCommand<DesktopUpdateSnapshot | null>(
      "get_pending_update", { includeDownload: true }, localDesktopOnly,
    );
    if (revision !== reportRevision || desktopReportRefreshPending || !hasLocalDesktopConnection()) return;
    const report = status?.jbotsUpdate ?? null;
    const previous = jbotsUpdateReport();
    const progress = status?.download;
    if (jbotsUpdateAction() === "download") {
      if (progress && progress.version === previous?.version && !desktopDownloadEnded) {
        applyDesktopProgress(progress);
      } else if (!progress && jbotsDesktopProgress()) {
        desktopDownloadEnded = true;
        jbotsDesktopProgress.set(null);
      }
      // The initiating command owns the outcome and any automatic installation.
      return;
    }
    desktopDownloadEnded = false;
    if (isDesktopDownload(progress)) {
      if (progress.version !== jbotsDesktopProgress()?.version) desktopCancelRequest.set(null);
      applyDesktopProgress(progress);
    } else {
      jbotsDesktopProgress.set(null);
      desktopCancelRequest.set(null);
    }
    // An offline check is not evidence that a previously actionable offer was withdrawn.
    if (report?.status === "failed" && report.error === "network" && jbotsManualUpdateUrl(previous)) {
      jbotsDesktopCheckError.set("network");
      return;
    }
    jbotsDesktopCheckError.set("");
    const pending = report?.version && status?.pending?.version === report.version ? status.pending : null;
    const installError = pending?.installError ?? "";
    desktopRebootRequired.set(pending?.rebootRequired === true || installError === "rebootRequired");
    if (installError || !report || report.version !== previous?.version || report.url !== previous?.url
        || (desktopPendingError && jbotsDesktopActionError() === desktopPendingError)) {
      jbotsDesktopActionError.set(installError);
    }
    desktopPendingError = installError;
    jbotsUpdateReport.set(report);
  } catch (error) {
    // Don't replace an actionable report or a more specific operation failure.
    if (revision === reportRevision && !desktopReportRefreshPending && hasLocalDesktopConnection()
        && !jbotsUpdateAction() && !jbotsUpdateReport() && !jbotsDesktopActionError()) {
      jbotsDesktopActionError.set(errorMessageOf(error) || "activity");
    }
  } finally {
    desktopReportReading = false;
    if (desktopReportRefreshPending) void readDesktopUpdateReport();
  }
}

export function hasJbotsAutoCheck(): boolean {
  const mobile = mobileJbotsUpdates();
  return Boolean(mobile?.getAutoCheck && mobile.setAutoCheck);
}

async function syncJbotsAutoCheck(enabled?: boolean): Promise<boolean | undefined> {
  const mobile = mobileJbotsUpdates();
  if (!mobile?.getAutoCheck || !mobile.setAutoCheck || jbotsAutoCheckBusy()) return;
  jbotsAutoCheckBusy.set(true);
  jbotsAutoCheckError.set(false);
  try {
    if (enabled !== undefined) await mobile.setAutoCheck(enabled);
    const value = enabled ?? await mobile.getAutoCheck();
    jbotsAutoCheck.set(value);
    return value;
  } catch {
    jbotsAutoCheckError.set(true);
    return undefined;
  } finally {
    jbotsAutoCheckBusy.set(false);
  }
}

export function setJbotsAutoCheck(enabled: boolean): void {
  void syncJbotsAutoCheck(enabled);
}

export function startJbotsForegroundChecks(): void {
  if (mobileJbotsUpdates()) {
    if (!hasJbotsAutoCheck()) return; // Older mobile bridges remain manual-only.
    effect(() => {
      if (lifecycle() !== "active") return;
      untracked(() => void syncJbotsAutoCheck().then(enabled => {
        if (enabled === true && lifecycle() === "active" && !jbotsAutoCheckBusy()) void checkJbotsUpdate(false);
      }));
    });
  } else if (jbotsDesktopUpdater()) {
    // The desktop command is always forced. Its backend owns automatic checks;
    // the foreground only reads the cached report, without starting any network work.
    const local = (origin: string) => hasLocalDesktopConnection() && (!origin || origin === entryDeviceId());
    cleanup(listenEvent<JbotsDesktopDownload>("openbitfun-update-progress", (progress, meta) => {
      const action = jbotsUpdateAction();
      const version = action === "download" ? jbotsUpdateReport()?.version : jbotsDesktopProgress()?.version;
      if (!local(meta.origin) || !version || progress?.version !== version || jbotsUpdateChecking()
          || action === "install" || desktopDownloadEnded) return;
      if (applyDesktopProgress(progress)) reportRevision++;
    }));
    cleanup(listenEvent<{ version: string; error: string }>("openbitfun-update-failed", (failure, meta) => {
      const action = jbotsUpdateAction();
      const version = jbotsDesktopProgress()?.version ?? (action === "download" ? jbotsUpdateReport()?.version : null);
      if (!local(meta.origin) || !failure || action === "install" || failure.version !== version) return;
      reportRevision++;
      if (action === "download") desktopDownloadEnded = true;
      jbotsDesktopProgress.set(null);
      if (!action) desktopCancelRequest.set(null);
      jbotsDesktopActionError.set(failure.error || "package");
    }));
    cleanup(listenEvent<{ version: string }>("openbitfun-update-ready", (ready, meta) => {
      if (!local(meta.origin)) return;
      const version = jbotsDesktopProgress()?.version ?? (jbotsUpdateAction() === "download" ? jbotsUpdateReport()?.version : null);
      if (version && ready?.version === version) desktopDownloadEnded = true;
      void readDesktopUpdateReport();
    }));
    for (const event of ["update://availability", "backend://events-dropped"]) {
      cleanup(listenEvent(event, (_, meta) => {
        if (local(meta.origin)) void readDesktopUpdateReport();
      }));
    }
    effect(() => {
      if (lifecycle() === "active") untracked(() => void readDesktopUpdateReport());
    });
  }
}

export function jbotsManualUpdateUrl(report: JbotsUpdateReport | null): string {
  if (!report?.url || !["manual", "ready", "permission", "saved"].includes(report.status)) return "";
  // Only direct release assets from the trusted product repository. Do not
  // open external hosts, credentials, escaped paths, queries or fragments.
  return /^https:\/\/github\.com\/coo0\/Jbots\/releases\/download\/jbots-v[0-9][\w.+-]*\/[\w-][\w.+-]*$/.test(report.url)
    && !/\s/.test(report.url) ? report.url : "";
}
