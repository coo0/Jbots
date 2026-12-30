import { host } from "nsh";
import { invokeCommand } from "../bridge";

const BUNDLED_VENDOR_PREFIX = "obf-vendor://";

export async function resolveBrowserAsset(asset: string): Promise<string> {
  const url = await host.call<string | null>("openbitfun.documentRendererAsset", { asset });
  if (!url || !/^https?:\/\//i.test(url)) throw new Error("The browser host did not resolve a document asset");
  return url;
}

export async function readRendererAsset(url: string): Promise<string> {
  if (url.startsWith(BUNDLED_VENDOR_PREFIX)) {
    return invokeCommand<string>("read_bundled_renderer_asset", {
      assetPath: url.slice(BUNDLED_VENDOR_PREFIX.length),
    });
  }
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 30_000);
  try {
    const response = await fetch(url, { signal: controller.signal });
    if (!response.ok) throw new Error(`Document renderer asset answered ${response.status}`);
    return await response.text();
  } finally {
    clearTimeout(timer);
  }
}

type CachedAsset = { url: string; load: Promise<string> };

let echartsScript: CachedAsset | undefined;
let whiteboardScript: CachedAsset | undefined;
let mermaidScript: CachedAsset | undefined;

function readCachedAsset(
  slot: () => CachedAsset | undefined,
  assign: (next: CachedAsset | undefined) => void,
  url: string,
): Promise<string> {
  const existing = slot();
  if (existing?.url === url) return existing.load;
  const load = readRendererAsset(url);
  assign({ url, load });
  void load.catch(() => {
    if (slot()?.load === load) assign(undefined);
  });
  return load;
}

/** The same full ECharts distribution is used by both native figure views. */
export function readEchartsScript(url: string): Promise<string> {
  return readCachedAsset(() => echartsScript, next => { echartsScript = next; }, url);
}

/** Share the parsed whiteboard runtime string across opens and the headless renderer. */
export function readWhiteboardScript(url: string): Promise<string> {
  return readCachedAsset(() => whiteboardScript, next => { whiteboardScript = next; }, url);
}

/** Share the Mermaid runtime string across on-demand whiteboard inserts and the headless renderer. */
export function readMermaidScript(url: string): Promise<string> {
  return readCachedAsset(() => mermaidScript, next => { mermaidScript = next; }, url);
}
