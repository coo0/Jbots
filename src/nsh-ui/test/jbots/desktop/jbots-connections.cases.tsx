import { expect, open, test } from "nsh/test";
import { createBackend, fleetDeviceRow, fleetObpHost } from "../../support";

for (const independent of [true, false]) {
  test(`account settings expose the correct device page (independent=${independent})`, async () => {
    const backend = createBackend();
    const invoke = backend.handlers["openbitfun.invoke"];
    backend.handlers["openbitfun.invoke"] = data => {
      const action = (data as { action?: string }).action;
      if (action === "remote_connect_status") return { ok: true, value: { remote_control_allowed: true } };
      if (action === "account_get_credential_hint") return { ok: true, value: { relay_url: "nas.example.test:35730" } };
      if (action === "obp_get_status") {
        return { ok: true, value: { available: true, webUi: false, pairedClients: [
          { id: "test-phone", name: "Paired phone", createdAtMs: 1763000000000, lastSeenAtMs: null, connected: false },
        ] } };
      }
      return invoke(data);
    };
    const host = fleetObpHost(backend, {
      fleet: { protocol: 1, cursorState: {}, deviceId: "local" },
      navigator: {
        revision: 1, full: true, removedDeviceIds: [],
        totals: { running: 0, waiting: 0, unread: 0 },
        devices: [fleetDeviceRow("peer", "Other computer", []),
          fleetDeviceRow("local", "Office computer", [], { isClientDevice: true })],
      },
    });
    const app = await open(independent ? "./fixtures/jbotsSettingsApp.tsx" : "./fixtures/settingsApp.tsx", {
      width: 1440, height: 900, platform: "macos", host: { handlers: host.handlers },
    });
    await app.waitFor("nav-settings-page-devices");
    expect(app.shows("nav-settings-page-profile")).toBe(!independent);
    await app.press("nav-settings-page-devices");
    await app.waitFor(independent ? "text:Devices and connections" : "text:Devices and chat apps");
    expect(app.shows("label:jbots-connections")).toBe(independent);
    await app.waitFor("label:obp-pairing-card");
    if (!independent) await app.waitFor("label:channels-section");
    expect(app.shows("label:channels-section")).toBe(!independent);
    const commands = () => [...host.calls, ...host.fleetCalls].map(call => call.command);
    if (independent) {
      await app.waitFor("label:account-devices-list");
      await app.waitFor("label:account-this-device-group");
      await app.waitFor("label:remote-control-allowed");
      expect(app.shows("label:remote-unlock-allowed")).toBe(false);
      expect(commands()).not.toContain("remote_desktop_unlock_status");
      expect(commands()).not.toContain("remote_desktop_host_status");
      expect(commands()).not.toContain("fleet_bots");
      expect(commands()).not.toContain("remote_connect_get_methods");
      expect(commands()).not.toContain("remote_connect_get_form_state");
    }

    await app.type("settings-search", "telegram");
    await app.waitFor(independent ? "text:No matching settings" : "settings-search-hit-page-devices");
    expect(app.shows("settings-search-hit-page-devices")).toBe(!independent);
    await app.clear("settings-search");

    if (independent) {
      await app.waitFor("text:Office computer");
      expect(app.shows("id:jbots-local-device-rename")).toBe(false);
      await app.press("label:jbots-group-action");
      await app.waitFor("label:account-join-server-address");
      await app.waitFor("label:account-join-access-key");
      await app.waitFor("text:nas.example.test:35730");
      expect(app.shows("remote-disclaimer-modal")).toBe(false);
      expect(app.shows("text:Devices and chat apps")).toBe(false);
    }
  });
}

test("renaming this device in JBots refreshes the page and sidebar from the fleet", async () => {
  const local = fleetDeviceRow("local", "Office computer", [], { isClientDevice: true, version: "2.0.9" });
  const navigator = {
    revision: 1, full: true, removedDeviceIds: [],
    totals: { running: 0, waiting: 0, unread: 0 },
    devices: [fleetDeviceRow("peer", "Other computer", []), fleetDeviceRow("legacy", "Legacy computer", []), local],
  };
  const backend = createBackend();
  const invoke = backend.handlers["openbitfun.invoke"];
  backend.handlers["openbitfun.invoke"] = data => {
    const { action, request } = data as { action?: string; request?: Record<string, unknown> };
    switch (action) {
      case "account_status":
        return { ok: true, value: { logged_in: true } };
      case "account_identity":
        return { ok: true, value: { provider: "device_group", accountId: "group", displayName: "Example Group", initial: "E" } };
      case "account_list_devices":
        return { ok: true, value: [
          { device_id: "peer", display_name: "Other computer", device_client_version: "2.0.9", directory_online: true, remote_control_allowed: false },
          { device_id: "legacy", display_name: "Legacy computer", directory_online: true },
          { device_id: "local", display_name: local.name, is_local: true, directory_online: true },
          { device_id: "phone", device_form_factor: "phone", device_client_version: "2.0.7", device_client_version_code: "9007199254740993", display_name: "Other computer", device_os: "Android", device_kind: "mobile", controller_only: true, directory_online: true },
          { device_id: "pad", device_form_factor: "tablet", display_name: "Work tablet", device_os: "Android", device_kind: "mobile", controller_only: true, directory_online: false },
        ] };
      case "account_update_device_alias":
        if (request?.device_id !== "local" || (request.device_alias !== "Desk alias" && request.device_alias !== null)) {
          return { ok: false, error: "unexpected device alias request" };
        }
        local.name = request.device_alias === null ? "Office computer" : request.device_alias;
        navigator.revision += 1;
        return { ok: true };
      default:
        return invoke(data);
    }
  };
  const host = fleetObpHost(backend, {
    fleet: { protocol: 1, cursorState: {}, deviceId: "local" }, navigator,
  });
  const app = await open("./fixtures/jbotsSidebarApp.tsx", {
    width: 1440, height: 900, platform: "macos", host: { handlers: host.handlers },
  });
  await app.waitFor("label:account-row >> text:Office computer");
  await app.waitFor("label:account-row >> label:JBots");
  await app.press("id:nav-settings-button");
  await app.waitFor("nav-settings-page-devices");
  await app.press("nav-settings-page-devices");
  await app.waitFor("label:account-device-peer >> label:Online · Remote control blocked");
  expect(app.shows("label:account-device-peer >> text:Online")).toBe(false);
  await app.waitFor("label:account-device-legacy >> label:Online · Remote control permission unknown");
  await app.waitFor("label:account-device-peer >> text:Computer · JBots 2.0.9");
  await app.waitFor("label:account-device-phone >> text:Android · phone · JBots 2.0.7 · Build 9007199254740993");
  expect(app.shows("id:device-control-phone")).toBe(false);
  await app.waitFor("label:account-device-pad >> label:Android · tablet");
  await app.waitFor("label:account-device-pad >> label:Offline");
  expect(app.shows("id:device-control-pad")).toBe(false);
  await app.waitFor("label:jbots-local-device >> text:JBots 2.0.9");
  const name = "label:jbots-local-device >> text:Office computer";
  const rename = "id:jbots-local-device-rename";
  await app.waitFor(name);
  await app.waitFor(rename);
  const nameBox = app.layout(name)!;
  const renameBox = app.layout(rename)!;
  const gap = renameBox.x - (nameBox.x + nameBox.width);
  expect(gap).toBeGreaterThanOrEqual(0);
  expect(gap).toBeLessThanOrEqual(16);
  expect(Math.abs(renameBox.y + renameBox.height / 2 - (nameBox.y + nameBox.height / 2))).toBeLessThanOrEqual(4);
  await app.press(rename);
  expect(await app.value("device-rename-field")).toBe("Office computer");
  await app.clear("device-rename-field");
  await app.type("device-rename-field", " Desk alias ");
  await app.press("device-rename-save");
  await app.waitFor("label:jbots-local-device >> text:Desk alias");
  await app.waitFor("label:account-row >> text:Desk alias");
  await app.press(rename);
  await app.clear("device-rename-field");
  await app.type("device-rename-field", "   ");
  await app.waitUntil(() => app.enabled("device-rename-save"));
  await app.press("device-rename-save");
  await app.waitFor(name);
  await app.waitFor("label:account-row >> text:Office computer");
  expect(host.calls.filter(call => call.command === "account_update_device_alias").map(call => call.args)).toEqual([
    { request: { device_id: "local", device_alias: "Desk alias" } },
    { request: { device_id: "local", device_alias: null } },
  ]);
});
