import { expect, open, test } from "nsh/test";
import { movedRatio, railGeometry } from "../src/jbots/desktop/toolbar/position";
import { signal } from "nsh";
import { createSessionColumn } from "../src/ui/SessionWidthHandles";
import { createPaneTravel, sceneLeft } from "../src/ui/paneTravel";
import { createBackend, openSession } from "./support";

test("the selection anchor follows asymmetric transcript gutters without a width change", () => {
  const insets = signal({ left: 20, right: 60 });
  const column = createSessionColumn(() => 10, insets);
  const travel = createPaneTravel(column, () => ({ left: 0, right: 0 }));
  column.pane.set(820);
  travel.setFrame({ origin: { x: 15, y: 0 }, size: { width: 820, height: 900 } });
  const width = column.width();
  expect(travel.columnLeft()).toBe(sceneLeft() + 15 + 390 - width / 2);
  insets.set({ left: 60, right: 20 });
  expect(column.width()).toBe(width);
  expect(travel.columnLeft()).toBe(sceneLeft() + 15 + 430 - width / 2);
});

const layoutKey = "openbitfun.nsh.shell-layout.v1";
const rail = "id:jbots-toolbar";
const grip = "id:jbots-toolbar-grip";
const popup = "id:jbots-toolbar-popup";

async function session(independent: boolean, ratio = 0.5) {
  const backend = createBackend();
  const app = await open(independent ? "./fixtures/jbotsToolbarApp.tsx" : "../App.tsx", {
    width: 1440, height: 900, platform: "linux", host: { handlers: backend.handlers },
    storage: { [layoutKey]: JSON.stringify({ sessionToolbarRatio: ratio }) },
  });
  await openSession(app, "NSH skeleton");
  await app.waitFor("id:primary-session-pane >> text:Port the session list.");
  return app;
}

test("toolbar travel is clamped to the actual transcript and collapses before it can overlap prompts", () => {
  expect(railGeometry(412, 200, 0.5).top).toBe(106);
  expect(railGeometry(212, 200, 0).travel).toBe(0);
  expect(railGeometry(211, 200, 1).compact).toBe(true);
  expect(railGeometry(51, 200, 1).visible).toBe(false);
  expect(movedRatio(0.5, 500, 250)).toBe(1);
  expect(movedRatio(0.5, -500, 250)).toBe(0);
  expect(movedRatio(0.25, 1, 0)).toBe(0.25);
});

test("the default desktop never mounts the JBots toolbar", async () => {
  const app = await session(false);
  expect(app.shows(rail)).toBe(false);
});

test("at 820px the column handles follow the transcript and clear both rails while resizing", async () => {
  const app = await session(true);
  const left = "id:primary-session-pane-width-left";
  const right = "id:primary-session-pane-width-right";
  const stage = "id:primary-transcript-stage";
  const composer = "id:primary-session-pane >> id:chat-composer-surface";
  await app.setViewport(820, 900);
  for (const selector of [left, right, rail, "turn-jump-rail"]) await app.waitFor(selector);

  const checkEdges = () => {
    const l = app.layout(left)!;
    const r = app.layout(right)!;
    const jump = app.layout("turn-jump-rail")!;
    const toolbar = app.layout(rail)!;
    const body = app.layout(stage)!;
    const columnWidth = app.layout(composer)!.width;
    expect(jump.x + jump.width).toBeLessThanOrEqual(l.x);
    expect(r.x + r.width).toBeLessThanOrEqual(toolbar.x);
    expect(Math.abs(l.x + l.width / 2 - (body.x + (body.width - columnWidth) / 2))).toBeLessThanOrEqual(1);
    expect(Math.abs(r.x + r.width / 2 - (body.x + (body.width + columnWidth) / 2))).toBeLessThanOrEqual(1);
  };
  checkEdges();
  expect(app.layout(composer)!.width).toBeGreaterThan(600);
  await app.drag(right, { x: -100 });
  await app.waitUntil(() => app.storage()["openbitfun:appearance:flowChatWidth"] === "600");
  expect(app.layout(composer)!.width).toBe(600);
  checkEdges();
});

test("only the primary transcript has a toolbar; its six tools match the inspector", async () => {
  const app = await session(true);
  await app.waitFor(grip);
  expect(app.shows("id:jbots-toolbar-team")).toBe(false);
  expect(app.shows("id:jbots-toolbar-side-chat")).toBe(false);
  expect(app.shows("id:jbots-toolbar-summary")).toBe(false);
  let last = -1;
  for (const id of ["git", "files", "terminal", "browser", "whiteboard", "space"]) {
    const y = app.layout(`id:jbots-toolbar-${id}`)!.y;
    expect(y).toBeGreaterThan(last);
    last = y;
  }
  await app.press("id:session-split-toggle");
  await app.waitFor("id:secondary-session-pane >> text:Port the terminal.");
  expect(app.shows(`id:secondary-session-pane >> ${rail}`)).toBe(false);
  await app.press("id:jbots-toolbar-files");
  await app.waitFor("id:aux-pane-header");
  await app.press("id:jbots-toolbar-files");
  await app.waitUntil(() => !app.shows("id:aux-pane-header"));
  expect(app.shows("id:secondary-session-pane")).toBe(true);
});

test("dragging only the grip moves the rail, saves on release and survives a compact viewport", async () => {
  const app = await session(true, 5);
  await app.waitFor(grip);
  const start = app.layout(rail)!;
  const stage = app.layout("id:primary-transcript-stage")!;
  expect(Math.abs(start.y - stage.y - (stage.height - start.height) / 2)).toBeLessThan(2);
  await app.drag(grip, { y: 60 });
  await app.waitUntil(() => app.layout(rail)!.y > start.y + 30);
  await app.waitUntil(() => {
    const ratio = JSON.parse(app.storage()[layoutKey] ?? "{}").sessionToolbarRatio;
    return ratio > 0.5 && ratio <= 1;
  });
  await app.setViewport(1440, 400);
  await app.waitFor("id:jbots-toolbar-compact");
  await app.press("id:jbots-toolbar-compact");
  await app.waitFor("id:jbots-toolbar-whiteboard");
  expect(app.shows("id:jbots-toolbar-side-chat")).toBe(false);
  expect(app.shows("id:jbots-toolbar-summary")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows(popup));
  await app.setViewport(1440, 900);
  await app.waitFor(grip);
  expect(app.shows(popup)).toBe(false);
  expect(app.layout(rail)!.y).toBeGreaterThan(start.y + 30);
});

test("a restored toolbar position is relative to the current message area", async () => {
  const app = await session(true, 1);
  await app.waitFor(grip);
  const gap = () => {
    const stage = app.layout("id:primary-transcript-stage")!;
    const bar = app.layout(rail)!;
    return stage.y + stage.height - bar.y - bar.height;
  };
  expect(Math.abs(gap() - 6)).toBeLessThan(2);
  await app.setViewport(1440, 720);
  await app.waitUntil(() => Math.abs(gap() - 6) < 2);
});
