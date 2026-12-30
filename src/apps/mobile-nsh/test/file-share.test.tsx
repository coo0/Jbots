import { expect, test } from "nsh/test";
import { createMobileShell } from "../src/mobileShell";

test("a phone shares only completed streams and closes the writer on a failed read", async () => {
  const calls: string[] = [];
  const shell = createMobileShell({
    share: {
      available: async () => true,
      async show({ files }) {
        calls.push("share " + files?.[0]);
        return { action: "shared" };
      },
    },
    async startShareFile(name, size) {
      calls.push(`start ${name} ${size}`);
      return {
        async append(offset, next, data) { calls.push(`${offset}-${next} ${data}`); },
        async finish() { calls.push("finish"); return "0123456789abcdef0123456789abcdef"; },
        async abort() { calls.push("abort"); },
      };
    },
  });
  const download = (fail: boolean) => shell.streamFileExport!({
    title: "Share", fileName: "file.zip", size: 4, mimeType: "application/zip",
    async read(offset) {
      if (offset && fail) throw new Error("Lost connection");
      return { next: offset + 2, base64: offset ? "Y2Q=" : "YWI=" };
    },
  });
  expect(await download(false)).toBe("shared");
  expect(calls).toEqual([
    "start file.zip 4", "0-2 YWI=", "2-4 Y2Q=", "finish",
    "share ${dataDir}/file-exports/0123456789abcdef0123456789abcdef/file.zip",
  ]);
  calls.length = 0;
  expect(await download(true).catch(error => error.message)).toBe("Lost connection");
  expect(calls).toEqual(["start file.zip 4", "0-2 YWI=", "abort"]);
});

test("stopping during a phone write never opens the share sheet, even for empty files", async () => {
  for (const stopAt of ["start", "append", "finish"]) {
    const controller = new AbortController();
    const calls: string[] = [];
    const step = (name: string) => {
      calls.push(name);
      if (stopAt === name) controller.abort();
    };
    const shell = createMobileShell({
      share: {
        available: async () => true,
        async show() { step("share"); return { action: "shared" }; },
      },
      async startShareFile() {
        step("start");
        return {
          async append() { step("append"); },
          async finish() { step("finish"); return crypto.randomUUID(); },
          async abort() { step("abort"); },
        };
      },
    });
    const result = await shell.streamFileExport!({
      title: "Share", fileName: "file.zip", size: stopAt === "start" ? 0 : 2,
      mimeType: "application/zip", signal: controller.signal,
      async read() { return { next: 2, base64: "YWI=" }; },
    }).catch(error => error.message);
    expect(result).toBe("Transfer cancelled");
    expect(calls).toEqual(stopAt === "start" ? ["start", "abort"]
      : ["start", "append", stopAt === "finish" ? "finish" : "abort"]);
  }
});
