import { expect, open, test } from "nsh/test";
import { createBackend, fleetDeviceRow, fleetObpHost } from "./support";

const DESKTOP = { width: 1440, height: 900, platform: "macos" as const };

/** Assistants is a Library tab (visual spec §4.8): open the Library, then the tab. */
async function openAssistants(app: Awaited<ReturnType<typeof open>>): Promise<void> {
  await app.waitFor("Library");
  if (!app.shows("library-tab-assistants")) await app.press("Library");
  await app.press("library-tab-assistants");
}

type Recorded = { action: string; payload: Record<string, unknown>; raw: boolean };

const SEEDED_IDENTITY =
  "---\nname: Muse\ncreature: Fox\nvibe: Calm\navatar: joystick-ink-mint\nemoji: \"🦊\"\nmood: bright\n---\n\n# Who I am\n\nSeeded persona body.\n";

/**
 * The host's `set_assistant_identity` as far as these tests need it: each given
 * field's frontmatter line is replaced (or appended), everything else stays.
 * The real rewrite (quoting, multi-line values, missing frontmatter) is the
 * backend's and is covered by its Rust tests.
 */
function applyIdentityPatch(content: string, patch: Record<string, unknown>): string {
  let next = content;
  for (const field of ["name", "creature", "vibe", "avatar", "emoji"]) {
    const value = patch[field];
    if (typeof value !== "string") continue;
    const line = value ? `${field}: ${value}` : `${field}:`;
    const pattern = new RegExp(`^${field}:.*$`, "m");
    next = pattern.test(next) ? next.replace(pattern, line) : next.replace(/\n---\n/, `\n${line}\n---\n`);
  }
  return next;
}

/** An assistant host with one primary assistant, its IDENTITY.md and two sessions. */
function assistantHost(emptySessionGate?: Promise<void>) {
  const base = createBackend();
  const originalInvoke = base.handlers["openbitfun.invoke"];
  const recorded: Recorded[] = [];
  const files: Record<string, string> = {
    "/tmp/assistants/asst-1/IDENTITY.md": SEEDED_IDENTITY,
  };
  base.handlers["openbitfun.invoke"] = (data: unknown) => {
    const args = (data ?? {}) as { action?: string; request?: unknown; raw?: unknown };
    const action = args.action ?? "";
    const raw = Object.prototype.hasOwnProperty.call(args, "raw");
    const payload = ((raw ? args.raw : args.request) ?? {}) as Record<string, unknown>;
    recorded.push({ action, payload, raw });
    const reply = (value: unknown) => ({ ok: true, value, transport: "dev" });
    if (action === "get_assistant_workspaces") {
      return reply([
        {
          id: "asst-1",
          name: "Muse",
          rootPath: "/tmp/assistants/asst-1",
          workspaceKind: "assistant",
          identity: { name: "Muse", vibe: "Calm", creature: "Fox", avatar: "joystick-ink-mint", emoji: "🦊" },
        },
        {
          id: "asst-2",
          name: "Scout",
          rootPath: "/tmp/assistants/asst-2",
          workspaceKind: "assistant",
          identity: { name: "Scout", emoji: "🔎" },
        },
      ]);
    }
    if (action === "get_primary_assistant_workspace") return reply({ id: "asst-1" });
    if (action === "read_file_content") {
      const filePath = String(payload.filePath ?? "");
      if (filePath in files) return reply(files[filePath]);
      return { ok: false, error: `File does not exist: ${filePath}`, transport: "dev" };
    }
    if (action === "write_file_content") {
      files[String(payload.filePath ?? "")] = String(payload.content ?? "");
      return reply(null);
    }
    if (action === "set_assistant_identity") {
      const path = `/tmp/assistants/${String(payload.workspaceId ?? "")}/IDENTITY.md`;
      const content = applyIdentityPatch(files[path] ?? "", payload);
      files[path] = content;
      return reply({ workspace: { id: payload.workspaceId }, content });
    }
    if (action === "list_persisted_sessions_page" && payload.workspace_id === "asst-1") {
      return reply({
        sessions: [
          { sessionId: "asst-s-1", sessionName: "Morning plan", lastActiveAt: Date.now() - 60_000, messageCount: 4 },
          { sessionId: "asst-s-2", sessionName: "Trip notes", lastActiveAt: Date.now() - 3_600_000, messageCount: 2 },
        ],
        totalTopLevelCount: 2,
        hasMore: false,
      });
    }
    if (action === "list_persisted_sessions_page" && payload.workspace_id === "asst-2") {
      const empty = reply({ sessions: [], totalTopLevelCount: 0, hasMore: false });
      return emptySessionGate && payload.limit === 1 ? emptySessionGate.then(() => empty) : empty;
    }
    if (action === "load_session_turns" && payload.workspace_id === "asst-1") return reply([]);
    if (action === "set_active_workspace") return reply(null);
    return originalInvoke(data);
  };
  return { backend: base, recorded, files };
}

test("starting chat with an empty assistant opens a writable session", async () => {
  const { backend, recorded } = assistantHost();
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await openAssistants(app);
  await app.press("assistant-card-asst-2");
  await app.press("assistant-chat-asst-2");
  await app.waitUntil(() => recorded.some(call =>
    call.action === "create_session" && call.payload.workspaceId === "asst-2"));
  await app.waitFor("How can I help today?");
});

test("starting chat with a populated assistant opens its existing thread", async () => {
  const { backend, recorded } = assistantHost();
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await openAssistants(app);
  await app.press("assistant-card-asst-1");
  await app.press("assistant-chat-asst-1");
  await app.waitUntil(() => recorded.some(call =>
    call.action === "set_active_workspace" && call.payload.workspaceId === "asst-1"));
  await app.waitFor("Morning plan");
  expect(recorded.some(call =>
    call.action === "create_session" && call.payload.workspaceId === "asst-1")).toBe(false);
});

for (const destination of ["routines", "another assistant"]) {
  test(`a delayed assistant session lookup does not override navigation to ${destination}`, async () => {
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    const { backend, recorded } = assistantHost(gate);
    const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
    await openAssistants(app);
    await app.press("assistant-card-asst-2");
    await app.press("assistant-chat-asst-2");
    await app.waitUntil(() => recorded.some(call =>
      call.action === "list_persisted_sessions_page" && call.payload.workspace_id === "asst-2" && call.payload.limit === 1));

    if (destination === "routines") {
      await app.press("nav-task-board");
    } else {
      await app.press("assistants-back");
      await app.press("assistant-card-asst-1");
    }
    const target = destination === "routines" ? "label:routines-new" : "assistant-chat-asst-1";
    await app.waitFor(target);
    release();
    await app.wait(100);
    expect(app.shows(target)).toBe(true);
    expect(recorded.some(call =>
      (call.action === "create_session" || call.action === "set_active_workspace") &&
      call.payload.workspaceId === "asst-2")).toBe(false);
  });
}

async function openSetupGallery(onRefresh?: () => Promise<void>) {
  const { backend } = assistantHost();
  const invoke = backend.handlers["openbitfun.invoke"];
  const created = { id: "asst-3", name: "Nova", rootPath: "/tmp/assistants/asst-3",
    workspaceKind: "assistant", identity: { name: "Nova" } };
  let added = false;
  backend.handlers["openbitfun.invoke"] = async data => {
    const { action } = data as { action: string };
    if (action === "create_assistant_workspace") {
      added = true;
      return { ok: true, value: created, transport: "dev" };
    }
    if (action === "get_assistant_workspaces" && added) {
      const list = await invoke(data) as { value: Array<{ id: string; identity: { name: string } }> };
      await onRefresh?.();
      // The updated heading proves the detail pane consumed the held response.
      const rows = onRefresh ? list.value.map(row => ({
        ...row, identity: { ...row.identity, name: `Updated ${row.id}` },
      })) : list.value;
      return { ...list, value: [...rows, created] };
    }
    return invoke(data);
  };
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await openAssistants(app);
  await app.waitFor("assistant-card-asst-1");
  return app;
}

async function createNova(app: Awaited<ReturnType<typeof open>>) {
  await app.press("sidebar-new-workspace");
  await app.press("new-workspace-choice-assistant");
  await app.type("new-workspace-assistant-name", "Nova");
  await app.press("new-workspace-confirm");
}

test("New Workspace reveals the new assistant even when the gallery is already open and filtered", async () => {
  const app = await openSetupGallery();
  await app.type("assistants-search-input", "Muse");
  await createNova(app);
  await app.waitFor("assistant-actions-asst-3");
  await app.press("assistants-back");
  await app.waitFor("assistant-card-asst-3");
});

async function openMuseReset() {
  const app = await openSetupGallery();
  await app.press("assistant-card-asst-1");
  await app.press("assistant-actions-asst-1");
  await app.press("persona-reset-files");
  await app.waitFor("Confirm reset files");
  return app;
}

test("reopening the same assistant from the gallery clears a pending persona reset", async () => {
  const app = await openMuseReset();
  await app.press("assistants-back");
  await app.press("assistant-card-asst-1");
  await app.waitFor("assistant-actions-asst-1");
  expect(app.shows("Confirm reset files")).toBe(false);
});

test("New Workspace does not transfer a pending persona reset to the new assistant", async () => {
  const app = await openMuseReset();
  await createNova(app);
  await app.waitFor("assistant-actions-asst-3");
  expect(app.shows("Confirm reset files")).toBe(false);
});

// The primary row is already selected before the user explicitly opens it.
for (const id of ["asst-1", "asst-2"]) {
  test(`New Workspace refresh respects a later click on ${id}`, async () => {
    let release!: () => void;
    const app = await openSetupGallery(() => new Promise<void>(resolve => { release = resolve; }));
    await createNova(app);
    await app.waitUntil(() => Boolean(release));
    await app.press(`assistant-card-${id}`);
    await app.waitFor(`assistant-actions-${id}`);
    release();
    await app.waitUntil(() => app.shows(`text:Updated ${id}`) || app.shows("assistant-actions-asst-3"));
    expect(app.shows("assistant-actions-asst-3")).toBe(false);
    expect(app.shows(`assistant-actions-${id}`)).toBe(true);
    await app.press("assistants-back");
    await app.waitFor("assistant-card-asst-3");
  });
}

for (const outcome of ["success", "error"]) {
  test(`switching assistant devices hides old cards before the peer replies with ${outcome}`, async () => {
    const { backend } = assistantHost();
    const host = fleetObpHost(backend, {
      fleet: { protocol: 1, cursorState: {}, deviceId: "entry" },
      navigator: {
        revision: 1, full: true, removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 },
        devices: [
          fleetDeviceRow("entry", "Desktop", [], { hostKind: "desktop", isClientDevice: true }),
          fleetDeviceRow("peer", "Laptop", [], { hostKind: "cli" }),
        ],
      },
    });
    const send = host.handlers["openbitfun.obpSend"];
    let pendingId: number | undefined;
    host.handlers["openbitfun.obpSend"] = data => {
      const frame = JSON.parse((data as { frame: string }).frame);
      const request = frame.params?.args?.request;
      if (request?.target !== "peer") return send(data);
      if (request.command === "get_primary_assistant_workspace") {
        return [JSON.stringify({ jsonrpc: "2.0", id: frame.id, result: { id: "remote" } })];
      }
      if (request.command === "get_assistant_workspaces") {
        pendingId = frame.id;
        return [];
      }
      return send(data);
    };
    const app = await open("./fixtures/libraryApp.tsx", {
      ...DESKTOP, host: { handlers: host.handlers, params: { viewer: "desktop" } },
    });
    await app.waitFor("assistant-card-asst-1");
    await app.press("library-scope-chip");
    await app.press("library-scope-peer");
    await app.waitFor("On Laptop");
    await app.waitUntil(() => pendingId !== undefined);
    const showsEntryCard = () => app.shows("assistant-card-asst-1") || app.shows("assistant-card-asst-2");
    const oldCardWhileLoading = showsEntryCard();
    const reply = outcome === "success"
      ? { result: [{ id: "remote", name: "Nova", rootPath: "/srv/nova", workspaceKind: "assistant" }] }
      : { error: { code: -32000, message: "Peer catalog unavailable" } };
    await app.host.send("openbitfun.obpFrames", [JSON.stringify({ jsonrpc: "2.0", id: pendingId, ...reply })]);
    await app.waitFor(outcome === "success" ? "assistant-card-remote" : "assistants-empty-action");
    expect(oldCardWhileLoading).toBe(false);
    expect(showsEntryCard()).toBe(false);
  });
}

test("the assistants list puts the primary assistant first and offers delete only for the others", async () => {
  const { backend } = assistantHost();
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await app.waitFor("nav-library");
  await openAssistants(app);
  await app.waitFor("assistant-card-asst-1");

  expect(app.texts()).not.toContain("Calm · Fox");
  expect(app.texts()).not.toContain("An assistant waiting to be defined");
  expect(app.accessibility("id:assistant-card-asst-1")).toMatchObject({ label: "Muse", description: "Calm · Fox" });
  await app.type("assistants-search-input", "Scout");
  await app.waitFor("assistant-card-asst-1", { state: "gone" });
  expect(app.shows("assistant-card-asst-2")).toBe(true);
  await app.clear("assistants-search-input");
  await app.waitFor("assistant-card-asst-1");
  // The page's one primary button creates an assistant.
  expect(app.shows("assistants-new")).toBe(true);
  await app.press("assistants-new");
  await app.waitFor("new-assistant-modal");
  await app.press("modal-close");
  await app.waitFor("new-assistant-modal", { state: "gone" });

  // The primary assistant cannot be deleted; the other one can. In the Library an
  // open assistant replaces the list, and its back button returns to it.
  await app.press("assistant-card-asst-1");
  await app.press("assistant-actions-asst-1");
  await app.waitFor("assistant-delete-asst-1");
  expect(app.enabled("assistant-delete-asst-1")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitFor("assistant-delete-asst-1", { state: "gone" });

  await app.press("assistants-back");
  await app.press("assistant-card-asst-2");
  await app.waitFor("assistant-actions-asst-2");
  await app.press("assistant-actions-asst-2");
  await app.waitFor("assistant-delete-asst-2");
  expect(app.enabled("assistant-delete-asst-2")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("assistant-delete-asst-2", { state: "gone" });
});

test("the primary assistant leads the list even when the host lists it last", async () => {
  const { backend } = assistantHost();
  const invoke = backend.handlers["openbitfun.invoke"];
  backend.handlers["openbitfun.invoke"] = (data: unknown) => {
    const args = (data ?? {}) as { action?: string };
    if (args.action === "get_primary_assistant_workspace") return { ok: true, value: { id: "asst-2" }, transport: "dev" };
    return invoke(data);
  };
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await app.waitFor("nav-library");
  await openAssistants(app);
  await app.waitFor("assistant-primary-dot-asst-2");
  expect(app.layout("assistant-card-asst-2")!.y).toBeLessThan(app.layout("assistant-card-asst-1")!.y);
});

test("the assistant page edits the name in place and the avatar from the picker", async () => {
  const { backend, recorded, files } = assistantHost();
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await app.waitFor("nav-library");
  await openAssistants(app);
  await app.press("assistant-card-asst-1");
  await app.waitFor("assistant-name-edit");

  // Return saves the typed name into IDENTITY.md and nothing else changes.
  await app.press("assistant-name-edit");
  await app.waitFor("assistant-name-input");
  await app.clear("assistant-name-input");
  await app.type("assistant-name-input", "Muse Prime");
  await app.submit("assistant-name-input");
  await app.waitUntil(() => files["/tmp/assistants/asst-1/IDENTITY.md"]!.includes("name: Muse Prime"));
  expect(files["/tmp/assistants/asst-1/IDENTITY.md"]).toBe(
    SEEDED_IDENTITY.replace("name: Muse\n", "name: Muse Prime\n"),
  );
  await app.waitFor("Muse Prime");
  // The host rewrites the document; this surface sends only the changed field.
  const write = recorded.find(item => item.action === "set_assistant_identity");
  expect(write?.raw).toBe(false);
  expect(write?.payload).toEqual({ workspaceId: "asst-1", name: "Muse Prime" });
  expect(recorded.some(item => item.action === "write_file_content")).toBe(false);

  // Pressing the name again and leaving it unchanged writes nothing.
  const writesBefore = recorded.filter(item => item.action === "set_assistant_identity").length;
  await app.press("assistant-name-edit");
  await app.submit("assistant-name-input");
  await app.waitFor("assistant-name-edit");
  expect(recorded.filter(item => item.action === "set_assistant_identity").length).toBe(writesBefore);


  // An emoji clears the artwork preset so the emoji is what shows.
  await app.press("assistant-avatar-change");
  await app.waitFor("assistant-avatar-picker");
  expect(app.shows("Choose an avatar")).toBe(true);
  await app.press("assistant-avatar-emoji-0");
  await app.waitUntil(() => files["/tmp/assistants/asst-1/IDENTITY.md"]!.includes('emoji: 🧭'));
  expect(recorded.filter(item => item.action === "set_assistant_identity").pop()?.payload).toEqual({
    workspaceId: "asst-1",
    avatar: "",
    emoji: "🧭",
  });
  const afterEmoji = files["/tmp/assistants/asst-1/IDENTITY.md"]!;
  expect(afterEmoji).toContain("\navatar:\n");
  expect(afterEmoji).toContain("mood: bright");
  expect(afterEmoji).toContain("# Who I am\n\nSeeded persona body.");
  await app.waitFor("assistant-avatar-picker", { state: "gone" });

  // A custom symbol keeps its first character only.
  await app.press("assistant-avatar-change");
  await app.clear("assistant-avatar-custom");
  await app.type("assistant-avatar-custom", "🐙🐙");
  await app.press("assistant-avatar-custom-apply");
  await app.waitUntil(() => files["/tmp/assistants/asst-1/IDENTITY.md"]!.includes("emoji: 🐙\n"));

  // The official artwork sets the preset id and keeps the emoji.
  await app.press("assistant-avatar-change");
  await app.press("assistant-avatar-preset-joystick-ink-mint");
  await app.waitUntil(() => files["/tmp/assistants/asst-1/IDENTITY.md"]!.includes("avatar: joystick-ink-mint"));
  expect(files["/tmp/assistants/asst-1/IDENTITY.md"]).toContain("emoji: 🐙\n");
});

test("a failed identity write says so and the next read restores the host's value", async () => {
  const { backend, recorded } = assistantHost();
  const invoke = backend.handlers["openbitfun.invoke"];
  backend.handlers["openbitfun.invoke"] = (data: unknown) => {
    const args = (data ?? {}) as { action?: string };
    if (args.action === "set_assistant_identity") return { ok: false, error: "Permission denied", transport: "dev" };
    return invoke(data);
  };
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await app.waitFor("nav-library");
  await openAssistants(app);
  await app.press("assistant-card-asst-1");
  await app.press("assistant-name-edit");
  await app.clear("assistant-name-input");
  await app.type("assistant-name-input", "Nope");
  await app.submit("assistant-name-input");
  await app.waitFor("Could not save Permission denied. Check the permissions required for this operation.");
  // The page re-read the host's list, so the stored name is back.
  await app.waitFor("assistant-name-edit");
  await app.waitUntil(() => recorded.filter(item => item.action === "get_assistant_workspaces").length >= 2);
  await app.waitFor("Muse");
});

test("the assistant page lists the assistant's own sessions and opens one in Sessions", async () => {
  const { backend, recorded } = assistantHost();
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await app.waitFor("nav-library");
  await openAssistants(app);
  await app.press("assistant-card-asst-1");
  await app.press("assistant-tab-sessions");
  await app.waitFor("Morning plan");
  expect(app.shows("Trip notes")).toBe(true);
  const list = recorded.find(
    item => item.action === "list_persisted_sessions_page" && item.payload.workspace_id === "asst-1",
  );
  expect(list?.raw).toBe(false);
  expect(list?.payload).toMatchObject({ workspace_id: "asst-1", limit: 30 });

  await app.press("assistant-session-asst-s-2");
  await app.waitUntil(() =>
    recorded.some(item => item.action === "get_session_transcript_view" && item.payload.session_id === "asst-s-2"),
  );
  expect(recorded.some(item => item.action === "set_active_workspace" && item.payload.workspaceId === "asst-1")).toBe(
    true,
  );
});

test("an assistant without sessions says so, and a refused list says why", async () => {
  const { backend } = assistantHost();
  const invoke = backend.handlers["openbitfun.invoke"];
  backend.handlers["openbitfun.invoke"] = (data: unknown) => {
    const args = (data ?? {}) as { action?: string; request?: { workspace_id?: string } };
    if (args.action === "list_persisted_sessions_page" && args.request?.workspace_id === "asst-2") {
      return { ok: false, error: "Workspace is not open", transport: "dev" };
    }
    return invoke(data);
  };
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await app.waitFor("nav-library");
  await openAssistants(app);
  await app.press("assistant-card-asst-2");
  await app.press("assistant-tab-sessions");
  await app.waitFor("Could not load sessions: Workspace is not open");
});

test("an older host without set_assistant_identity asks for an update instead of editing the file here", async () => {
  const { backend, recorded } = assistantHost();
  const invoke = backend.handlers["openbitfun.invoke"];
  backend.handlers["openbitfun.invoke"] = (data: unknown) => {
    const args = (data ?? {}) as { action?: string };
    if (args.action === "set_assistant_identity") {
      return { ok: false, error: "Command not found: set_assistant_identity", transport: "dev" };
    }
    return invoke(data);
  };
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await app.waitFor("nav-library");
  await openAssistants(app);
  await app.press("assistant-card-asst-1");
  await app.press("assistant-name-edit");
  await app.clear("assistant-name-input");
  await app.type("assistant-name-input", "Muse Prime");
  await app.submit("assistant-name-input");
  await app.waitUntil(() =>
    app.texts().some(text => text.includes("This device cannot change an assistant's identity from here.")),
  );
  expect(recorded.some(item => item.action === "write_file_content")).toBe(false);
});
