import { readFileContent } from "./api";
import { invokeCommand, type InvokeCommandOptions } from "./bridge";
import type { WorkspaceKey } from "./fleetTypes";
import { localizeHostError, tr } from "./i18n";
import { errorMessageOf } from "./shared/errorUtils";
import { HostCommandUnavailableError } from "./hostCommands";
import type { WindowShell } from "./windowShell";

// Each base64 slice represents 768 KiB, below the host's 3 MiB chunk limit.
const CHUNK_BASE64 = 1024 * 1024;
type UploadStatus = { transferId: string; totalBytes: number; nextOffset: number; completed: boolean };

/** Translate at the notice boundary, leaving errors used for retries and diagnostics intact. */
export function localizeWorkspaceUploadError(error: unknown): string {
  switch (errorMessageOf(error)) {
    case "Connection changed": return tr("phone.file.uploadConnectionChanged");
    case "Workspace changed during upload": return tr("phone.file.uploadWorkspaceChanged");
    case "Invalid upload cursor from the workspace": return tr("phone.file.invalidUploadCursor");
    case "Invalid binary upload boundary": return tr("phone.file.invalidUploadBoundary");
    case "Workspace upload made no progress": return tr("phone.file.uploadNoProgress");
    case "Workspace upload is incomplete": return tr("phone.file.uploadIncomplete");
    default: return localizeHostError(error);
  }
}

export function isWorkspaceFileMissing(error: unknown): boolean {
  return /no such file|\bos error 2\b(?!\d)|\benoent\b|\b(?:file|path) (?:not found|does not exist)\b/i.test(String(error));
}

function bytesInBase64(base64: string) {
  return base64.length / 4 * 3 - (base64.endsWith("==") ? 2 : base64.endsWith("=") ? 1 : 0);
}

type FileChunk = {
  targetSizeVerified?: boolean;
  offset: number; totalSize: number; chunkSize: number; revision: string; contentBase64: string; eof: boolean;
};

/** Adapt owner reads to a browser/phone save destination. Probe the first range
 * before opening the destination so an old owner cannot leave a partial file. */
export async function exportWorkspaceBinary(
  source: { filePath: string; workspaceId?: string; remoteConnectionId?: string },
  route: InvokeCommandOptions | undefined,
  file: { title: string; fileName: string; mimeType: string },
  stream: WindowShell["streamFileExport"],
  progress: (done: number, total: number) => void,
  signal?: AbortSignal,
) {
  const incomplete = () => new Error(tr("files.downloadIncomplete"));
  // A stalled OBP reply must not hold the local share file open after Stop.
  // The outstanding call is read-only, so any late reply can be discarded.
  async function readOwner<T>(command: string, request: Record<string, unknown>): Promise<T> {
    if (!signal) return invokeCommand<T>(command, request, route);
    if (signal.aborted) throw new Error("Transfer cancelled");
    let stop!: () => void;
    const abort = new Promise<never>((_, reject) => {
      stop = () => reject(new Error("Transfer cancelled"));
    });
    signal.addEventListener("abort", stop);
    try {
      return await Promise.race([invokeCommand<T>(command, request, route), abort]);
    } finally {
      signal.removeEventListener("abort", stop);
    }
  }
  // Older shell workspaces could report the link length as the file size
  // and return an apparently complete prefix. Do not publish such a reply.
  async function legacySize() {
    const { filePath: path, ...scope } = source;
    const meta = await readOwner<{
      size: number; isDir?: boolean; isDirectory?: boolean; isFile?: boolean; isSymlink?: boolean;
    }>("get_file_metadata", { path, ...scope });
    if (meta?.isSymlink && !meta.isFile) throw new Error(tr("files.updateDownloadSource"));
    if (!meta || meta.isDir || meta.isDirectory || meta.isFile === false) {
      throw new Error(tr("files.downloadUnavailable"));
    }
    return meta.size;
  }
  const limit = 1024 * 1024;
  const range = (offset: number, expectedRevision?: string) => readOwner<FileChunk>(
    "read_file_chunk", { ...source, offset, limit, expectedRevision },
  );
  if (stream) {
    let first: FileChunk | undefined;
    try {
      first = await range(0);
      if (!first) throw incomplete();
    } catch (error) {
      if (!(error instanceof HostCommandUnavailableError && error.command === "read_file_chunk")) throw error;
    }
    if (first) {
      const { totalSize: size, revision } = first;
      if (!Number.isSafeInteger(size) || size < 0 || typeof revision !== "string" || !revision) throw incomplete();
      const checked = (chunk: FileChunk, offset: number) => {
        const count = chunk?.chunkSize;
        const next = offset + count;
        if (chunk?.offset !== offset || chunk.totalSize !== size || chunk.revision !== revision ||
            !Number.isSafeInteger(count) || count < 0 || count > limit || (count === 0 && size !== 0) ||
            next > size || chunk.eof !== (next === size) || typeof chunk.contentBase64 !== "string" ||
            bytesInBase64(chunk.contentBase64) !== count) throw incomplete();
        return { next, base64: chunk.contentBase64 };
      };
      const start = checked(first, 0);
      if (first.targetSizeVerified !== true && await legacySize() !== size) throw incomplete();
      progress(0, size);
      return stream({
        ...file, size, signal,
        async read(offset) {
          const chunk = offset === 0 ? start : checked(await range(offset, revision), offset);
          progress(chunk.next, size);
          return chunk;
        },
      });
    }
  }
  // Compatibility only: keep the whole base64 response below old OBP frame limits.
  const size = await legacySize();
  if (!Number.isSafeInteger(size) || size < 0 || size > 10 * 1024 * 1024) {
    throw new Error(tr(stream ? "files.updateDownloadSource" : "files.updateDownloadClient"));
  }
  progress(0, size);
  const base64 = await readOwner<string>("read_file_content", { ...source, encoding: "base64" });
  if (typeof base64 !== "string" || bytesInBase64(base64) !== size) throw incomplete();
  if (stream) {
    // A legacy reply can still exceed a phone's single-write limit.
    return stream({
      ...file, size, signal,
      async read(offset) {
        const index = offset / 3 * 4;
        const part = base64.slice(index, index + CHUNK_BASE64);
        const next = offset + bytesInBase64(part);
        progress(next, size);
        return { next, base64: part };
      },
    });
  }
  progress(size, size);
  return { base64 };
}

function hex(bytes: Uint8Array): string {
  return Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
}

export async function binaryFileHash(base64: string): Promise<string> {
  const bytes = Uint8Array.from(atob(base64), character => character.charCodeAt(0));
  if (typeof crypto.createHash === "function") return crypto.createHash("sha256").update(bytes).digest("hex");
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
}

export async function workspaceBinaryHash(workspace: WorkspaceKey, path: string, maxBytes: number): Promise<string> {
  const route = workspace.deviceId ? { target: workspace.deviceId } : undefined;
  try {
    const meta = await invokeCommand<{ size?: number; isDir?: boolean }>("get_file_metadata", {
      workspaceId: workspace.workspaceId, path,
    }, route);
    if (meta?.isDir) throw new Error("destination-is-directory");
    if (typeof meta?.size === "number" && meta.size > maxBytes) throw new Error("pdf-too-large");
    const encoded = await readFileContent(workspace.workspaceId, path, "base64", route);
    if (typeof encoded !== "string" || bytesInBase64(encoded) > maxBytes) throw new Error("pdf-too-large");
    return await binaryFileHash(encoded);
  } catch (error) {
    if (isWorkspaceFileMissing(error)) return "";
    throw error;
  }
}

/** Checked binary upload to the workspace owner, independent of the controller's filesystem. */
export async function writeWorkspaceBinary(options: {
  workspace: WorkspaceKey;
  path: string;
  base64: string;
  sha256: string;
  expectedHash: string;
  assertCurrent: () => void;
}): Promise<void> {
  const { workspace, path, base64 } = options;
  const transferId = hex(crypto.getRandomValues(new Uint8Array(32)));
  const totalBytes = bytesInBase64(base64);
  const identity = { transferId, path, workspaceId: workspace.workspaceId };
  const route = workspace.deviceId ? { target: workspace.deviceId } : undefined;
  const call = async (request: Record<string, unknown>) => {
    options.assertCurrent();
    const status = await invokeCommand<UploadStatus>("workspace_file_upload", { ...identity, ...request }, route);
    options.assertCurrent();
    if (status?.transferId !== transferId || status.totalBytes !== totalBytes ||
        !Number.isSafeInteger(status.nextOffset) || status.nextOffset < 0 || status.nextOffset > totalBytes ||
        typeof status.completed !== "boolean") throw new Error("Invalid upload cursor from the workspace");
    return status;
  };
  try {
    let status = await call({ action: "begin", totalBytes, sha256: options.sha256, expectedHash: options.expectedHash });
    while (!status.completed && status.nextOffset < totalBytes) {
      const offset = status.nextOffset;
      const index = offset / 3 * 4;
      if (!Number.isSafeInteger(index)) throw new Error("Invalid binary upload boundary");
      try {
        status = await call({ action: "append", offset, contentBase64: base64.slice(index, index + CHUNK_BASE64) });
      } catch (error) {
        status = await call({ action: "status" });
        if (status.nextOffset === offset) throw error;
      }
      if (status.nextOffset <= offset) throw new Error("Workspace upload made no progress");
    }
    if (!status.completed) {
      try { status = await call({ action: "finish" }); }
      catch (error) {
        if (String(error).includes("FILE_CONFLICT")) throw error;
        status = await call({ action: "status" });
        if (!status.completed) throw error;
      }
    }
    if (!status.completed || status.nextOffset !== totalBytes) throw new Error("Workspace upload is incomplete");
  } catch (error) {
    void invokeCommand("workspace_file_upload", { ...identity, action: "cancel" }, route).catch(() => undefined);
    throw error;
  }
}
