import { fileSave as browserSave } from "browser-fs-access";
import { newId } from "./id";

export { fileOpen, supported } from "browser-fs-access";

type ExportReply = { id: string; cancelled?: boolean; error?: string };
type Post = (type: string, payload: Record<string, unknown>) => void;
let exporter: { post: Post } | undefined;
const pending = new Map<string, (reply: ExportReply) => void>();

export function enableFileExport(post: Post) {
  exporter = { post };
}

export function finishFileExport(reply: ExportReply) {
  const finish = pending.get(reply.id);
  pending.delete(reply.id);
  finish?.(reply);
}

export function resetFileExport() {
  exporter = undefined;
  for (const [id, finish] of pending) finish({ id, cancelled: true });
  pending.clear();
}

export function readDataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

export const fileSave: typeof browserSave = async (...args) => {
  const session = exporter;
  if (!session) return browserSave(...args);
  const [source, options] = args;
  const fileName = (Array.isArray(options) ? options[0] : options)?.fileName;
  const blob = source instanceof Response ? await source.blob() : await source;
  const id = newId();
  const base64 = (await readDataUrl(blob)).split(",")[1];
  if (session !== exporter) throw new DOMException("Cancelled", "AbortError");
  await new Promise<void>((resolve, reject) => {
    pending.set(id, reply => {
      if (reply.cancelled) reject(new DOMException("Cancelled", "AbortError"));
      else if (reply.error) reject(new Error(reply.error));
      else resolve();
    });
    session.post("exportFile", { id, fileName, base64 });
  });
  return null;
};
