import { expect, open, test } from "nsh/test";
import { nasFailureText } from "../../../src/jbots/mobile/controller/nasPresentation";
import { currentLocale, followsDeviceLanguage, localizeHostError, setAppLocale, installDeviceLanguages, loadAppLocale, refreshDeviceLocale, syncLocaleFromHost, tr, trForLocale } from "../../../src/i18n";
import { controllerPort, installControllerPort, ControllerError, type ControllerPort } from "../../../src/controller/controllerPort";
import {
  bindControllerNas, controllerBusy, controllerFailure, controllerPhase, createIdleConnection, nasDisplayConnection,
  nasRecoveryFailure, recoverControllerNasIdentity, controllerAccount, nasInventory, refreshNasInventory, renameNasDevice, nasInventoryFailed,
} from "../../../src/controller/controllerStore";

test("phone language follows Android, not a connected host or stored app locale", async () => {
  const previous = currentLocale();
  let languages = ["zh-Hans-CN", "en-US"];
  try {
    installDeviceLanguages(() => languages);
    expect(followsDeviceLanguage()).toBe(true);
    expect(await setAppLocale("en-US")).toBe(false);
    syncLocaleFromHost("en-US");
    expect(await loadAppLocale({ forceHost: true })).toBe("zh-CN");
    languages = ["zh-Hant-HK"];
    refreshDeviceLocale();
    expect(currentLocale()).toBe("zh-TW");
    languages = ["en-GB"];
    expect(await loadAppLocale()).toBe("en-US");
    languages = ["de-DE"];
    expect(await loadAppLocale()).toBe("zh-CN");
  } finally {
    installDeviceLanguages(undefined);
    syncLocaleFromHost(previous);
  }
});

test("phone settings, device, attachment, chart and connection notices are localized", () => {
  const previous = currentLocale();
  try {
    for (const locale of ["zh-CN", "zh-TW"] as const) {
      syncLocaleFromHost(locale);
      for (const key of ["settings.opt.debug", "devices.botToken", "phone.ssh.host", "phone.scene.settings.followDeviceLanguage",
        "phone.file.shareTooLarge", "phone.chart.critical", "phone.ui.renameFailed", "phone.chat.invalidReviewFile"] as const) {
        expect(/[\u3400-\u9fff]/.test(tr(key))).toBe(true);
      }
      expect(localizeHostError(new Error("Invalid whiteboard document"))).toBe(tr("phone.board.invalid"));
      expect(localizeHostError("The backend stopped")).toBe(tr("controller.nasDisconnected"));
      expect(localizeHostError("No device answered")).toBe(tr("error.peerOffline"));
    }
  } finally {
    syncLocaleFromHost(previous);
  }
});

test("NAS sign-in and device selection use the current language and new port", async () => {
  const previous = currentLocale();
  const idle = createIdleConnection();
  try {
    for (const [locale, expected] of [
      ["zh-CN", "请先选择一台设备。"], ["zh-TW", "請先選擇一台裝置。"], ["en-US", "Pick a device first"],
    ] as const) {
      syncLocaleFromHost(locale);
      expect(await idle.invoke().catch((error: Error) => error.message)).toBe(expected);
      expect(tr("controller.nasAddressHint").includes("35730")).toBe(true);
      expect(tr("controller.nasAddressError").includes("192.168.1.10:35730")).toBe(true);
    }
  } finally {
    syncLocaleFromHost(previous);
  }
});

test("NAS failover hides raw transport diagnostics without replaying commands or hiding business errors", async () => {
  let state: "failed" | "reconnecting" | "connected" = "failed";
  let device = "first";
  let calls = 0;
  const businessError = new Error("owner refusal");
  const connection = nasDisplayConnection({
    ...createIdleConnection(),
    get deviceId() { return device; },
    close() {},
    state: () => state,
    error: () => "private connection detail",
    invoke: async () => {
      calls++;
      throw state === "connected" ? businessError : new Error("entry_lost: private connection detail");
    },
  });
  expect(connection.error()).toBe(tr("controller.nasDisconnected"));
  state = "reconnecting";
  expect(connection.error()).toBe(tr("shell.backend.reconnecting"));
  const lost = await connection.invoke("test", undefined).catch((error: Error) => error.message);
  expect(lost).toBe(`entry_lost: ${tr("controller.nasOutcomeUnknown")}`);
  expect(calls).toBe(1);
  state = "connected";
  device = "second";
  expect(connection.deviceId).toBe("second");
  expect(connection.error()).toBe("");
  expect(await connection.invoke("test", undefined).catch(error => error)).toBe(businessError);
});

test("NAS secure storage failures show the same safe stage codes in every locale", () => {
  const stages = [
    ["nas_vm", "S01", "controller.nasStorageVm"],
    ["nas_read", "S02", "controller.nasStorageRead"],
    ["nas_format", "S03", "controller.nasStorageFormat"],
    ["nas_open", "S04", "controller.nasStorageOpen"],
    ["nas_missing_key", "S04A", "controller.nasMissingKey"],
    ["nas_bad_tag", "S04B", "controller.nasBadTag"],
    ["nas_invalidated", "S04C", "controller.nasInvalidated"],
    ["nas_key_read", "S04D", "controller.nasKeyRead"],
    ["nas_decrypt_init", "S04E", "controller.nasDecryptInit"],
    ["nas_decrypt_final", "S04F", "controller.nasDecryptFinal"],
    ["nas_key", "S05", "controller.nasStorageKey"],
    ["nas_seal", "S06", "controller.nasStorageSeal"],
    ["nas_verify", "S07", "controller.nasStorageVerify"],
    ["nas_write", "S08", "controller.nasStorageWrite"],
    ["nas_archive", "S08A", "controller.nasStorageArchive"],
    ["nas_replace", "S08B", "controller.nasStorageReplace"],
    ["nas_reload", "S08C", "controller.nasStorageReload"],
    ["nas_denied", "S08D", "controller.nasStorageDenied"],
    ["nas_full", "S08E", "controller.nasStorageFull"],
  ] as const;
  for (const [detail, stage, key] of stages) {
    const text = nasFailureText({ code: "unavailable", message: "private diagnostic", retryAfterSeconds: null, detail });
    expect(text).toBe(tr(key));
    expect(text.includes("private diagnostic")).toBe(false);
    for (const locale of ["zh-CN", "zh-TW", "en-US"] as const) {
      expect(trForLocale(locale, key).startsWith(`${stage} `)).toBe(true);
    }
  }
});

test("NAS recovery requires a current S04A–C confirmation and never signs in or revokes", async () => {
  const previous = { port: controllerPort(), phase: controllerPhase(), failure: controllerFailure(), busy: controllerBusy() };
  let recoveries = 0;
  let otherCalls = 0;
  const unexpected = async (): Promise<never> => {
    otherCalls++;
    throw new Error("Unexpected controller call");
  };
  const port: ControllerPort = {
    kind: "native", bindNas: unexpected, restore: unexpected, requestCode: unexpected,
    verifyCode: unexpected, signOut: unexpected, listDevices: unexpected, connect: unexpected,
  };
  const error = (detail: string) => new ControllerError("unavailable", "private diagnostic", null, detail);
  try {
    controllerPhase.set("email");
    controllerBusy.set(false);
    controllerFailure.set(error("nas_missing_key"));
    installControllerPort(port);
    expect(nasRecoveryFailure()).toBe(null);
    installControllerPort({ ...port, recoverNasIdentity: async () => { recoveries++; } });
    for (const detail of ["nas_open", "nas_key_read", "nas_decrypt_init", "nas_decrypt_final", "nas_storage", "nas_unknown"]) {
      const reason = error(detail);
      controllerFailure.set(reason);
      expect(nasRecoveryFailure()).toBe(null);
      await recoverControllerNasIdentity(reason);
    }
    for (const detail of ["nas_missing_key", "nas_bad_tag", "nas_invalidated"]) {
      const reason = error(detail);
      controllerFailure.set(reason);
      expect(nasRecoveryFailure()).toBe(reason);
      await recoverControllerNasIdentity(error(detail)); // Stale confirmation, same detail.
    }
    expect(recoveries).toBe(0);
    const confirmed = nasRecoveryFailure()!;
    await bindControllerNas("nas.example", "test-password");
    const pending = recoverControllerNasIdentity(confirmed);
    await recoverControllerNasIdentity(confirmed);
    await pending;
    expect(recoveries).toBe(1);
    expect(controllerPhase()).toBe("email");
    expect(controllerFailure()).toBe(null);
    expect(controllerBusy()).toBe(false);
    expect(otherCalls).toBe(0);

    for (const detail of ["nas_write", "nas_archive", "nas_replace", "nas_reload", "nas_denied", "nas_full"]) {
      installControllerPort({ ...port, recoverNasIdentity: async () => { throw error(detail); } });
      controllerFailure.set(confirmed);
      await recoverControllerNasIdentity(confirmed);
      expect(controllerFailure()?.detail).toBe(detail);
      expect(nasRecoveryFailure()).toBe(null);
      expect(controllerBusy()).toBe(false);
    }
  } finally {
    installControllerPort(previous.port);
    controllerPhase.set(previous.phase);
    controllerFailure.set(previous.failure);
    controllerBusy.set(previous.busy);
  }
});

test("NAS errors use localized messages and never display the raw server reply", () => {
  const failure = { code: "unavailable" as const, message: "private reply", retryAfterSeconds: null, detail: "nas_certificate" };
  expect(nasFailureText(failure)).toBe(tr("controller.nasCertError"));
  expect(nasFailureText({ ...failure, detail: "nas_storage" })).toBe(tr("controller.nasStorageError"));
  expect(nasFailureText({ ...failure, detail: null })).toBe(tr("controller.nasRequestError"));
});

test("NAS inventory cannot undo a rename or replace the active binding", async () => {
  const previous = { port: controllerPort(), phase: controllerPhase(), account: controllerAccount(), inventory: nasInventory(), failed: nasInventoryFailed() };
  const account = { accountId: "group", identity: null, deviceId: "phone", deviceName: "Before", nasOrigin: "https://nas.example" };
  const unexpected = async (): Promise<never> => { throw new Error("Unexpected controller call"); };
  let release!: () => void;
  const delay = new Promise<void>(resolve => { release = resolve; });
  const port: ControllerPort = {
    kind: "native", bindNas: unexpected, restore: unexpected, requestCode: unexpected,
    verifyCode: unexpected, signOut: unexpected, listDevices: unexpected, connect: unexpected,
    renameNas: async name => ({ ...account, deviceName: name, deviceAlias: name }),
    nasInventory: async () => { await delay; return { full: true, devices: [], account }; },
  };
  try {
    installControllerPort(port);
    controllerAccount.set(account);
    controllerPhase.set("connected");
    const read = refreshNasInventory();
    expect(refreshNasInventory()).toBe(read);
    await renameNasDevice("After");
    release();
    await read;
    expect(controllerAccount()?.deviceName).toBe("After");
    installControllerPort({ ...port, nasInventory: async () => ({ full: true, devices: [], account: { ...account, accountId: "other" } }) });
    await refreshNasInventory();
    expect(nasInventoryFailed()).toBe(true);
    expect(controllerAccount()?.accountId).toBe("group");
    installControllerPort({ ...port, nasInventory: async () => ({ full: false, devices: [], account }) });
    await refreshNasInventory();
    expect(nasInventory()?.full).toBe(false);
    expect(nasInventoryFailed()).toBe(false);
  } finally {
    release();
    installControllerPort(previous.port);
    controllerAccount.set(previous.account);
    controllerPhase.set(previous.phase);
    nasInventory.set(previous.inventory);
    nasInventoryFailed.set(previous.failed);
  }
});

for (const [mode, width, height] of [
  ["phone", 390, 844], ["phone landscape", 844, 390], ["tablet portrait", 800, 1280], ["tablet landscape", 1280, 800],
] as const) {
test(`${mode} Android shows the controller binding without exposing remote host controls`, async () => {
  const app = await open("./fixtures/nasPhoneConnections.tsx", { width, height, platform: "android" });
  await app.waitFor("label:nas-phone-connections");
  await app.waitFor("id:device-platform-pad");
  await app.waitFor("id:device-platform-pad >> id:jbots-tablet");
  expect(app.shows("id:device-platform-private-id >> id:jbots-tablet")).toBe(false);
  await app.waitFor("id:nas-device-private-id >> text:This device");
  const edge = app.layout("id:device-status-pad")!.x;
  for (const [id, detail] of [
    ["pad", `Android · tablet · Presence unconfirmed · ${tr("settings.devicesPage.version", { version: "2.0.7" })} · Build 9007199254740993`],
    ["legacy", "Android · mobile device · offline"],
    ["desk", "Linux · online · Remote control allowed"],
    ["blocked", "Windows · online · Remote control blocked"],
    ["off", "macOS · offline · Last reported: Remote control allowed"],
    ["off-blocked", "macOS · offline · Last reported: Remote control blocked"],
  ]) {
    const left = app.layout(`id:device-platform-${id}`)!;
    const right = app.layout(`id:device-status-${id}`)!;
    expect(Math.abs(right.x - edge)).toBeLessThanOrEqual(1);
    expect(left.x + left.width).toBeLessThanOrEqual(right.x);
    expect(app.shows(`text:${detail}`)).toBe(false);
    await app.press(`id:nas-device-${id}`);
    await app.waitFor(`text:${detail}`);
    await app.press(`id:nas-device-${id}`);
    expect(app.shows(`text:${detail}`)).toBe(false);
  }
  await app.waitFor("text:Test phone");
  await app.press("nas-phone-rename");
  await app.type("nas-alias-field", "fail");
  await app.press("label:nas-alias-save");
  await app.waitFor("label:nas-alias-error");
  expect(app.shows("text:Test phone")).toBe(true);
  await app.press("label:nas-alias-cancel");
  await app.press("nas-phone-rename");
  await app.type("nas-alias-field", "我的平板");
  await app.press("label:nas-alias-save");
  await app.waitFor("text:我的平板");
  expect(app.shows("text:Test phone")).toBe(false);
  await app.press("nas-phone-rename");
  await app.press("label:nas-alias-reset");
  await app.waitFor("text:Test phone");
  expect(app.shows("text:我的平板")).toBe(false);
  await app.waitFor("text:https://nas.example:19730");
  expect(app.shows("text:private-id")).toBe(false);
  expect(app.shows("text:private-group")).toBe(false);
  expect(app.shows("label:account-open-on-phone")).toBe(false);
  expect(app.shows("label:nas-phone-switch")).toBe(true);
  await app.press("label:nas-phone-sign-out");
  await app.waitFor("label:nas-phone-sign-out-confirm");
  await app.press("label:nas-phone-sign-out-cancel");
  await app.waitFor("label:nas-phone-sign-out");
  expect(app.shows("label:nas-phone-sign-out-confirm")).toBe(false);
});
}
