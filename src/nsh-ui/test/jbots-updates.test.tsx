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

test("desktop requires an explicit download and another confirmation after Later, even after a background snapshot", async () => {
  const calls: unknown[] = [];
  const offer = { ...MANUAL, interactive: true, build: null, url: URL.replace("JBots.apk", "JBots.AppImage") };
  const app = await open("./fixtures/jbotsDesktopUpdatesApp.tsx", {
    width: 1280, height: 900, platform: "linux",
    host: { handlers: {
      "openbitfun.wireReady": () => JSON.stringify({ version: "2.0.0", platform: "linux" }),
      "openbitfun.wireInvoke": (data: unknown) => {
        const { command, argsJson } = data as { command: string; argsJson: string };
        if (command === "get_system_info") return JSON.stringify({ platform: "linux" });
        if (command === "get_pending_update") return JSON.stringify({ jbotsUpdate: offer });
        if (command === "get_app_version") return JSON.stringify("2.0.0");
        if (command === "host_shell_attach") return JSON.stringify(null);
        calls.push({ command, args: JSON.parse(argsJson) });
        return JSON.stringify({ jbotsUpdate: { ...offer, status: command === "download_update" ? "ready" : "submitted" } });
      },
    } },
  });
  await app.press("id:open-about");
  await app.waitFor("id:about-jbots-update-download");
  expect(app.shows("id:about-jbots-update-install")).toBe(false);
  expect(calls).toEqual([]);
  await app.press("id:about-jbots-update-download");
  await app.waitFor("id:about-jbots-update-install");
  await app.press("id:about-jbots-update-later");
  await app.setLifecycle("background");
  await app.setLifecycle("active");
  await app.press("id:open-about");
  await app.waitFor("id:about-jbots-update-install");
  const args = { request: { jbotsUrl: offer.url } };
  expect(calls).toEqual([{ command: "download_update", args }]);
  await app.press("id:about-jbots-update-install");
  await app.waitFor("Installation requested. Follow the system prompts. If canceled, check for updates again.");
  expect(calls).toEqual([{ command: "download_update", args }, { command: "install_pending_update", args }]);
  expect(app.shows("id:about-jbots-update-install")).toBe(false);
});

test("manual-only desktop packages keep a download link without exposing installation", async () => {
  const offer = { ...MANUAL, interactive: false, build: null, url: URL.replace("JBots.apk", "JBots.dmg") };
  const app = await open("./fixtures/jbotsDesktopUpdatesApp.tsx", {
    width: 1280, height: 900, platform: "macos",
    host: { handlers: {
      "openbitfun.wireReady": () => JSON.stringify({ version: "2.0.0", platform: "macos" }),
      "openbitfun.wireInvoke": (data: unknown) => {
        const { command } = data as { command: string };
        if (command === "get_pending_update") return JSON.stringify({ jbotsUpdate: offer });
        if (command === "download_update") return JSON.stringify({ jbotsUpdate: { ...offer, status: "saved" } });
        return JSON.stringify(null);
      },
    } },
  });
  await app.press("id:open-about");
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