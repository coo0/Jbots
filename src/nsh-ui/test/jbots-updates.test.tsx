import { expect, open, test } from "nsh/test";
import { jbotsManualUpdateUrl, type JbotsUpdateReport } from "../src/jbots/shared/product/localUpdates";
import { createBackend } from "./support";

const URL = "https://github.com/coo0/Jbots/releases/download/jbots-v2.0.17/JBots.apk";
const DISABLED: JbotsUpdateReport = {
  status: "disabled", checkedAt: null, version: null, build: null, notes: null, url: null, error: null,
};
const MANUAL: JbotsUpdateReport = {
  ...DISABLED, status: "manual", checkedAt: 1_700_000_000, version: "2.0.1", build: 17,
  notes: "Release notes from the local checker", url: URL,
};

test("desktop reads only the optional JBots report through its native connection", async () => {
  const backend = createBackend();
  const calls: Array<{ command: string; args: unknown }> = [];
  let manualChecks = 0;
  let snapshot = DISABLED;
  const app = await open("./fixtures/jbotsDesktopUpdatesApp.tsx", {
    width: 1280, height: 900, platform: "macos",
    host: { handlers: {
      "openbitfun.wireReady": () => JSON.stringify({ version: "2.0.0", platform: "macos" }),
      "openbitfun.wireInvoke": (data: unknown) => {
        const { command, argsJson } = data as { command: string; argsJson: string };
        const args = JSON.parse(argsJson);
        calls.push({ command, args });
        if (command === "get_pending_update") return JSON.stringify({ jbotsUpdate: snapshot });
        if (command === "check_for_updates") {
          return JSON.stringify(++manualChecks === 1 ? { jbotsUpdate: MANUAL } : { updateAvailable: true, latestVersion: "99.0.0" });
        }
        const reply = backend.handlers["openbitfun.invoke"]({ action: command, request: args.request }) as
          { ok: boolean; value?: unknown; error?: string };
        if (!reply.ok) throw new Error(reply.error);
        return JSON.stringify(reply.value ?? null);
      },
    } },
  });
  await app.press("id:open-about");
  await app.waitFor("Update checks are not configured");
  expect(app.shows("id:about-jbots-update-link")).toBe(false);
  snapshot = { ...MANUAL, status: "paused" };
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 1, event: "update://availability", payload: null },
  ]));
  await app.waitFor("This update is paused");
  await app.setLifecycle("background");
  snapshot = { ...DISABLED, status: "current" };
  await app.setLifecycle("active");
  await app.waitFor("Up to date");
  expect(manualChecks).toBe(0);
  await app.press("id:about-jbots-update-check");
  await app.waitFor("id:about-jbots-update-link");
  await app.press("id:about-jbots-update-check");
  await app.waitFor("No update result available");
  expect(calls.filter(call => call.command === "check_for_updates").map(call => call.args)).toEqual([
    { request: {} }, { request: {} },
  ]);
  expect(calls).toContainEqual({ command: "get_pending_update", args: { request: { includeDownload: true } } });
  expect(calls.some(call => ["fleet_call", "download_update", "install_pending_update"].includes(call.command))).toBe(false);
  expect(app.shows("99.0.0")).toBe(false);
});

test("signed-out Android checks through its shell at launch, on demand and on resume", async () => {
  const forces: boolean[] = [];
  const remoteCalls: unknown[] = [];
  let autoCheck = true;
  let preferenceReads = 0;
  const app = await open("./fixtures/jbotsMobileUpdatesApp.tsx", {
    width: 390, height: 844, platform: "android",
    host: { handlers: {
      "openbitfun.testGetAutoCheck": () => { preferenceReads++; return autoCheck; },
      "openbitfun.testSetAutoCheck": (data: unknown) => { autoCheck = (data as { enabled: boolean }).enabled; },
      "openbitfun.testMobileUpdate": (data: unknown) => {
        const { force } = data as { force: boolean };
        forces.push(force);
        if (forces.length === 1) return DISABLED;
        if (!force) return { ...MANUAL, status: "paused" };
        return autoCheck ? MANUAL : { ...MANUAL, interactive: false };
      },
      "openbitfun.testRemoteInvoke": (data: unknown) => { remoteCalls.push(data); throw new Error("No connected computer"); },
    } },
  });
  await app.press("id:controller-local-about");
  await app.waitFor("Update checks are not configured");
  await app.waitFor("2.0.0");
  await app.press("id:about-jbots-update-check");
  await app.waitFor("id:about-jbots-update-link");
  await app.waitFor("2.0.1 · Build 17");
  await app.waitFor("id:about-jbots-update-time");
  await app.waitFor(MANUAL.notes!);
  expect(app.shows("id:about-jbots-update-download")).toBe(false);
  expect(app.shows("id:about-jbots-update-install")).toBe(false);
  expect(app.openedUrls()).not.toContain(URL);
  await app.press("id:about-jbots-update-link");
  expect(app.openedUrls()).toContain(URL);
  await app.setLifecycle("background");
  await app.setLifecycle("active");
  await app.waitFor("This update is paused");
  expect(app.shows("id:about-jbots-update-link")).toBe(false);
  expect(forces).toEqual([false, true, false]);
  await app.press("id:about-jbots-update-auto");
  await app.waitUntil(() => autoCheck === false);
  await app.setLifecycle("background");
  await app.setLifecycle("active");
  await app.waitUntil(() => preferenceReads === 3);
  await app.press("id:about-jbots-update-check");
  await app.waitFor("id:about-jbots-update-link");
  expect(app.shows("id:about-jbots-update-download")).toBe(false);
  expect(app.shows("id:about-jbots-update-install")).toBe(false);
  expect(forces).toEqual([false, true, false, true]);
  expect(remoteCalls).toEqual([]);
});

const DESKTOP_OFFER = { ...MANUAL, interactive: true, build: null, url: URL.replace("JBots.apk", "JBots.AppImage") };
const DESKTOP_READY = { ...DESKTOP_OFFER, status: "ready" } as const;
const DESKTOP_FAILURE = (error: string) => ({ ...DISABLED, status: "failed", error });

async function openDesktopUpdate(invoke: (command: string, args: unknown) => unknown, fleet = false) {
  return open("./fixtures/jbotsDesktopUpdatesApp.tsx", {
    width: 1280, height: 900, platform: "linux",
    host: { handlers: {
      "openbitfun.wireReady": () => JSON.stringify({
        version: "2.0.0", platform: "linux",
        ...(fleet ? { fleet: { protocol: 1, cursorState: {}, deviceId: "local-desktop" } } : {}),
      }),
      "openbitfun.wireInvoke": async (data: unknown) => {
        const { command, argsJson } = data as { command: string; argsJson: string };
        if (command === "get_system_info") return JSON.stringify({ platform: "linux" });
        return JSON.stringify(await invoke(command, JSON.parse(argsJson)) ?? null);
      },
    } },
  });
}

test("desktop Update now restores progress, waits for verified ready, then installs once and respects task protection", async () => {
  const calls: unknown[] = [];
  const args = { request: { jbotsUrl: DESKTOP_OFFER.url } };
  let snapshot: unknown = { jbotsUpdate: DESKTOP_OFFER };
  let finishDownload!: (value: unknown) => void;
  let blocked: string | null = "tasks";
  const app = await openDesktopUpdate((command, args) => {
    if (command === "get_pending_update") return snapshot;
    if (command === "download_update") {
      calls.push({ command, args });
      return new Promise(resolve => { finishDownload = resolve; });
    }
    if (command === "install_pending_update") {
      calls.push({ command, args });
      return { jbotsUpdate: blocked ? DESKTOP_FAILURE(blocked) : { ...DESKTOP_READY, status: "submitted" } };
    }
  });
  await app.press("Use Chinese");
  await app.press("id:open-about");
  await app.waitFor("立即更新");
  expect(app.shows("id:about-jbots-update-link")).toBe(false);
  expect(calls).toEqual([]);
  const downloading = app.press("id:about-update-action");
  await app.waitUntil(() => calls.length === 1);
  await app.waitFor("id:about-update-progress");
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 1, event: "openbitfun-update-progress", payload: { version: DESKTOP_OFFER.version, phase: "downloading", fraction: 0.42 } },
  ]));
  await app.waitFor("id:about-update-progress >> text:42%");
  snapshot = { jbotsUpdate: DESKTOP_OFFER, download: { version: DESKTOP_OFFER.version, phase: "verifying", fraction: 1 } };
  await app.setLifecycle("background");
  await app.setLifecycle("active");
  await app.waitFor("id:about-update-progress >> text:正在验证更新…");
  expect(app.shows("id:about-update-cancel")).toBe(false);
  expect(calls).toEqual([{ command: "download_update", args }]);
  snapshot = { jbotsUpdate: DESKTOP_READY, download: null, pending: { version: DESKTOP_READY.version } };
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 2, event: "openbitfun-update-ready", payload: { version: DESKTOP_READY.version } },
  ]));
  expect(calls).toEqual([{ command: "download_update", args }]);
  finishDownload({ jbotsUpdate: DESKTOP_READY });
  await downloading;
  await app.waitFor("本机仍有任务在运行或排队。请等待任务结束后重试安装。");
  expect(calls).toEqual([{ command: "download_update", args }, { command: "install_pending_update", args }]);
  blocked = "activity";
  await app.press("id:about-update-action");
  await app.waitFor("无法确认本机任务状态，已阻止安装。请稍后重试。");
  blocked = null;
  await app.press("id:about-update-action");
  await app.waitFor("安装请求已提交，请按系统提示操作。若已取消，请重新检查更新。");
  expect(app.shows("id:about-update-action")).toBe(false);
  expect(calls).toEqual([
    { command: "download_update", args },
    ...Array.from({ length: 3 }, () => ({ command: "install_pending_update", args })),
  ]);
  expect(app.openedUrls()).toEqual([]);
});

test("desktop cancels a download locally, waits for the result, and can retry", async () => {
  const cancellations: unknown[] = [];
  let downloads = 0;
  let installs = 0;
  let finishDownload!: (value: unknown) => void;
  const app = await openDesktopUpdate((command, args) => {
    if (command === "get_pending_update") return { jbotsUpdate: DESKTOP_OFFER };
    if (command === "download_update") {
      downloads++;
      if (downloads > 1) return { jbotsUpdate: DESKTOP_READY };
      return new Promise(resolve => { finishDownload = resolve; });
    }
    if (command === "cancel_app_update_download") {
      cancellations.push(args);
      if (cancellations.length === 1) throw new Error("Cancellation state is unavailable");
    }
    if (command === "install_pending_update") {
      installs++;
      return { jbotsUpdate: { ...DESKTOP_READY, status: "submitted" } };
    }
  });
  await app.press("id:open-about");
  await app.waitFor("id:about-update-action");
  const downloading = app.press("id:about-update-action");
  await app.waitUntil(() => downloads === 1);
  await app.waitFor("id:about-update-progress");
  expect(app.shows("id:about-update-cancel")).toBe(false);
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 1, event: "openbitfun-update-progress", payload: { version: DESKTOP_OFFER.version, phase: "downloading", fraction: 0.42 } },
  ]));
  await app.waitFor("id:about-update-cancel");
  await app.press("id:about-update-cancel");
  await app.waitFor("Cancellation state is unavailable");
  await app.waitFor("id:about-update-progress >> text:42%");
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 2, event: "openbitfun-update-progress", payload: { version: DESKTOP_OFFER.version, phase: "retrying", fraction: null } },
  ]));
  await app.waitFor("id:about-update-progress >> text:Retrying…");
  await app.press("id:about-update-cancel");
  await app.waitUntil(() => cancellations.length === 2);
  await app.waitFor("id:about-update-progress >> text:Cancelling…");
  expect(cancellations).toEqual([{ request: {} }, { request: {} }]);
  expect(app.enabled("id:about-update-cancel")).toBe(false);
  expect(app.shows("id:about-update-progress")).toBe(true);
  expect(app.shows("id:about-update-action")).toBe(false);
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 3, event: "openbitfun-update-failed", payload: { version: DESKTOP_OFFER.version, error: "cancelled" } },
  ]));
  finishDownload({ jbotsUpdate: DESKTOP_FAILURE("cancelled") });
  await downloading;
  await app.waitFor("The download was canceled. You can download it again.");
  await app.waitFor("id:about-update-action");
  expect(app.shows("id:about-update-progress")).toBe(false);
  expect(app.shows("id:about-update-cancel")).toBe(false);
  expect(installs).toBe(0);
  await app.press("id:about-update-action");
  await app.waitFor("Installation requested. Follow the system prompts. If canceled, check for updates again.");
  expect(downloads).toBe(2);
  expect(installs).toBe(1);
});

for (const cancelFails of [false, true]) {
  test(`desktop never auto-installs when cancellation ${cancelFails ? "fails" : "arrives too late"}`, async () => {
    let downloads = 0;
    let cancellations = 0;
    let installs = 0;
    let finishDownload!: (value: unknown) => void;
    let snapshot = { jbotsUpdate: DESKTOP_OFFER, pending: null as { version: string | null } | null, download: null };
    const app = await openDesktopUpdate(command => {
      if (command === "get_pending_update") return snapshot;
      if (command === "download_update") {
        downloads++;
        return new Promise(resolve => { finishDownload = resolve; });
      }
      if (command === "cancel_app_update_download") {
        cancellations++;
        if (cancelFails) throw new Error("Cancellation state is unavailable");
      }
      if (command === "install_pending_update") {
        installs++;
        return { jbotsUpdate: { ...DESKTOP_READY, status: "submitted" } };
      }
    });
    await app.press("id:open-about");
    await app.waitFor("id:about-update-action");
    const downloading = app.press("id:about-update-action");
    await app.waitUntil(() => downloads === 1);
    await app.host.send("openbitfun.wireEvents", JSON.stringify([
      { seq: 1, event: "openbitfun-update-progress", payload: { version: DESKTOP_OFFER.version, phase: "downloading", fraction: 0.42 } },
    ]));
    await app.waitFor("id:about-update-cancel");
    await app.press("id:about-update-cancel");
    if (cancelFails) await app.waitFor("Cancellation state is unavailable");
    snapshot = { jbotsUpdate: DESKTOP_READY, pending: { version: DESKTOP_READY.version }, download: null };
    finishDownload({ jbotsUpdate: DESKTOP_READY });
    await downloading;
    await app.waitFor("id:about-update-action");
    expect(cancellations).toBe(1);
    expect(downloads).toBe(1);
    expect(installs).toBe(0);
    await app.press("id:about-close");
    await app.press("id:open-about");
    await app.press("id:about-update-action");
    await app.waitFor("Installation requested. Follow the system prompts. If canceled, check for updates again.");
    expect(installs).toBe(1);
  });
}

test("desktop coalesces recovery reads, drops stale progress and ignores remote events", async () => {
  let reads = 0;
  let installs = 0;
  let fleetPolling = false;
  let finishRead!: (value: unknown) => void;
  const progress = { version: DESKTOP_OFFER.version, phase: "verifying", fraction: 1 };
  const app = await openDesktopUpdate(command => {
    if (command === "fleet_events") {
      fleetPolling = true;
      return new Promise(() => undefined);
    }
    if (command === "get_pending_update") {
      if (++reads === 1) return { jbotsUpdate: DESKTOP_OFFER, pending: null, download: null };
      if (reads === 2) return new Promise(resolve => { finishRead = resolve; });
      if (reads === 3) return { jbotsUpdate: DESKTOP_OFFER, pending: null, download: progress };
      return { jbotsUpdate: null, pending: null, download: null };
    }
    if (command === "install_pending_update") installs++;
  }, true);
  await app.press("id:open-about");
  await app.waitFor("id:about-update-action");
  expect(fleetPolling).toBe(true);
  // Let open() settle before holding a reply. Sending events also waits for the app to settle.
  const recovering = app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 1, event: "openbitfun-update-ready", payload: { version: DESKTOP_READY.version } },
    { seq: 2, event: "backend://events-dropped", payload: null },
  ]));
  await app.waitUntil(() => reads >= 2);
  const readsWhilePending = reads;
  finishRead({ jbotsUpdate: DESKTOP_READY, pending: { version: DESKTOP_READY.version }, download: null });
  await recovering;
  expect(readsWhilePending).toBe(2);
  await app.waitFor("id:about-update-progress");
  expect(reads).toBe(3);
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 3, event: "openbitfun-update-progress", payload: { ...progress, phase: "downloading", fraction: 0.2 } },
    { seq: 4, origin: "remote-device", event: "openbitfun-update-failed", payload: { version: progress.version, error: "cancelled" } },
    { seq: 5, origin: "remote-device", event: "backend://events-dropped", payload: null },
  ]));
  expect(app.shows("id:about-update-cancel")).toBe(false);
  expect(app.shows("id:about-update-progress")).toBe(true);
  expect(reads).toBe(3);
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 6, event: "backend://events-dropped", payload: null },
  ]));
  await app.waitFor("No update result available");
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 7, event: "openbitfun-update-progress", payload: progress },
  ]));
  expect(app.shows("id:about-update-progress")).toBe(false);
  expect(app.shows("id:about-update-action")).toBe(false);
  expect(reads).toBe(4);
  expect(installs).toBe(0);
});

test("desktop restores pending install restrictions without submitting an install", async () => {
  let installs = 0;
  let snapshot: unknown = {
    jbotsUpdate: DESKTOP_READY, pending: { version: DESKTOP_READY.version, rebootRequired: true }, download: null,
  };
  const app = await openDesktopUpdate(command => {
    if (command === "get_pending_update") return snapshot;
    if (command === "install_pending_update") {
      installs++;
      return { jbotsUpdate: { ...DESKTOP_READY, status: "submitted" } };
    }
  });
  await app.press("id:open-about");
  await app.waitFor("id:about-update-error");
  await app.waitFor("id:about-update-panel >> text:Restart Windows before checking for updates again.");
  expect(app.shows("id:about-update-action")).toBe(false);
  expect(app.enabled("id:about-jbots-update-check")).toBe(false);
  expect(installs).toBe(0);
  snapshot = {
    jbotsUpdate: { ...DESKTOP_READY, interactive: false },
    pending: { version: DESKTOP_READY.version, installError: "repair" }, download: null,
  };
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 1, event: "openbitfun-update-ready", payload: { version: DESKTOP_READY.version } },
  ]));
  await app.waitFor("Installation did not finish. Repair JBots with the official installer.");
  expect(app.shows("id:about-update-action")).toBe(false);
  snapshot = { jbotsUpdate: DESKTOP_READY, pending: { version: "3.0.0", rebootRequired: true }, download: null };
  await app.setLifecycle("background");
  await app.setLifecycle("active");
  await app.waitFor("id:about-update-action");
  await app.press("id:about-update-action");
  await app.waitFor("Installation requested. Follow the system prompts. If canceled, check for updates again.");
  expect(installs).toBe(1);
});

test("desktop restores a ready package without restarting and reports local check and download failures in Chinese", async () => {
  let downloads = 0;
  let installs = 0;
  let checks = 0;
  let snapshot: unknown = { jbotsUpdate: DESKTOP_OFFER, download: { version: DESKTOP_OFFER.version, phase: "verifying", fraction: 1 } };
  const app = await openDesktopUpdate(command => {
    if (command === "get_pending_update") return snapshot;
    if (command === "install_pending_update") installs++;
    if (command === "check_for_updates") return { jbotsUpdate: ++checks === 1 ? DESKTOP_FAILURE("installed") : DESKTOP_OFFER };
    if (command === "download_update") {
      downloads++;
      return { jbotsUpdate: downloads === 1 ? DESKTOP_FAILURE("package") : { ...DESKTOP_READY, version: "3.0.0" } };
    }
  });
  await app.press("Use Chinese");
  await app.press("id:open-about");
  await app.waitFor("id:about-update-progress >> text:正在验证更新…");
  snapshot = { jbotsUpdate: DESKTOP_READY, download: null, pending: { version: DESKTOP_READY.version } };
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 1, event: "backend://events-dropped", payload: { reason: "backend_restarted" } },
  ]));
  await app.waitFor("更新已就绪");
  expect(installs).toBe(0);
  await app.press("id:about-jbots-update-check");
  await app.waitFor("本机检查失败：无法识别当前 JBots 安装类型或版本。");
  await app.press("id:about-jbots-update-check");
  await app.waitFor("立即更新");
  await app.press("id:about-update-action");
  await app.waitFor("安装包校验失败或安装包不可用。");
  await app.press("id:about-update-action");
  await app.waitFor("更新信息已变更，请重新检查更新。");
  expect(downloads).toBe(2);
  expect(installs).toBe(0);
});

test("manual-only desktop packages can cancel a restored download and still require manual installation", async () => {
  const offer = { ...MANUAL, interactive: false, build: null, url: URL.replace("JBots.apk", "JBots.dmg") };
  let progress: { version: string | null; phase: string; fraction: number } | null =
    { version: offer.version, phase: "downloading", fraction: 0.42 };
  let cancellations = 0;
  const app = await open("./fixtures/jbotsDesktopUpdatesApp.tsx", {
    width: 1280, height: 900, platform: "macos",
    host: { handlers: {
      "openbitfun.wireReady": () => JSON.stringify({ version: "2.0.0", platform: "macos" }),
      "openbitfun.wireInvoke": (data: unknown) => {
        const { command } = data as { command: string };
        if (command === "get_pending_update") return JSON.stringify({ jbotsUpdate: offer, download: progress });
        if (command === "cancel_app_update_download") cancellations++;
        if (command === "download_update") return JSON.stringify({ jbotsUpdate: { ...offer, status: "saved" } });
        return JSON.stringify(null);
      },
    } },
  });
  await app.press("id:open-about");
  await app.waitFor("id:about-update-cancel");
  await app.press("id:about-update-cancel");
  await app.waitUntil(() => cancellations === 1);
  progress = null;
  await app.host.send("openbitfun.wireEvents", JSON.stringify([
    { seq: 1, event: "openbitfun-update-failed", payload: { version: offer.version, error: "cancelled" } },
  ]));
  await app.waitFor("The download was canceled. You can download it again.");
  await app.waitFor("id:about-jbots-update-download");
  await app.press("id:about-jbots-update-download");
  await app.waitFor("Package downloaded and verified. Install it manually.");
  expect(app.shows("id:about-jbots-update-install")).toBe(false);
  expect(app.shows("id:about-jbots-update-download")).toBe(false);
  expect(app.shows("id:about-jbots-update-link")).toBe(true);
});

test("signed-out Android retries a failed download and requires explicit confirmation on return from settings", async () => {
  const requests: unknown[] = [];
  const remote: unknown[] = [];
  let checks = 0;
  const app = await open("./fixtures/jbotsMobileUpdatesApp.tsx", {
    width: 390, height: 844, platform: "android",
    host: { handlers: {
      "openbitfun.testGetAutoCheck": () => true,
      "openbitfun.testMobileUpdate": () => { checks++; return { ...MANUAL, interactive: true }; },
      "openbitfun.testMobilePrepare": (data: unknown) => {
        requests.push(data);
        return { ...MANUAL, interactive: true, status: ["failed", "ready", "permission", "submitted"][requests.length - 1] };
      },
      "openbitfun.testRemoteInvoke": (data: unknown) => { remote.push(data); throw new Error("No connected computer"); },
    } },
  });
  await app.press("id:controller-local-about");
  await app.waitFor("id:about-jbots-update-download");
  expect(requests).toEqual([]);
  await app.press("id:about-jbots-update-download");
  await app.waitFor("Update failed. Retry to check for updates again.");
  expect(app.shows("id:about-jbots-update-install")).toBe(false);
  await app.press("id:about-jbots-update-check");
  await app.waitFor("id:about-jbots-update-download");
  await app.press("id:about-jbots-update-download");
  await app.waitFor("id:about-jbots-update-install");
  await app.press("id:about-jbots-update-install");
  await app.waitFor("Allow installation from this source in system settings, then return and confirm again.");
  await app.setLifecycle("background");
  await app.setLifecycle("active");
  await app.waitFor("id:about-jbots-update-install");
  expect(requests.length).toBe(3);
  await app.press("id:about-jbots-update-install");
  await app.waitFor("Installation requested. Follow the system prompts. If canceled, check for updates again.");
  expect(checks).toBe(2);
  expect(requests).toEqual([false, false, true, true].map(install => ({ url: URL, install })));
  expect(remote).toEqual([]);
});

test("only actionable reports with a canonical JBots release asset can open a link", () => {
  for (const status of ["manual", "ready", "permission", "saved"] as const) {
    expect(jbotsManualUpdateUrl({ ...MANUAL, status })).toBe(URL);
  }
  for (const status of ["disabled", "current", "paused", "outsideRollout", "failed", "busy", "submitted"] as const) {
    expect(jbotsManualUpdateUrl({ ...MANUAL, status })).toBe("");
  }
  for (const url of [null, "javascript:alert(1)", URL.replace("https:", "http:"),
    URL.replace("github.com", "github.com.evil.test"), URL.replace("github.com", "user@github.com"),
    URL.replace("coo0/Jbots", "GCWing/OpenBitFun"), URL.replace("JBots.apk", "%2e%2e"),
    `${URL}?next=x`, `${URL}#x`, `${URL}\n`]) {
    expect(jbotsManualUpdateUrl({ ...MANUAL, url })).toBe("");
  }
});