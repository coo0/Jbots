import { expect, test } from "nsh/test";
import { backendConnection, installBackendConnection } from "../src/bridge";
import { exportWorkspaceBinary } from "../src/workspaceBinaryFile";

type Request = Record<string, unknown>;
const source = { filePath: "/build/out.dmg", workspaceId: "ssh" };
const file = { fileName: "out.dmg", title: "Download", mimeType: "application/octet-stream" };
const route = { target: "builder", requireFleet: true };

async function transfer(answer: (command: string, request: Request) => unknown, signal?: AbortSignal) {
  const previous = backendConnection();
  const requests: Array<{ command: string; request: Request }> = [];
  const progress: number[][] = [];
  const parts: string[] = [];
  installBackendConnection({
    ...previous,
    kind: "websocket",
    ready: async () => ({ platform: null, version: null, dataDir: null }),
    fleet: () => ({ deviceId: "entry", protocol: 1, cursorState: {} }),
    async invoke(command, args) {
      if (command !== "fleet_call") throw new Error("Unexpected local call");
      const call = args?.request as { target: string; command: string; args: { request: Request } };
      if (call.target !== "builder") throw new Error("Wrong owner");
      requests.push({ command: call.command, request: call.args.request });
      return answer(call.command, call.args.request);
    },
  });
  try {
    const result = await exportWorkspaceBinary(source, route, file, async ({ size, read }) => {
      for (let i = 0; i < size;) {
        const part = await read(i);
        parts.push(part.base64);
        i = part.next;
      }
      return "started";
    }, (done, total) => progress.push([done, total]), signal);
    return { requests, parts, progress, result };
  } catch (error) {
    return { requests, parts, progress, result: String(error) };
  } finally {
    installBackendConnection(previous);
  }
}

const first = { targetSizeVerified: true, offset: 0, chunkSize: 2, totalSize: 4, revision: "one", contentBase64: "YWI=", eof: false };
const last = { ...first, offset: 2, contentBase64: "Y2Q=", eof: true };

test("controller export pulls bounded ranges on the same owner, including the source revision", async () => {
  const { requests, parts, progress, result } = await transfer((_, request) => request.offset === 0 ? first : last);
  expect(result).toBe("started");
  expect(requests.map(c => c.command)).toEqual(["read_file_chunk", "read_file_chunk"]);
  expect(requests[0].request).toMatchObject({ ...source, offset: 0, limit: 1024 * 1024 });
  expect(requests[1].request).toMatchObject({ ...source, offset: 2, expectedRevision: "one" });
  expect(parts).toEqual(["YWI=", "Y2Q="]);
  expect(progress).toEqual([[0, 4], [2, 4], [4, 4]]);
});

test("a large download never falls back to whole-file reads after a failure", async () => {
  const { requests, progress, result } = await transfer((_, request) => {
    if (request.offset === 0) return { ...first, totalSize: 107_405_803 };
    throw new Error("entry_lost");
  });
  expect(requests.map(c => c.command)).toEqual(["read_file_chunk", "read_file_chunk"]);
  expect(progress.at(-1)).toEqual([2, 107_405_803]);
  expect(result).toContain("entry_lost");
});

test("cancelling a stalled range releases the destination before the peer responds", async () => {
  const abort = new AbortController();
  const { parts, requests, result } = await transfer((_, request) => {
    if (!request.offset) return first;
    abort.abort();
    return new Promise(() => {});
  }, abort.signal);
  expect(result).toContain("Transfer cancelled");
  expect(parts).toEqual(["YWI="]);
  expect(requests).toHaveLength(2);
});

test("a changed, stalled, or truncated file is never offered to the destination as complete", async () => {
  for (const change of [
    { revision: "two" }, { eof: false }, { offset: 0 }, { totalSize: 5 },
    { chunkSize: 0, contentBase64: "", eof: false }, { contentBase64: "Yw==" },
  ]) {
    const { requests, parts, result } = await transfer((_, request) =>
      request.offset === 0 ? first : { ...last, ...change });
    expect(result).not.toBe("started");
    expect(parts).toEqual(["YWI="]);
    expect(requests).toHaveLength(2);
  }
});

test("only a confirmed legacy owner can return a known-small whole file", async () => {
  for (const size of [4, 107_405_803, undefined]) {
    const { requests, parts, result } = await transfer(command => {
      if (command === "read_file_chunk") throw new Error("unknown command: read_file_chunk");
      if (command === "get_file_metadata") return { size };
      return "YWJjZA==";
    });
    expect(requests[1].request).toEqual({ path: source.filePath, workspaceId: source.workspaceId });
    expect(requests.some(c => c.command === "read_file_content")).toBe(size === 4);
    expect(result === "started").toBe(size === 4);
    expect(parts).toEqual(size === 4 ? ["YWJjZA=="] : []);
  }
  const refusal = await transfer(() => { throw new Error("permission denied"); });
  expect(refusal.requests).toHaveLength(1);
  expect(refusal.result).toContain("permission denied");
  const link = await transfer(command => {
    if (command === "read_file_chunk") throw new Error("unknown command: read_file_chunk");
    return { size: 4, isSymlink: true, isFile: false };
  });
  expect(link.requests.map(c => c.command)).toEqual(["read_file_chunk", "get_file_metadata"]);
});

test("an old peer cannot publish a symlink prefix as a complete download", async () => {
  for (const link of [true, false]) {
    const { requests, result, parts } = await transfer(command => {
      if (command === "get_file_metadata") return { size: 2, isSymlink: link, isFile: !link };
      return { ...first, targetSizeVerified: undefined, totalSize: 2, eof: true };
    });
    expect(requests.map(c => c.command)).toEqual(["read_file_chunk", "get_file_metadata"]);
    expect(result === "started").toBe(!link);
    expect(parts).toEqual(link ? [] : ["YWI="]);
  }
});

test("a legacy download refuses missing files and directories before requesting bytes", async () => {
  for (const meta of [{ isFile: false, isSymlink: false }, { isDir: true }, { isDirectory: true }]) {
    const { requests, result } = await transfer(command => {
      if (command === "read_file_chunk") throw new Error("unknown command: read_file_chunk");
      return { ...meta, size: 0 };
    });
    expect(requests.map(c => c.command)).toEqual(["read_file_chunk", "get_file_metadata"]);
    expect(result).not.toBe("started");
  }
});
