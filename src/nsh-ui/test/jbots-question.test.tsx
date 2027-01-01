import { expect, open, test } from "nsh/test";
import { composerValue, createBackend, openSession } from "./support";

const desktop = { width: 1440, height: 900, platform: "macos" as const };
const choice = { question: "Choose layout", header: "Layout", multiSelect: false, options: [{ label: "A" }, { label: "B" }] };
const checks = { question: "Which checks?", header: "Checks", multiSelect: true, options: [{ label: "Types" }, { label: "Smoke" }] };
const prompt = { toolId: "pick", sessionId: "session-1", questions: { jbotsAnswerNote: true, questions: [choice], responseDeadlineMs: null } };

test("JBots answers preserve chat drafts, choices and notes across collapse and paging", async () => {
  const backend = createBackend();
  const app = await open("../App.tsx", { ...desktop, host: { handlers: backend.handlers } });
  await openSession(app, "NSH skeleton");
  await app.type("composer", "ordinary draft");
  await app.host.send("openbitfun.event", { event: "backend-event-toolawaitinguserinput", payload: {
    ...prompt, questions: { ...prompt.questions, questions: [choice, checks] },
  } });
  await app.waitFor("id:question-pick-0-B");
  await app.submit("composer");
  await app.waitFor("Answer this question first.");
  await app.press("id:question-pick-0-B");
  await app.type("composer", "保留标题栏");
  await app.submit("composer");
  await app.waitFor("id:question-pick-1-Types");
  await app.press("id:question-pick-1-Types");
  await app.press("id:question-collapse-pick");
  expect(composerValue(app)).toBe("ordinary draft");
  expect(backend.userAnswers.length).toBe(0);
  await app.press("id:question-expand-pick");
  await app.waitFor("id:question-pick-1-Smoke");
  expect(composerValue(app)).toBe("保留标题栏");
  await app.press("id:question-pick-1-Smoke");
  await app.submit("composer");
  expect(backend.userAnswers).toEqual([{ toolId: "pick", sessionId: "session-1", answers: { "0": "B", "1": ["Types", "Smoke"], __jbotsNote: "保留标题栏" } }]);
  expect(composerValue(app)).toBe("ordinary draft");
});

test("JBots failed submissions and mailbox resync retain the draft without sending it again", async () => {
  const backend = createBackend({ pendingQuestions: [prompt] });
  const base = backend.handlers["openbitfun.invoke"];
  let attempts = 0;
  backend.handlers["openbitfun.invoke"] = (payload: unknown) => {
    if ((payload as { action: string }).action === "submit_user_answers" && ++attempts === 1) throw new Error("Temporary failure");
    return base(payload);
  };
  const app = await open("../App.tsx", { ...desktop, host: { handlers: backend.handlers } });
  await openSession(app, "NSH skeleton");
  await app.waitFor("id:question-pick-0-B");
  await app.press("id:question-pick-0-B");
  await app.type("composer", "Keep title bar");
  await app.submit("composer");
  await app.waitFor("Temporary failure");
  await app.host.send("openbitfun.event", { event: "backend://events-dropped", payload: {} });
  await app.waitFor("id:question-send-pick");
  expect(composerValue(app)).toBe("Keep title bar");
  expect(attempts).toBe(1);
  await app.press("id:question-send-pick");
  expect(backend.userAnswers[0]?.answers).toEqual({ "0": "B", __jbotsNote: "Keep title bar" });
});

test("JBots accepts a plain choice without a note or an extra message", async () => {
  const backend = createBackend({ pendingQuestions: [prompt] });
  const app = await open("../App.tsx", { ...desktop, host: { handlers: backend.handlers } });
  await openSession(app, "NSH skeleton");
  await app.waitFor("id:question-pick-0-A");
  await app.press("id:question-pick-0-A");
  await app.submit("composer");
  expect(backend.userAnswers).toEqual([{ toolId: "pick", sessionId: "session-1", answers: { "0": "A" } }]);
});

test("JBots drops the pending draft when another controller answers", async () => {
  const backend = createBackend();
  const app = await open("../App.tsx", { ...desktop, host: { handlers: backend.handlers } });
  await openSession(app, "NSH skeleton");
  await app.type("composer", "My chat draft");
  const send = (event: string, payload: Record<string, unknown>) => app.host.send("openbitfun.event", {
    event, payload: { sessionId: "session-1", turnId: "remote-answer", ...payload },
  });
  await send("agentic://dialog-turn-started", { userInput: "Choose layout" });
  await send("backend-event-toolawaitinguserinput", prompt);
  await app.waitFor("id:question-collapse-pick");
  await app.press("id:question-collapse-pick");
  expect(backend.questionStarts).toEqual([]);
  await app.press("id:question-expand-pick");
  await app.type("composer", "Do not send this note");
  await send("agentic://tool-event", { roundId: "r1", toolEvent: {
    event_type: "Completed", tool_id: "pick", tool_name: "AskUserQuestion",
    result: { status: "answered", questions: [choice], answers: { "0": "A" } },
  } });
  await app.waitUntil(() => !app.shows("id:question-collapse-pick"));
  expect(composerValue(app)).toBe("My chat draft");
  expect(backend.userAnswers).toEqual([]);
  expect(backend.actions()).not.toContain("submit_user_message");
});
