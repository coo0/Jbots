import { expect, open, test } from "nsh/test";
import type { TranscriptTurnView } from "../src/api";
import { composerValue, createBackend, openSession } from "./support";

test("ordinary sends keep the observed generation and restore a refused draft", async () => {
  const backend = createBackend();
  const base = backend.handlers["openbitfun.invoke"]!;
  const generation = "jbots_handoff_visible";
  const marker = "A newer ordinary turn, after the handoff divider.";
  const tail: TranscriptTurnView = {
    turnId: "recent-turn", turnIndex: 50, kind: "user_dialog", status: "done", settled: true,
    user: { id: "recent-user", text: marker, timestampMs: 1 },
    startTimeMs: 1, assistantTimestampMs: 2, items: [],
  };
  const requests: Record<string, unknown>[] = [];
  const errors = ["handoff_in_progress", "handoff_generation_changed"];
  backend.handlers["openbitfun.invoke"] = data => {
    const { action, request = {} } = data as { action: string; request?: Record<string, unknown> };
    if (action === "get_session_transcript_view" && request.session_id === "session-1") {
      return { ok: true, transport: "dev", value: {
        sessionId: "session-1", mode: "full", hasEarlier: true, turns: [tail], handoffGeneration: generation,
      } };
    }
    if (action === "submit_user_message") {
      requests.push(request);
      return { ok: false, error: errors[requests.length - 1] };
    }
    return base(data);
  };
  const app = await open("../App.tsx", {
    width: 1440, height: 900, platform: "macos", host: { handlers: backend.handlers },
  });
  await openSession(app, "NSH skeleton");
  await app.waitFor(marker);
  const draft = "Continue the work I just viewed.";
  await app.type("composer", draft);
  for (const error of errors) {
    await app.submit("composer");
    await app.waitFor(error);
    expect(composerValue(app)).toBe(draft);
  }
  expect(requests.length).toBe(2);
  for (const request of requests) {
    expect(request).toMatchObject({ text: draft, userMessageMetadata: { handoffGeneration: generation } });
  }
});
