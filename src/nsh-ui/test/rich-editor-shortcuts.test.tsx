// Keep this fixture independent of host.handlers so it also runs on real NSH targets.
import { expect, open, test } from "nsh/test";

test("RichEditor yields unused shortcuts and limits document actions to the focused editor", async () => {
  const app = await open("./fixtures/richEditorShortcuts.tsx", { width: 1000, height: 800 });
  await app.type("document", "Edit");
  await app.keyboard.press("mod+s");
  await app.keyboard.press("mod+f");
  expect(app.texts()).toContain("start document find");

  await app.type("composer", "Draft");
  await app.keyboard.press("mod+k");
  await app.keyboard.press("mod+s");
  expect(app.texts()).toContain("start document find search scene");

  await app.type("document", "Again");
  await app.keyboard.press("mod+s");
  expect(app.texts()).toContain("start document find search scene document");
});
