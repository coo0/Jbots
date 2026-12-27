import { cleanup, effect, lifecycle, signal, untracked } from "nsh";
import { entryDeviceId, hasLocalDesktopConnection, invokeCommand, jbotsDesktopUpdater, listenEvent, mobileJbotsUpdates } from "../../../bridge";
import { localizeHostError, tr } from "../../../i18n";
import { errorMessageOf } from "../../../shared/errorUtils";

export type UpdateDownload = { version: string; phase: "downloading" | "verifying"; fraction: number | null };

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
let desktopReportRefreshPending = false;

export const jbotsUpdateAction = signal<"download" | "install" | null>(null);
export const jbotsDesktopProgress = signal<UpdateDownload | null>(null);
export const jbotsDesktopActionError = signal("");

type DesktopUpdateReply = { jbotsUpdate?: JbotsUpdateReport };
type DesktopUpdateSnapshot = DesktopUpdateReply & {
  download?: UpdateDownload | null;
  pending?: { version?: string; installError?: string } | null;
};

const localDesktopOnly = { localDesktopOnly: true };
const desktopCancelRequest = signal<symbol | null>(null);

export function jbotsDesktopCancelling(): boolean {
  return desktopCancelRequest() !== null;
}

export async function cancelJbotsDesktopDownload(): Promise<void> {
  if (!jbotsDesktopUpdater() || mobileJbotsUpdates() || !hasLocalDesktopConnection()
      || jbotsDesktopProgress()?.phase !== "downloading" || jbotsDesktopCancelling()) return;
  const request = Symbol();
  desktopCancelRequest.set(request);
  try {
    // The command only signals cancellation; the download result or host state ends the operation.
    await invokeCommand<void>("cancel_app_update_download", {}, localDesktopOnly);
  } catch (error) {
    if (desktopCancelRequest() !== request) return;
    desktopCancelRequest.set(null);
    if (jbotsDesktopProgress()) jbotsDesktopActionError.set(errorMessageOf(error));
  }
}

export function jbotsDesktopUpdateError(error: string): string {
  if (!error) return "";
  switch (error) {
    case "activity": case "busy": case "cancelled": case "catalog": case "changed":
    case "configuration": case "connections": case "install": case "installed": case "manual":
    case "network": case "package": case "restart": case "reveal": case "rollback":
    case "shell": case "signature": case "storage": case "tasks": case "time":
      return tr(`about.jbotsUpdate.error.${error}`);
    default: return localizeHostError(error);
  }
}

function applyDesktopProgress(progress: UpdateDownload | null | undefined): void {
  const action = jbotsUpdateAction();
  if (!progress?.version || !["downloading", "verifying"].includes(progress.phase) || action === "install"
      || (action === "download" && progress.version !== jbotsUpdateReport()?.version)) return;
  reportRevision++;
  jbotsDesktopProgress.set(progress);
}

async function prepareDesktopUpdate(report: JbotsUpdateReport, url: string, install: boolean): Promise<void> {
  if (jbotsDesktopProgress() || (install && (report.status !== "ready" || report.interactive !== true))) return;
  reportRevision++;
  jbotsDesktopActionError.set("");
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
      if (result.status === "ready" && (report.interactive !== true || result.interactive !== true
          || result.version !== report.version || jbotsManualUpdateUrl(result) !== url)) {
        jbotsUpdateReport.set(null);
        jbotsDesktopActionError.set("changed");
        return;
      }
      jbotsUpdateReport.set(result);
      // If cancellation raced with a verified package, keep it ready for explicit installation.
      if (result.status !== "ready" || jbotsDesktopCancelling()) return;
      jbotsDesktopProgress.set(null);
      jbotsUpdateAction.set("install");
    }
    // The native command revalidates the package and refuses to restart while
    // local tasks or remote connections are active. Never quit from the UI.
    const result = (await invokeCommand<DesktopUpdateReply>("install_pending_update", { jbotsUrl: url }, localDesktopOnly))?.jbotsUpdate;
    if (!result || result.status === "failed") {
      const error = result?.error || "install";
      jbotsDesktopActionError.set(error);
      // A withdrawn or invalid package needs another check, not an install retry.
      if (["changed", "package", "storage"].includes(error)) jbotsUpdateReport.set(result ?? null);
    } else {
      jbotsUpdateReport.set(result);
    }
  } catch (error) {
    jbotsDesktopActionError.set(errorMessageOf(error) || (jbotsUpdateAction() === "install" ? "install" : "network"));
  } finally {
    reportRevision++;
    jbotsDesktopProgress.set(null);
    desktopCancelRequest.set(null);
    jbotsUpdateAction.set(null);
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
  if (!mobile) jbotsDesktopActionError.set("");
  jbotsUpdateChecking.set(true);
  try {
    const report = mobile
      ? await mobile.check(force)
      : (await invokeCommand<DesktopUpdateReply>("check_for_updates", {}, localDesktopOnly))?.jbotsUpdate;
    jbotsUpdateReport.set(report ?? null);
  } catch (error) {
    jbotsUpdateReport.set({ status: "failed", checkedAt: null, version: null, build: null,
      notes: null, url: null, error: errorMessageOf(error) || null });
  } finally {
    jbotsUpdateChecking.set(false);
    if (!mobile && desktopReportRefreshPending) {
      desktopReportRefreshPending = false;
      void readDesktopUpdateReport();
    }
  }
}

async function readDesktopUpdateReport(): Promise<void> {
  if (!hasLocalDesktopConnection() || jbotsUpdateAction() === "install") return;
  if (jbotsUpdateChecking()) {
    desktopReportRefreshPending = true;
    return;
  }
  const revision = ++reportRevision;
  try {
    const status = await invokeCommand<DesktopUpdateSnapshot | null>(
      "get_pending_update", { includeDownload: true }, localDesktopOnly,
    );
    if (revision !== reportRevision) return;
    if (status?.download) applyDesktopProgress(status.download);
    if (jbotsUpdateAction()) return;
    if (!status?.download) {
      jbotsDesktopProgress.set(null);
      desktopCancelRequest.set(null);
    }
    if (status?.jbotsUpdate) {
      const report = status.jbotsUpdate;
      const previous = jbotsUpdateReport();
      if (!status.download && (report.version !== previous?.version || report.url !== previous?.url)) {
        jbotsDesktopActionError.set("");
      }
      jbotsUpdateReport.set(report);
      if (report.status === "ready" && status.pending?.version === report.version && status.pending?.installError) {
        jbotsDesktopActionError.set(status.pending.installError);
      }
    }
  } catch (error) {
    // Don't replace an actionable report or a more specific operation failure.
    if (revision === reportRevision && !jbotsUpdateAction() && !jbotsUpdateReport()) {
      jbotsDesktopActionError.set(errorMessageOf(error) || "activity");
    }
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
    cleanup(listenEvent<UpdateDownload>("openbitfun-update-progress", (progress, meta) => {
      if (local(meta.origin)) applyDesktopProgress(progress);
    }));
    cleanup(listenEvent<{ version: string; error: string }>("openbitfun-update-failed", (failure, meta) => {
      const action = jbotsUpdateAction();
      const version = jbotsDesktopProgress()?.version ?? (action === "download" ? jbotsUpdateReport()?.version : null);
      if (!local(meta.origin) || !failure || action === "install" || failure.version !== version) return;
      reportRevision++;
      jbotsDesktopProgress.set(null);
      if (!action) desktopCancelRequest.set(null);
      jbotsDesktopActionError.set(failure.error || "package");
    }));
    for (const event of ["update://availability", "openbitfun-update-ready", "backend://events-dropped"]) {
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
