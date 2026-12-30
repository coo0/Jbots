import { expect, open, test } from "nsh/test";
import { exportUsageTemplate, formatUsageCode, importUsageTemplate, restoreScript, scriptCode, usageNumber } from "../src/jbots/desktop/usage/editorDraft";
import type { UsageConfig, UsageTemplate } from "../src/jbots/shared/usage/types";

const general: UsageTemplate = { id: "general", code: '({ request: { url: "{{baseUrl}}/quota" } })', sample: '{"remaining":0}' };
const newapi: UsageTemplate = { id: "newapi", code: '({ request: { url: "{{baseUrl}}/account" } })', sample: '{"quota":0}' };
const templates = [general, newapi];

test("restore and undo are isolated to the active template's draft", () => {
  const drafts = { general: { code: "general edit" }, newapi: { code: "account edit" } };
  const restored = restoreScript(drafts, general);
  expect(scriptCode(restored, general)).toBe(general.code);
  expect(scriptCode(restored, newapi)).toBe("account edit");
  expect(scriptCode(restoreScript(restored, general), general)).toBe("general edit");
  expect(scriptCode(drafts, general)).toBe("general edit");
});

test("public packages round-trip but cannot carry account fields or modified scripts", () => {
  const text = exportUsageTemplate(templates, general.id, general.code);
  expect(importUsageTemplate(templates, text ?? "")).toEqual(general);
  const data = JSON.parse(text ?? "{}");
  expect(Object.keys(data)).toEqual(["version", "template", "code"]);
  for (const account of [{ accessToken: "fake-token" }, { userId: "fake-user" }, { baseUrl: "https://private.example" }]) {
    expect(importUsageTemplate(templates, JSON.stringify({ ...data, ...account }))).toBe(undefined);
  }
  const modified = general.code + " // credential fragment";
  expect(exportUsageTemplate(templates, general.id, modified)).toBe(undefined);
  expect(importUsageTemplate(templates, JSON.stringify({ ...data, code: modified }))).toBe(undefined);
  expect(importUsageTemplate(templates, JSON.stringify({ ...data, version: 2 }))).toBe(undefined);
  expect(importUsageTemplate(templates, "x".repeat(64 * 1024 + 1))).toBe(undefined);
});

test("script formatting preserves multiline literal content and zero is an explicit number", () => {
  expect(formatUsageCode("\r\n  ({\r\n    request: {}  \r\n  })\r\n")).toBe("({\n  request: {}\n})");
  const multiline = "({ x: `a  \n  b`, y: 'a\\\n  b' })";
  expect(formatUsageCode(`\n  ${multiline}  \n`)).toBe(multiline);
  expect(usageNumber("0")).toBe(0);
  expect(usageNumber("2.5")).toBe(2.5);
  for (const invalid of ["", "NaN", "Infinity", "-1", "1e2"]) expect(usageNumber(invalid)).toBe(undefined);
});

test("desktop provider editor tests a transient draft, guards dismissal, and saves only explicitly", async () => {
  const config: UsageConfig = { enabled: false, template: "general", code: general.code, timeout: 10, interval: 5, display: "auto" };
  const requests: Array<{ action: string; sourceId: string; config?: UsageConfig }> = [];
  const exports: Array<{ text: string }> = [];
  const app = await open("./jbots-usage-editor.fixture.tsx", { width: 1280, height: 960, platform: "macos", host: { handlers: {
    "openbitfun.wireReady": () => JSON.stringify({ version: "2.0.0", platform: "macos" }),
    "openbitfun.wireInvoke": (data: unknown) => {
      const { command, argsJson } = data as { command: string; argsJson: string };
      if (command === "jbots_usage_list") return "[]";
      if (command !== "jbots_usage_settings") return "null";
      const { request } = JSON.parse(argsJson) as { request: typeof requests[number] };
      requests.push(request);
      if (request.action === "test") return JSON.stringify({ items: [{ planName: "Trial item", remaining: 0, unit: "USD" }], raw: '{"token":"[redacted]"}' });
      return JSON.stringify({ config: request.action === "save" ? request.config : config, templates });
    },
    "openbitfun.wireSaveTextFile": (data: unknown) => {
      exports.push(data as { text: string });
      return "saved";
    },
  } } });
  const provider = "id:provider-usage-account-1";
  await app.press(provider);
  await app.waitFor("jbots-usage-code");
  await app.press("Export template");
  await app.waitFor("Public template saved.");
  expect(importUsageTemplate(templates, exports[0].text)).toEqual(general);
  await app.clear("jbots-usage-code");
  await app.type("jbots-usage-code", "({ draft: true })");
  await app.press("Test script");
  await app.waitFor("Test complete. No settings were saved.");
  await app.waitFor("Trial item");
  const button = app.layout("Test script")!;
  const result = app.layout("Trial item")!;
  expect(result.y > button.y && result.y + result.height <= 960).toBe(true);
  expect(app.texts()).not.toContain('{"token":"[redacted]"}');
  await app.press("▸ Redacted response");
  await app.waitFor('{"token":"[redacted]"}');
  expect(requests.map(request => request.action)).toEqual(["get", "test"]);
  expect(requests[1].sourceId).toBe("account-1");
  expect(requests[1].config?.code).toBe("({ draft: true })");
  await app.press("Cancel");
  await app.waitFor("Discard your unsaved usage configuration?");
  await app.press("Keep editing");
  await app.press("Save");
  await app.waitUntil(() => requests.length === 3);
  expect(requests[2].action).toBe("save");
  for (const request of requests.slice(1)) expect(Object.keys(request.config!)).not.toContain("allowRemote");
  expect(requests[2].config?.code).toBe("({ draft: true })");
});
