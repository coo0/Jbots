import { cleanup, effect, lifecycle, signal, untracked } from "nsh";
import { entryDeviceId, hasLocalDesktopConnection, invokeCommand, jbotsDesktopUpdater, listenEvent, mobileJbotsUpdates } from "../../../bridge";
import { errorMessageOf } from "../../../shared/errorUtils";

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
  reportRevision++;
  jbotsUpdateAction.set(install ? "install" : "download");
  try {
    const result = mobile?.prepare
      ? await mobile.prepare(url, install)
      : (await invokeCommand<{ jbotsUpdate?: JbotsUpdateReport }>(
        install ? "install_pending_update" : "download_update", { jbotsUrl: url }, { localDesktopOnly: true },
      ))?.jbotsUpdate;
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
  if ((!mobile && !(force && jbotsDesktopUpdater() && hasLocalDesktopConnection())) || jbotsUpdateChecking()) return;
  reportRevision++;
  jbotsUpdateChecking.set(true);
  try {
    const report = mobile
      ? await mobile.check(force)
      : (await invokeCommand<{ jbotsUpdate?: JbotsUpdateReport }>(
        "check_for_updates", {}, { localDesktopOnly: true },
      ))?.jbotsUpdate;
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
  if (!hasLocalDesktopConnection() || jbotsUpdateAction() || holdUpdatePrompt()) return;
  if (jbotsUpdateChecking()) {
    desktopReportRefreshPending = true;
    return;
  }
  const revision = ++reportRevision;
  try {
    const status = await invokeCommand<{ jbotsUpdate?: JbotsUpdateReport } | null>(
      "get_pending_update", { includeDownload: true }, { localDesktopOnly: true },
    );
    if (revision === reportRevision && status?.jbotsUpdate) jbotsUpdateReport.set(status.jbotsUpdate);
  } catch {
    // An older desktop may not expose the background snapshot; the manual action can still report errors.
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
    cleanup(listenEvent("update://availability", (_, meta) => {
      if (!meta.origin || meta.origin === entryDeviceId()) void readDesktopUpdateReport();
    }));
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
