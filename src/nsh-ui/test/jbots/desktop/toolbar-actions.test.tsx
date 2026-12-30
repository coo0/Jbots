import { expect, test } from "nsh/test";
import { browserAvailability } from "../../../src/browserStore";
import { bindToolbarSplitRestoration, toolbarTools } from "../../../src/jbots/desktop/toolbar/actions";
import { closeSplitPane, selectSecondarySession } from "../../../src/splitSessionStore";
import {
  activeScene,
  activeSessionId,
  activeWorkspaceKey,
  auxFileRequest,
  auxOwnerPane,
  auxPaneBlocksSessionSplit,
  auxPaneMaximized,
  auxPaneOpen,
  auxPaneSide,
  auxPaneTab,
  focusedPane,
  openInAuxPane,
  secondarySessionId,
  selectSession,
  setAuxOwnerPane,
  setAuxPaneMaximized,
  splitPaneOpen,
  toggleAuxPane,
  toggleTerminalPanel,
} from "../../../src/state";

const tool = (id: string) => toolbarTools.find(item => item.id === id)!;
const selectPrimary = (id: string) => selectSession(id, "", "ws", { freshlyCreated: true });
const selectSide = (id: string) => selectSecondarySession(id, "", "ws", { freshlyCreated: true });

function resetLayout() {
  if (auxPaneOpen()) toggleAuxPane();
  closeSplitPane();
  auxPaneBlocksSessionSplit.set(false);
  auxPaneSide.set("right");
  activeScene.set("sessions");
  activeWorkspaceKey.set({ deviceId: "", workspaceId: "ws" });
  selectPrimary("primary");
}

test("toolbar tools follow actual tab visibility and repin secondary tools to the primary pane", () => {
  resetLayout();
  expect(toolbarTools.map(item => item.id)).toEqual(["git", "files", "terminal", "browser", "whiteboard", "space"]);
  for (const id of ["whiteboard", "space"]) {
    tool(id).run();
    expect(auxPaneTab()).toBe(id);
    expect(tool(id).active()).toBe(true);
    tool(id).run();
    expect(auxPaneOpen()).toBe(false);
  }
  selectSide("secondary");
  auxPaneSide.set("bottom");
  openInAuxPane("files", "/secondary/file.txt", 1);
  openInAuxPane("files", undefined, 0);
  expect(auxFileRequest()?.path).toBe("/secondary/file.txt"); // The upstream entry is unchanged.
  openInAuxPane("files", undefined, 1);
  expect(tool("files").active()).toBe(false);

  tool("files").run();
  expect(auxOwnerPane()).toBe(0);
  expect(auxFileRequest()).toBe(null);
  expect(tool("files").active()).toBe(true);
  expect(splitPaneOpen()).toBe(true);
  expect(focusedPane()).toBe(1);

  tool("git").run();
  expect(tool("files").active()).toBe(false);
  expect(auxPaneTab()).toBe("git");
  expect(auxPaneSide()).toBe("bottom");
  tool("git").run();
  expect(auxPaneOpen()).toBe(false);

  toggleTerminalPanel(); // The old shortcut still uses the focused pane.
  expect(auxOwnerPane()).toBe(1);
  expect(tool("terminal").active()).toBe(false);
  tool("terminal").run();
  expect(auxOwnerPane()).toBe(0);
  expect(tool("terminal").active()).toBe(true);
  toggleTerminalPanel();
  expect(tool("terminal").active()).toBe(false);
  closeSplitPane();
});

test("the existing split stays live when a toolbar inspector covers it", () => {
  resetLayout();
  selectSide("secondary");
  auxPaneBlocksSessionSplit.set(true);
  tool("files").run();
  expect(auxPaneOpen()).toBe(true);
  expect(secondarySessionId()).toBe("secondary");
  toggleAuxPane();
  expect(splitPaneOpen()).toBe(true);
  expect(secondarySessionId()).toBe("secondary");
  expect(focusedPane()).toBe(1);
  closeSplitPane();
});

test("toolbar does not restore a covered split after a primary switch or replace a new secondary choice", async () => {
  resetLayout();
  bindToolbarSplitRestoration();
  const settle = () => new Promise<void>(resolve => setTimeout(resolve, 0));
  auxPaneBlocksSessionSplit.set(true);
  selectSide("old-secondary");
  tool("files").run();
  await settle();
  selectPrimary("another-primary");
  await settle();
  toggleAuxPane();
  expect(splitPaneOpen()).toBe(false);

  selectSide("old-secondary");
  tool("files").run();
  await settle();
  selectSide("new-secondary");
  await settle();
  toggleAuxPane();
  expect(secondarySessionId()).toBe("new-secondary");
  closeSplitPane();
});

test("a maximized toolbar whiteboard repinned to the right keeps the split on a primary switch", async () => {
  resetLayout();
  bindToolbarSplitRestoration();
  const settle = () => new Promise<void>(resolve => setTimeout(resolve, 0));
  try {
    selectSide("secondary");
    tool("whiteboard").run();
    expect(auxPaneOpen()).toBe(true);
    expect(auxPaneTab()).toBe("whiteboard");
    expect(auxOwnerPane()).toBe(0);
    await settle();

    setAuxOwnerPane(1);
    setAuxPaneMaximized(true);
    await settle();
    selectPrimary("another-primary");
    await settle();

    expect(activeSessionId()).toBe("another-primary");
    expect(auxPaneMaximized()).toBe(true);
    expect(auxOwnerPane()).toBe(1);
    expect(secondarySessionId()).toBe("secondary");
    toggleAuxPane();
    expect(splitPaneOpen()).toBe(true);
    expect(secondarySessionId()).toBe("secondary");
  } finally {
    if (auxPaneOpen()) toggleAuxPane();
    closeSplitPane();
  }
});

test("browser action reports the existing native browser limitation without opening a panel", () => {
  resetLayout();
  const previous = browserAvailability();
  try {
    browserAvailability.set("available");
    tool("browser").run();
    expect(tool("browser").active()).toBe(true);
    browserAvailability.set("noWebView");
    expect(tool("browser").disabled()).toBe(undefined);
    tool("browser").run();
    expect(auxPaneOpen()).toBe(false);
    expect(Boolean(tool("browser").disabled?.())).toBe(true);
    tool("browser").run();
    expect(auxPaneOpen()).toBe(false);
  } finally {
    browserAvailability.set(previous);
  }
});
