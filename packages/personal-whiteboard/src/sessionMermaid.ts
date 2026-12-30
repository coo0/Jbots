import { newId } from "./id";

type Converter = typeof import("@excalidraw/mermaid-to-excalidraw").parseMermaidToExcalidraw;
type Reply = { id?: string; url?: string; error?: string };

let requestRuntime: (id: string) => void;
let pending: { id: string; load: Promise<void>; finish: (error?: string) => void } | undefined;

export function installMermaidLoader(request: (id: string) => void) {
  requestRuntime = request;
}

function hasMermaid() {
  return Boolean((globalThis as { mermaid?: unknown }).mermaid);
}

// The runtime belongs to the frame. A reset may change the editor while a
// script is in flight, but all callers on this frame can share its result.
function ensureMermaid(): Promise<void> {
  if (hasMermaid()) return Promise.resolve();
  if (pending) return pending.load;
  const id = newId();
  let finish!: (error?: string) => void;
  const load = new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => finish("Timed out loading Mermaid runtime"), 30_000);
    finish = (error) => {
      if (pending?.id !== id) return;
      clearTimeout(timer);
      pending = undefined;
      if (error) reject(new Error(error));
      else if (!hasMermaid()) reject(new Error("Mermaid runtime failed to initialize"));
      else resolve();
    };
  });
  pending = { id, load, finish };
  try {
    requestRuntime(id);
  } catch (error) {
    finish(String(error));
  }
  return load;
}

export function finishMermaid(reply: Reply) {
  const waiter = pending;
  if (!waiter || waiter.id !== reply.id) return;
  if (reply.error || !reply.url) return waiter.finish(reply.error);
  const script = document.createElement("script");
  script.src = reply.url;
  script.onload = () => waiter.finish();
  script.onerror = () => waiter.finish("Failed to load Mermaid script");
  document.head.append(script);
}

// Both Excalidraw's native paste path and OpenBitFun's insert/proposal path
// must wait for the global before evaluating the converter's Mermaid import.
export const parseMermaidToExcalidraw: Converter = async (...args) => {
  await ensureMermaid();
  const converter = await import("@excalidraw/mermaid-to-excalidraw");
  return converter.parseMermaidToExcalidraw(...args);
};
