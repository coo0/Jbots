import { expect, open, test } from "nsh/test";
import { memberResources, validSelection } from "../src/jbots/shared/approval/members";
import { createBackend, openSession, showAllSessions } from "./support";

const web = { name: "Web", responsibility: "Implement UI" };
const api = { name: "API", responsibility: "Build services" };

async function approval(payload: Record<string, unknown>) {
  const backend = createBackend();
  const replies: unknown[] = [];
  const handlers = {
    "openbitfun.wireReady": () => JSON.stringify({ version: "9.8.7", platform: "macos", dataDir: "/tmp/openbitfun-test" }),
    "openbitfun.wireInvoke": (data: unknown) => {
      const { command, argsJson } = data as { command: string; argsJson: string };
      const args = JSON.parse(argsJson);
      if (command === "list_pending_permission_requests") return "[]";
      if (command === "respond_permission" || command === "respond_permission_batch") replies.push(args.request);
      const result = backend.handlers["openbitfun.invoke"]!(Object.keys(args).every(key => key === "request")
        ? { action: command, request: args.request ?? null } : { action: command, raw: args }) as { ok: boolean; value?: unknown; error?: string };
      if (!result.ok) throw new Error(result.error ?? command);
      return JSON.stringify(result.value ?? null);
    },
  };
  const app = await open("./fixtures/nativeApp.tsx", { width: 1200, height: 900, platform: "macos", host: { handlers } });
  await showAllSessions(app, "NSH skeleton");
  await openSession(app, "NSH skeleton >> nth=0");
  await app.waitFor("Message");
  await app.host.send("openbitfun.wireEvents", JSON.stringify([{ seq: 1, event: "permission://event", payload: {
    event: "asked", request: { requestId: "recruit", action: "add_team_member", sessionId: "session-1", agentId: "Standard", ...payload },
  } }]));
  await app.waitFor("id:team-confirm");
  for (const action of ["allow-once", "allow-always", "reject-with-reason"]) expect(app.shows(`${action}-recruit`)).toBe(false);
  return { app, replies };
}

test("single legacy team request sends only the reviewed member", async () => {
  const { app, replies } = await approval({ resources: [web.name, web.responsibility] });
  await app.press("id:team-confirm");
  await app.waitUntil(() => replies.length > 0);
  expect(replies).toEqual([{ requestId: "recruit", reply: "once", updatedInput: { members: [web] } }]);
});

test("one reply includes edited and added members but no unchecked rows or tool metadata", async () => {
  const { app, replies } = await approval({ displayMetadata: { members: [web, api], requiresFreshApproval: true } });
  await app.press("id:team-check-1");
  await app.press("id:team-edit-0");
  await app.type("id:team-name-0", "2");
  await app.press("id:team-edit-0");
  await app.press("id:team-add-row");
  await app.type("id:team-name-2", " QA ");
  await app.type("id:team-role-2", "Verify UI");
  await app.press("id:team-confirm");
  await app.waitUntil(() => replies.length > 0);
  expect(replies).toEqual([{ requestId: "recruit", reply: "once", updatedInput: {
    members: [{ name: "Web2", responsibility: web.responsibility }, { name: "QA", responsibility: "Verify UI" }],
  } }]);
});

test("team cancellation sends no updated input or blanket permission", async () => {
  const { app, replies } = await approval({ resources: [web.name, web.responsibility] });
  await app.press("id:team-cancel");
  await app.waitUntil(() => replies.length > 0);
  expect(replies).toEqual([{ requestId: "recruit", reply: "reject" }]);
});

test("invalid proposals cannot silently fall back or include duplicate members", () => {
  expect(memberResources({ displayMetadata: { members: [{}] }, resources: [web.name, web.responsibility] })).toEqual([]);
  expect(memberResources({ resources: [web.name] })).toEqual([]);
  expect(validSelection([])).toBe(false);
  expect(validSelection([web, { ...web, name: "WEB" }])).toBe(false);
  expect(validSelection([{ ...web, name: "a\nb" }])).toBe(false);
  expect(validSelection([{ ...web, name: "𠮷".repeat(120) }])).toBe(true);
  expect(validSelection([{ ...web, responsibility: "a".repeat(601) }])).toBe(false);
});
