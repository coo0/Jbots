import { expect, open, test } from "nsh/test";
import type { JbotsDesktopDownload, JbotsUpdateReport } from "../src/jbots/shared/product/localUpdates";
import { createBackend } from "./support";

const VERSION = "2.0.2";
const OFFER: JbotsUpdateReport = {
  status: "manual", interactive: true, version: VERSION, build: null,
  url: `https://github.com/coo0/Jbots/releases/download/jbots-v${VERSION}/JBots.AppImage`,
  checkedAt: 1_700_000_000, notes: null, error: null,
};
const CURRENT: JbotsUpdateReport = { ...OFFER, status: "current", interactive: false, version: null, url: null };
const READY: JbotsUpdateReport = { ...OFFER, status: "ready" };
const updateRequest = { request: { jbotsUrl: OFFER.url } };

type UpdateCommand = "check_for_updates" | "get_pending_update" | "download_update" | "install_pending_update";
type Snapshot = {
  jbotsUpdate: JbotsUpdateReport;
  download?: JbotsDesktopDownload | null;
  pending?: { version: string; rebootRequired?: boolean; installError?: string } | null;
};

async function openDesktop(initial: Snapshot, language = "en-US") {
  const backend = createBackend({ configs: { app: { language } } });
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  const replies: Partial<Record<UpdateCommand, () => unknown>> = {};
  let snapshot = initial;
  let seq = 0;
  const app = await open("./fixtures/jbotsNativeSidebarUpdatesApp.tsx", {
    width: 1440, height: 900, platform: "linux",
    host: { handlers: {
      "openbitfun.wireReady": () => JSON.stringify({ version: "2.0.1", platform: "linux" }),
      "openbitfun.wireInvoke": async (data: unknown) => {
        const { command, argsJson } = data as { command: string; argsJson: string };
        const args = JSON.parse(argsJson) as Record<string, unknown>;
        calls.push({ command, args });
        if (command === "get_pending_update") return JSON.stringify(snapshot);
        const answer = replies[command as UpdateCommand];
        if (answer) return JSON.stringify(await answer());
        if (command === "get_system_info") return JSON.stringify({ platform: "linux" });
        const keys = Object.keys(args);
        const structured = keys.length === 0 || (keys.length === 1 && keys[0] === "request");
        const reply = backend.handlers["openbitfun.invoke"](
          structured ? { action: command, request: args.request ?? null } : { action: command, raw: args },
        ) as
          { ok: boolean; value?: unknown; error?: string };
        if (!reply.ok) throw new Error(reply.error ?? `${command} failed`);
        return JSON.stringify(reply.value ?? null);
      },
    } },
  });
  await app.waitFor("label:account-row");
  return {
    app, replies,
    requests: (command: UpdateCommand) => calls.filter(call => call.command === command).map(call => call.args),
    assertNoFleetUpdate: () => {
      expect(calls.filter(call => call.command === "fleet_call" && JSON.stringify(call.args)
        .match(/check_for_updates|get_pending_update|download_update|install_pending_update/))).toEqual([]);
      expect(app.openedUrls()).toEqual([]);
    },
    send: (event: string, payload: unknown) => app.host.send("openbitfun.wireEvents", JSON.stringify([
      { seq: ++seq, event, payload },
    ])),
    setSnapshot: (next: Snapshot) => { snapshot = next; },
    openAbout: async () => {
      await app.press("label:account-row");
      await app.press("label:footer-about");
      await app.waitFor("id:about-jbots-update");
    },
  };
}

test("JBots Chinese sidebar shows 更新, download percentage and 重启", async () => {
  const { app, send, setSnapshot, requests } = await openDesktop({ jbotsUpdate: OFFER }, "zh-CN");
  await app.waitFor("id:account-update-download >> text:更新");
  setSnapshot({ jbotsUpdate: OFFER, download: { version: VERSION, phase: "retrying", fraction: null } });
  await send("backend://events-dropped", null);
  await app.waitFor("id:app-update-progress >> text:重试中…");
  await send("openbitfun-update-progress", { version: VERSION, phase: "downloading", fraction: 0 });
  await app.waitFor("id:app-update-progress >> text:0%");
  await send("openbitfun-update-progress", { version: VERSION, phase: "downloading", fraction: 0.42 });
  await app.waitFor("id:app-update-progress >> text:42%");
  setSnapshot({ jbotsUpdate: READY, pending: { version: VERSION } });
  await send("openbitfun-update-ready", { version: VERSION });
  await app.waitFor("id:account-update-restart >> text:重启");
  expect(requests("install_pending_update")).toEqual([]);
});

test("JBots sidebar Update starts one local download and shares live progress with About and the account menu", async () => {
  const desktop = await openDesktop({ jbotsUpdate: OFFER });
  const { app, replies, requests, send, openAbout } = desktop;
  let finish!: (value: { jbotsUpdate: JbotsUpdateReport }) => void;
  const download = new Promise<{ jbotsUpdate: JbotsUpdateReport }>(resolve => { finish = resolve; });
  replies.download_update = () => download;
  await app.waitFor("id:account-update-download >> text:Update");
  expect(requests("download_update")).toEqual([]);
  expect(requests("get_pending_update")).toContainEqual({ request: { includeDownload: true } });

  const click = app.press("id:account-update-download");
  await app.waitUntil(() => requests("download_update").length === 1);
  await app.waitFor("id:app-update-progress >> text:Connecting…");
  await send("openbitfun-update-progress", { version: VERSION, phase: "downloading", fraction: null });
  await app.waitFor("id:app-update-progress >> text:Connecting…");
  await send("openbitfun-update-progress", { version: VERSION, phase: "downloading", fraction: 0 });
  await app.waitFor("id:app-update-progress >> text:0%");
  await send("openbitfun-update-progress", { version: VERSION, phase: "downloading", fraction: 0.42 });
  await app.waitFor("id:app-update-progress >> text:42%");
  await app.waitFor("id:account-update-download", { state: "gone" });
  await app.press("label:account-row");
  // The sidebar capsule also has this accessible name; select only the menu item.
  const menuProgress = "role:menuitem[Downloading update… 42%]";
  await app.waitFor(menuProgress);
  expect(app.enabled(menuProgress)).toBe(false);
  expect(app.shows("label:footer-update-check")).toBe(false);
  await app.press("label:footer-about");
  await app.waitFor("id:about-update-progress >> text:42%");
  await send("openbitfun-update-progress", { version: VERSION, phase: "retrying", fraction: null });
  await app.waitFor("id:about-update-progress >> text:Retrying…");
  await app.waitFor("id:about-update-cancel");
  await send("openbitfun-update-progress", { version: VERSION, phase: "downloading", fraction: 0.12 });
  await app.waitFor("id:about-update-progress >> text:12%");
  await send("openbitfun-update-progress", { version: VERSION, phase: "verifying", fraction: 1 });
  await app.waitFor("id:about-update-progress >> text:Verifying update…");
  await app.waitFor("id:about-update-cancel", { state: "gone" });
  await app.press("id:about-close");
  await app.waitFor("id:app-update-progress >> text:Verifying update…");
  await app.press("label:toggle-drawer");
  await app.waitFor("label:app-update-progress-notice >> text:Verifying update…");
  await app.press("label:toggle-drawer");

  const failure = { ...OFFER, status: "failed", error: "package" } as const;
  await send("openbitfun-update-failed", { version: VERSION, error: failure.error });
  finish({ jbotsUpdate: failure });
  await click;
  await app.waitFor("id:app-update-progress", { state: "gone" });
  await app.waitFor("id:account-update-download");
  await openAbout();
  await app.waitFor("id:about-update-error");
  await app.waitFor("id:about-update-panel >> text:The update package is unavailable or failed verification.");
  expect(requests("download_update")).toEqual([updateRequest]);
  expect(requests("install_pending_update")).toEqual([]);
  desktop.assertNoFleetUpdate();
});

test("JBots restores a verified update as pending restart without installing on discovery", async () => {
  const desktop = await openDesktop({ jbotsUpdate: READY, pending: { version: VERSION } });
  const { app, requests, replies, setSnapshot } = desktop;
  await app.waitFor("id:account-update-restart >> text:Restart");
  expect(app.shows("id:account-update-download")).toBe(false);
  expect(app.shows("id:app-update-progress")).toBe(false);
  await app.press("label:account-row");
  await app.waitFor("label:footer-update-install");
  await app.press("label:footer-about");
  await app.waitFor("id:about-jbots-update");
  await app.waitFor("id:about-update-panel >> text:Ready to install");
  await app.waitFor(`id:about-update-panel >> text:${VERSION}`);
  expect(requests("download_update")).toEqual([]);
  expect(requests("install_pending_update")).toEqual([]);
  let finishInstall!: (reply: Snapshot) => void;
  replies.install_pending_update = () => new Promise(resolve => { finishInstall = resolve; });
  await app.press("id:about-close");
  const installing = app.press("id:account-update-restart");
  await app.waitUntil(() => requests("install_pending_update").length === 1);
  await app.waitFor("id:app-update-progress >> text:Installing update…");
  await desktop.openAbout();
  await app.waitFor("id:about-update-progress >> text:Installing update…");
  const jbotsUpdate = { ...READY, status: "submitted" } as const;
  setSnapshot({ jbotsUpdate });
  finishInstall({ jbotsUpdate });
  await installing;
  await app.waitFor("id:account-update-restart", { state: "gone" });
  expect(requests("install_pending_update")).toEqual([updateRequest]);
  desktop.assertNoFleetUpdate();
});

test("JBots account-menu checks share current and failed results with About without offering a download", async () => {
  const desktop = await openDesktop({ jbotsUpdate: CURRENT });
  const { app, replies, requests, setSnapshot } = desktop;
  let result = CURRENT;
  replies.check_for_updates = () => {
    setSnapshot({ jbotsUpdate: result });
    return { jbotsUpdate: result };
  };
  await app.press("label:account-row");
  await app.press("label:footer-update-check");
  await app.waitFor("label:Up to date");
  await app.press("label:Up to date >> id:toast-dismiss");
  await app.waitFor("label:Up to date", { state: "gone" });
  expect(requests("check_for_updates")).toEqual([{ request: {} }]);
  expect(app.shows("id:account-update-download")).toBe(false);
  expect(app.shows("id:account-update-restart")).toBe(false);

  result = { ...CURRENT, status: "failed", error: "network" };
  await app.press("label:account-row");
  await app.press("label:footer-update-check");
  await app.waitUntil(() => requests("check_for_updates").length === 2);
  await desktop.openAbout();
  // The status and error IDs are on Text nodes, not containers.
  await app.waitFor("id:about-jbots-update-status");
  await app.waitFor("id:about-jbots-update >> text:Update failed. Retry to check for updates again.");
  await app.waitFor("id:about-jbots-update-error");
  await app.waitFor("id:about-update-panel >> text:Could not reach the update server. Check your connection and try again.");
  expect(app.shows("id:about-update-action")).toBe(false);
  expect(app.shows("id:account-update-download")).toBe(false);
  expect(app.shows("id:account-update-restart")).toBe(false);

  result = CURRENT;
  await app.press("id:about-jbots-update-check");
  await app.waitFor("id:about-jbots-update >> text:Up to date");
  await app.waitFor("id:about-jbots-update-error", { state: "gone" });
  expect(requests("check_for_updates")).toEqual([{ request: {} }, { request: {} }, { request: {} }]);
  expect(requests("download_update")).toEqual([]);
  expect(requests("install_pending_update")).toEqual([]);
  desktop.assertNoFleetUpdate();
});

test("JBots preserves a verified update after failed network checks and clears it after a successful check", async () => {
  const desktop = await openDesktop({ jbotsUpdate: READY, pending: { version: VERSION } });
  const { app, replies, requests, send, setSnapshot } = desktop;
  await app.waitFor("id:account-update-restart >> text:Restart");
  const offline = { jbotsUpdate: { ...CURRENT, status: "failed", error: "network" } } as const;
  replies.check_for_updates = () => offline;
  await app.press("label:account-row");
  // Ready normally offers installation in the menu; About still allows a forced check.
  await app.press("label:footer-about");
  await app.waitFor("id:about-jbots-update-check");
  await app.press("id:about-jbots-update-check");
  await app.waitFor("id:about-update-panel >> text:Could not reach the update server. Check your connection and try again.");
  setSnapshot(offline);
  await send("update://availability", null);
  await app.waitFor("id:about-update-panel >> text:Ready to install");
  await app.waitFor("id:about-update-action");
  await app.waitFor("id:about-jbots-update-check >> text:Retry");
  await app.press("id:about-close");
  await app.press("label:toggle-drawer");
  await app.waitFor("label:app-update-ready-notice");
  await app.waitFor("label:app-update-error-notice");
  await app.press("label:toggle-drawer");
  await desktop.openAbout();
  replies.check_for_updates = () => {
    setSnapshot({ jbotsUpdate: CURRENT });
    return { jbotsUpdate: CURRENT };
  };
  await app.press("id:about-jbots-update-check");
  await app.waitFor("id:about-jbots-update >> text:Up to date");
  await app.waitFor("id:about-update-error", { state: "gone" });
  expect(app.shows("id:about-update-action")).toBe(false);
  expect(requests("install_pending_update")).toEqual([]);
});
