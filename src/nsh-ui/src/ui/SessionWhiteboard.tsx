import {
  cleanup,
  effect,
  openUrl,
  Picker,
  platform,
  signal,
  untracked,
  View,
  WebView,
  type Size,
  type WebViewRef,
} from "nsh";
import { UiTheme } from "../../../../design-system/packages/nsh-ui/src/appearance";
import { Button, IconButton } from "../../../../design-system/packages/nsh-ui/src/controls";
import { Alert, Empty, LoadingState } from "../../../../design-system/packages/nsh-ui/src/feedback";
import { ToolbarGroup } from "../../../../design-system/packages/nsh-ui/src/navigation";
import { rendererAssets } from "../documentRenderers";
import { listenEvent, localBinaryFileExport } from "../bridge";
import { runningTurnOf } from "../state";
import { currentLocale, localizeHostError, tr } from "../i18n";
import {
  attachBoardSnapshot,
  boardDocument,
  invalidateBoardReviews,
  pendingBoardDiagram,
  requestedBoardReview,
  type BoardReviewRequest,
  inspectorBoardOwner,
  type BoardOwner,
  type SessionBoardFile,
} from "../sessionWhiteboard";
import { componentAppearance, palette, resolvedScheme, space } from "../theme";
import { readMermaidScript, readWhiteboardScript, resolveBrowserAsset } from "./documentRendererAssets";
import { Icon } from "./icons";
import { SessionTypingTarget } from "./SessionKeyboard";
import { toolBarStyle } from "./workbenchLayout";
import { pushToast } from "./overlays";
import { BoardProposalPreview, readBoardPreview, type BoardPreview } from "./BoardProposalPreview";

// Excalidraw owns the image settings and encoding. Only the controller shell
// chooses the save destination, including for a board on a remote workspace.
const exportTypes = new Map([
  ["png", "image/png"],
  ["svg", "image/svg+xml"],
  ["excalidrawlib", "application/vnd.excalidrawlib+json"],
  ["excalidraw", "application/vnd.excalidraw+json"],
]);

const WARM_IDLE_EVICT_MS = 5 * 60 * 1000;
const MOUNT_TIMEOUT_MS = 45_000;

export interface WhiteboardStartupMetrics {
  openAt: number;
  availableMs?: number;
  scriptReadyMs?: number;
  sceneReadyMs?: number;
  frameLoadedMs?: number;
  guestReadyMs?: number;
  initSentMs?: number;
  mountedMs?: number;
  reused: boolean;
  mermaidLoadedOnDemand: boolean;
}

let lastStartupMetrics: WhiteboardStartupMetrics | null = null;
let cachedWebViewAvailable: true | null = null;

export function lastWhiteboardStartupMetrics(): WhiteboardStartupMetrics | null {
  return lastStartupMetrics ? { ...lastStartupMetrics } : null;
}

function nowMs() {
  return typeof performance !== "undefined" && typeof performance.now === "function"
    ? performance.now()
    : Date.now();
}

function boardHtml(scripts: string[] = []) {
  const esc = (u: string) => u.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
  const origins = [...new Set(scripts.map(u => new URL(u).origin))];
  const scriptOrigin = origins.length > 0 ? origins.join(" ") : "'none'";
  const csp = `default-src 'none'; script-src ${scriptOrigin}; style-src 'unsafe-inline'; font-src data: blob:; img-src data: blob:; connect-src data: blob:`;
  const tags = scripts.map(u => `<script src="${esc(u)}"></script>`).join("");
  return `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
    <meta http-equiv="Content-Security-Policy" content="${csp}"><style>html,body,#root{height:100%;margin:0;overflow:hidden}</style>
    </head><body><div id="root"></div>${tags}</body></html>`;
}

function boardAppearance() {
  return {
    dark: resolvedScheme() === "dark",
    noteStyle: {
      paper: palette().warningSoft,
      border: palette().warningBorder,
    },
  };
}

function ownerIdentity(owner: BoardOwner) {
  return JSON.stringify([owner.key, owner.workspaceId, owner.root]);
}

async function ensureWebViewAvailable(): Promise<boolean> {
  if (cachedWebViewAvailable) return true;
  const available = await WebView.available();
  if (available) cachedWebViewAvailable = true;
  return available;
}

function wrapMermaidInjection(source: string, id: string): string {
  const ready = JSON.stringify(JSON.stringify({ channel: "session-whiteboard", type: "mermaidReady", id }));
  const loaded = JSON.stringify(JSON.stringify({ channel: "session-whiteboard", type: "mermaidLoaded", id }));
  return (
    `try{\n${source}\n;` +
    `window.nsh?.postMessage(${loaded});` +
    `window.postMessage(${ready},"*");` +
    `}catch(e){` +
    `var msg=JSON.stringify({channel:"session-whiteboard",type:"mermaidReady",id:${JSON.stringify(id)},error:String(e)});` +
    `window.nsh?.postMessage(JSON.stringify({channel:"session-whiteboard",type:"mermaidLoadFailed",id:${JSON.stringify(id)}}));` +
    `window.postMessage(msg,"*");` +
    `}`
  );
}

export function SessionWhiteboard(props: { onIdleEvicted?: () => void } = {}) {
  const owner = inspectorBoardOwner;
  const isWeb = platform.os === "web";

  const html = signal("");
  const mounted = signal(false);
  const loadingStage = signal<"editor" | "scene" | "mounting">("editor");
  const typingTarget = SessionTypingTarget();
  const notice = signal<string | null>("");
  const failed = signal(false);
  const busy = signal(false);
  const preview = signal<BoardPreview | null>(null);
  const viewport = signal<Size>({ width: 0, height: 0 });
  const activeOwner = signal<BoardOwner | null>(null);
  const docState = signal<"loading" | "ready" | "saving" | "error" | "conflict">("loading");

  let activeDoc: SessionBoardFile | null = null;
  let releaseDoc: (() => void) | null = null;
  let activeKey: string | null = null;
  let activeConnection: BoardOwner["connection"] | null = null;
  let inFlight: BoardReviewRequest | null = null;

  let frame: WebViewRef | null = null;
  let script = "";
  let frameLoaded = false;
  let scriptInjected = false;
  let guestReady = false;
  let guestInitialized = false;
  let mermaidLoadedOnFrame = false;
  let sceneReady = false;
  let initSent = false;
  let disposed = false;
  let inserting = "";
  let opening = 0;
  let deadline: ReturnType<typeof setTimeout> | undefined;
  let idleTimer: ReturnType<typeof setTimeout> | undefined;
  let currentMetrics: WhiteboardStartupMetrics | null = null;

  function clearIdleTimer() {
    if (idleTimer !== undefined) {
      clearTimeout(idleTimer);
      idleTimer = undefined;
    }
  }

  function clearDeadline() {
    if (deadline !== undefined) {
      clearTimeout(deadline);
      deadline = undefined;
    }
  }

  function send(type: string, fields: Record<string, unknown> = {}) {
    frame?.postMessage(JSON.stringify({ channel: "session-whiteboard", type, requestId: opening, ...fields }));
  }

  function evictWarmWebView() {
    clearIdleTimer();
    clearDeadline();
    frame = null;
    script = "";
    frameLoaded = false;
    scriptInjected = false;
    guestReady = false;
    guestInitialized = false;
    mermaidLoadedOnFrame = false;
    sceneReady = false;
    initSent = false;
    html.set("");
  }

  function ownRequest() {
    const current = activeOwner();
    const r = requestedBoardReview();
    if (!current || !r) return null;
    return r.owner.key === current.key && r.owner.connection === current.connection ? r : null;
  }

  function finishRequest(request: BoardReviewRequest | null) {
    if (request && requestedBoardReview() === request) requestedBoardReview.set(null);
    if (inFlight === request) inFlight = null;
  }

  function closePreview() {
    if (!preview()) return;
    preview.set(null);
    send("closePreview");
  }

  function isCurrent(ticket: number) {
    return !disposed && ticket === opening;
  }

  function reportError(message: string | null, ticket = opening) {
    if (isCurrent(ticket)) {
      notice.set(message);
      busy.set(false);
    }
  }

  function tryInjectScript() {
    if (isWeb || !frame || !frameLoaded || !script || scriptInjected) return;
    scriptInjected = true;
    frame.injectJavaScript(script);
  }

  function trySendInit(ticket: number) {
    if (disposed || ticket !== opening || !guestReady || !sceneReady || initSent || !frame || !activeDoc) return;
    initSent = true;
    if (currentMetrics) {
      currentMetrics.initSentMs = Math.round(nowMs() - currentMetrics.openAt);
    }
    loadingStage.set("mounting");
    const type = guestInitialized ? "reset" : "init";
    guestInitialized = true;
    send(type, {
      scene: activeDoc.scene,
      libraryIO: true,
      fileExport: !!localBinaryFileExport(),
      previewFormat: isWeb ? "svg" : "png",
      lang: currentLocale(),
      ...boardAppearance(),
    });
  }

  function detachDocument() {
    if (inFlight) finishRequest(inFlight);
    const pending = ownRequest();
    if (pending) finishRequest(pending);
    releaseDoc?.();
    releaseDoc = null;
    activeDoc = null;
    activeKey = null;
    activeOwner.set(null);
    docState.set("loading");
    inserting = "";
    preview.set(null);
    mounted.set(false);
    busy.set(false);
    failed.set(false);
    notice.set("");
  }

  async function openBoard(target: BoardOwner, doc: SessionBoardFile, readDisk = true, forceRecreate = false) {
    // Retire the previous editor before waiting for a possibly remote read.
    if (guestInitialized && initSent) send("park");
    const ticket = ++opening;
    clearIdleTimer();
    clearDeadline();
    if (inFlight) finishRequest(inFlight);
    mounted.set(false);
    busy.set(false);
    failed.set(false);
    notice.set("");
    inserting = "";
    preview.set(null);
    sceneReady = false;
    initSent = false;

    const canReuse = !forceRecreate && Boolean(html()) && guestInitialized && frame !== null;
    const metrics: WhiteboardStartupMetrics = {
      openAt: nowMs(),
      reused: canReuse,
      mermaidLoadedOnDemand: mermaidLoadedOnFrame,
    };
    currentMetrics = metrics;
    lastStartupMetrics = metrics;
    loadingStage.set(canReuse ? "scene" : "editor");

    if (forceRecreate || (activeConnection && activeConnection !== target.connection)) {
      evictWarmWebView();
    }
    activeConnection = target.connection;

    const assets = rendererAssets();
    const asset = assets?.whiteboardScript;
    if (!asset) {
      failed.set(true);
      finishRequest(ownRequest());
      reportError(tr("board.unavailable"));
      return;
    }

    // Start scene loading immediately in parallel with WebView creation and script loading.
    const sceneTask = (readDisk && !doc.dirty ? doc.load() : Promise.resolve()).then(() => {
      if (disposed || ticket !== opening) return;
      sceneReady = true;
      metrics.sceneReadyMs = Math.round(nowMs() - metrics.openAt);
      if (guestReady) loadingStage.set("mounting");
      trySendInit(ticket);
    });

    if (canReuse) {
      deadline = setTimeout(() => {
        if (!disposed && ticket === opening && !mounted()) {
          evictWarmWebView();
          failed.set(true);
          finishRequest(ownRequest());
          reportError(tr("board.unavailable"));
        }
      }, MOUNT_TIMEOUT_MS);
      try {
        await sceneTask;
      } catch (e) {
        if (isCurrent(ticket)) {
          clearDeadline();
          failed.set(true);
          finishRequest(ownRequest());
          reportError(String(e), ticket);
        }
      }
      return;
    }

    const availableTask = ensureWebViewAvailable().then((ok) => {
      if (!ok) throw new Error(tr("board.unavailable"));
      metrics.availableMs = Math.round(nowMs() - metrics.openAt);
      // Kick off native WebView creation immediately without waiting for scripts or scene.
      if (!disposed && ticket === opening && !isWeb && !html()) {
        html.set(boardHtml([]));
      }
    });

    const scriptTask = isWeb
      ? resolveBrowserAsset(asset).then((url) => {
          if (disposed || ticket !== opening) return;
          metrics.scriptReadyMs = Math.round(nowMs() - metrics.openAt);
          if (!html()) html.set(boardHtml([url]));
        })
      : readWhiteboardScript(asset).then((source) => {
          if (disposed || ticket !== opening) return;
          script = source;
          metrics.scriptReadyMs = Math.round(nowMs() - metrics.openAt);
          tryInjectScript();
        });

    deadline = setTimeout(() => {
      if (!disposed && ticket === opening && !mounted()) {
        evictWarmWebView();
        failed.set(true);
        finishRequest(ownRequest());
        reportError(tr("board.unavailable"));
      }
    }, MOUNT_TIMEOUT_MS);

    try {
      await Promise.all([availableTask, scriptTask, sceneTask]);
    } catch (e) {
      if (isCurrent(ticket)) {
        clearDeadline();
        evictWarmWebView();
        failed.set(true);
        finishRequest(ownRequest());
        reportError(localizeHostError(e), ticket);
      }
    }
  }

  async function reload() {
    const ticket = opening;
    const current = activeOwner();
    const doc = activeDoc;
    if (!current || !doc) return;
    if (doc.dirty) {
      if (doc.state() === "conflict") await doc.recover();
      else await doc.save();
    }
    if (!isCurrent(ticket)) return;
    await openBoard(current, doc, true, failed());
    invalidateBoardReviews(current);
  }

  // Track owner transitions without destroying the warm WebView.
  effect(() => {
    const next = owner();
    if (!next) {
      if (activeKey !== null) {
        if (guestInitialized && initSent) send("park");
        initSent = false;
        opening++;
        clearDeadline();
        detachDocument();
        clearIdleTimer();
        idleTimer = setTimeout(() => {
          if (!disposed && !activeOwner()) {
            evictWarmWebView();
            props.onIdleEvicted?.();
          }
        }, WARM_IDLE_EVICT_MS);
      }
      return;
    }
    clearIdleTimer();
    const nextKey = ownerIdentity(next);
    if (activeKey === nextKey && activeConnection === next.connection && activeDoc) {
      activeOwner.set(next);
      return;
    }
    const connectionChanged = activeConnection !== null && activeConnection !== next.connection;
    detachDocument();
    const entry = boardDocument(next);
    activeDoc = entry.doc;
    releaseDoc = entry.release;
    activeKey = nextKey;
    activeOwner.set(next);
    docState.set(entry.doc.state());
    void openBoard(next, entry.doc, true, connectionChanged);
  });

  // Mirror the current document's state into a stable signal for JSX.
  effect(() => {
    activeOwner();
    docState.set(activeDoc ? activeDoc.state() : "loading");
  });

  const stop = listenEvent<{ sessionId?: string; session_id?: string }>(
    "agentic://dialog-turn-completed",
    async (event, meta) => {
      const current = activeOwner();
      const doc = activeDoc;
      if (
        !current ||
        !doc ||
        !mounted() ||
        (event.sessionId ?? event.session_id) !== current.sessionId ||
        (meta.origin && meta.origin !== current.device)
      )
        return;
      if (busy() || doc.dirty) return;
      const ticket = opening;
      busy.set(true);
      try {
        if ((await doc.load()) && isCurrent(ticket)) {
          await openBoard(current, doc, false, false);
        }
      } catch (e) {
        reportError(localizeHostError(e), ticket);
      } finally {
        if (isCurrent(ticket)) busy.set(false);
      }
    },
  );

  cleanup(() => {
    disposed = true;
    opening++;
    clearIdleTimer();
    clearDeadline();
    detachDocument();
    stop();
    evictWarmWebView();
  });

  effect(() => {
    if (mounted()) send("appearance", boardAppearance());
  });

  effect(() => {
    const current = activeOwner();
    const request = pendingBoardDiagram();
    if (
      !current ||
      !mounted() ||
      !request ||
      request.owner.key !== current.key ||
      request.owner.connection !== current.connection ||
      request.id === inserting
    )
      return;
    inserting = request.id;
    untracked(() => send("mermaid", { id: request.id, source: request.source }));
  });

  effect(() => {
    const request = ownRequest();
    if (!request) return;
    if (failed()) {
      untracked(() => finishRequest(request));
      return;
    }
    if (inFlight === request || !mounted() || busy()) return;
    inFlight = request;
    untracked(() => void dispatchReview(request));
  });

  async function dispatchReview(request: BoardReviewRequest) {
    const ticket = opening;
    const current = activeOwner();
    const doc = activeDoc;
    if (!current || !doc) {
      finishRequest(request);
      return;
    }
    busy.set(true);
    notice.set("");
    try {
      if (request.action === "view") {
        closePreview();
        finishRequest(request);
        busy.set(false);
        return;
      }
      if (preview()?.id !== request.reviewId) closePreview();
      if (doc.state() === "conflict") throw new Error(tr("board.conflict"));
      const latest = await doc.reviewForTurn(request.turnId);
      if (!isCurrent(ticket) || requestedBoardReview() !== request) return;
      if (latest?.id !== request.reviewId || runningTurnOf(current.sessionId, current.device) === request.turnId)
        throw new Error(tr("board.stale"));
      send(request.action === "apply" ? "applyProposal" : "previewProposal", { review: latest });
    } catch (e) {
      if (!isCurrent(ticket)) return;
      finishRequest(request);
      reportError(localizeHostError(e), ticket);
    }
  }

  function attach(scope: string) {
    busy.set(true);
    notice.set("");
    send("attach", { scope });
  }

  async function handleNeedMermaid(id: string) {
    // The guest shares one pending load across resets. Only replacing the
    // frame invalidates its waiter, even if the original document closed.
    const target = frame;
    if (!target) return;
    const mermaidAsset = rendererAssets()?.mermaidScript;
    try {
      if (!mermaidAsset) throw new Error("Mermaid renderer asset unavailable");
      if (isWeb) {
        const url = await resolveBrowserAsset(mermaidAsset);
        if (disposed || frame !== target) return;
        send("mermaidReady", { id, url });
      } else if (mermaidLoadedOnFrame) {
        send("mermaidReady", { id });
      } else {
        const source = await readMermaidScript(mermaidAsset);
        if (disposed || frame !== target) return;
        // Signal readiness in the injection itself to preserve WebView2 ordering.
        target.injectJavaScript(wrapMermaidInjection(source, id));
      }
      if (currentMetrics) currentMetrics.mermaidLoadedOnDemand = true;
    } catch (cause) {
      if (!disposed && frame === target) send("mermaidReady", { id, error: String(cause) });
    }
  }

  async function receive(raw: string) {
    if (disposed) return;
    let m;
    try {
      m = JSON.parse(raw);
    } catch {
      return;
    }
    if (m?.channel !== "session-whiteboard") return;
    if (m.type === "ready") {
      guestReady = true;
      if (currentMetrics && currentMetrics.guestReadyMs === undefined) {
        currentMetrics.guestReadyMs = Math.round(nowMs() - currentMetrics.openAt);
      }
      trySendInit(opening);
      return;
    }
    if (m.type === "needMermaid" && typeof m.id === "string") {
      void handleNeedMermaid(m.id);
      return;
    }
    if (m.type === "mermaidLoaded") {
      mermaidLoadedOnFrame = true;
      return;
    }
    if (m.type === "mermaidLoadFailed") {
      mermaidLoadedOnFrame = false;
      return;
    }
    // Frame-level startup and script loading outlive a document. All editor
    // events must belong to the exact init/reset that owns the active document.
    const ticket = opening;
    if (!initSent || m.requestId !== ticket) return;
    if (m.type === "openLink" && typeof m.url === "string") {
      try {
        const url = new URL(m.url);
        if (!["https:", "http:", "mailto:"].includes(url.protocol)) throw new Error(tr("board.operationFailed"));
        await openUrl(url.href);
      } catch (cause) {
        reportError(localizeHostError(cause), ticket);
      }
      return;
    }
    const current = activeOwner();
    const doc = activeDoc;
    if (!current || !doc) return;
    if (m.type === "exportFile" && typeof m.id === "string") {
      try {
        const exporter = localBinaryFileExport();
        const fileName = typeof m.fileName === "string" ? m.fileName.replace(/[\\/:*?"<>|\x00-\x1f]/g, "_") : "";
        const mimeType = exportTypes.get(fileName.split(".").pop()?.toLowerCase() ?? "");
        if (!exporter || !mimeType || typeof m.base64 !== "string" || !m.base64) throw new Error(tr("board.operationFailed"));
        const outcome = await exporter.run({ title: tr("files.saveFile"), fileName, mimeType, base64: m.base64 });
        if (isCurrent(ticket)) send("exportResult", { id: m.id, cancelled: outcome === "cancelled" });
      } catch (cause) {
        if (isCurrent(ticket)) {
          const message = localizeHostError(cause);
          send("exportResult", { id: m.id, error: message });
          reportError(message);
        }
      }
      return;
    }
    if (m.type === "libraryLoadFailed") reportError(tr("board.libraryFailed"));
    if (m.type === "library" && typeof m.id === "string") {
      let result: { content?: string | null; revision?: string } = {};
      try {
        switch (m.action) {
          case "browse":
            await openUrl("https://libraries.excalidraw.com/");
            if (isCurrent(ticket)) pushToast(tr("board.libraryDownloadHint"), "info");
            break;
          case "pick": {
            const [picked] = await Picker.pickFiles({
              filters: [{ name: "Excalidraw", extensions: ["excalidrawlib", "json"] }],
            });
            if (picked && !picked.file) throw new Error(tr("board.libraryFailed"));
            result.content = picked?.file ? await picked.file.text() : null;
            break;
          }
          case "load":
            result = await doc.readLibrary();
            break;
          case "save":
            if (typeof m.content !== "string" || typeof m.revision !== "string") throw new Error(tr("board.libraryFailed"));
            await doc.writeLibrary(m.content, m.revision);
            break;
          default: return;
        }
        if (isCurrent(ticket)) send("libraryResult", { id: m.id, ...result });
      } catch (cause) {
        if (isCurrent(ticket)) {
          const message = tr("board.libraryFailed") + " · " + String(cause);
          send("libraryResult", { id: m.id, error: message });
          reportError(message);
        }
      }
      return;
    }
    if (m.type === "mounted") {
      clearDeadline();
      mounted.set(true);
      if (currentMetrics && currentMetrics.mountedMs === undefined) {
        currentMetrics.mountedMs = Math.round(nowMs() - currentMetrics.openAt);
        console.info(
          `[whiteboard] mounted in ${currentMetrics.mountedMs}ms ` +
            `(reused=${currentMetrics.reused}, script=${currentMetrics.scriptReadyMs ?? "-"}ms, ` +
            `scene=${currentMetrics.sceneReadyMs ?? "-"}ms, load=${currentMetrics.frameLoadedMs ?? "-"}ms, ` +
            `ready=${currentMetrics.guestReadyMs ?? "-"}ms, init=${currentMetrics.initSentMs ?? "-"}ms)`,
        );
      }
      return;
    }
    if (m.type === "change" && mounted() && typeof m.scene === "string") doc.change(m.scene);
    if (m.type === "previewed" && inFlight?.action === "preview" && inFlight.reviewId === m.id) {
      const drawing = readBoardPreview(m);
      finishRequest(inFlight);
      busy.set(false);
      if (!drawing) {
        send("closePreview");
        reportError(tr("board.operationFailed"));
      } else {
        preview.set(drawing);
      }
    }
    if (m.type === "previewClosed" && m.id === preview()?.id) preview.set(null);
    if (m.type === "alreadyExists" && inFlight?.reviewId === m.id) {
      finishRequest(inFlight);
      busy.set(false);
      pushToast(tr("board.alreadyExists"), "info");
    }
    if (m.type === "stale") {
      finishRequest(inFlight);
      reportError(tr("board.stale"));
    }
    if (m.type === "applied" && inFlight?.action === "apply" && inFlight.reviewId === m.id && typeof m.scene === "string") {
      const request = inFlight;
      doc.change(m.scene);
      try {
        await doc.save();
        if (isCurrent(ticket)) pushToast(tr("board.applied"), "info");
      } catch (e) {
        reportError(localizeHostError(e), ticket);
      } finally {
        if (isCurrent(ticket)) {
          finishRequest(request);
          busy.set(false);
        }
      }
    }
    // A new selection only resolves the previous empty-selection warning.
    if (m.type === "empty") reportError(null);
    if (m.type === "selection" && notice() === null) notice.set("");
    if (m.type === "error") {
      if (m.id && inFlight?.reviewId === m.id) finishRequest(inFlight);
      reportError(tr("board.operationFailed"));
      if (!mounted()) {
        evictWarmWebView();
        failed.set(true);
      }
    }
    if (
      (m.type === "inserted" || m.type === "error") &&
      m.id &&
      m.id === inserting &&
      pendingBoardDiagram()?.id === m.id
    )
      pendingBoardDiagram.set(null);
    if (
      m.type === "attachment" &&
      busy() &&
      (m.scope === "selection" || m.scope === "board") &&
      typeof m.png === "string" &&
      typeof m.scene === "string"
    ) {
      try {
        await attachBoardSnapshot(doc, m.scope, m.scene, m.png);
        if (isCurrent(ticket)) pushToast(tr("board.attached", { session: current.title }), "info");
      } catch (e) {
        reportError(localizeHostError(e), ticket);
      } finally {
        if (isCurrent(ticket)) busy.set(false);
      }
    }
  }

  return (
    <UiTheme.Provider value={componentAppearance()}>
      <View
        testID={activeOwner() ? "session-whiteboard-pane" : undefined}
        style={{ flex: 1, minWidth: 0, minHeight: 0 }}
      >
        <If when={activeOwner()} else={<Empty description={tr("board.needSession")} />}>
          {(item) => (
            <View
              role="toolbar"
              accessibilityLabel={tr("tools.whiteboard")}
              testID={"whiteboard-actions-" + item().sessionId}
              style={toolBarStyle()}
            >
              <ToolbarGroup style={{ flex: 1, flexWrap: "wrap" }}>
                <If
                  when={preview()}
                  else={
                    <>
                      <Button
                        size="sm"
                        variant="quiet"
                        leading={<Icon name="plus" size={space.md} color={palette().textSecondary} />}
                        style={{ paddingHorizontal: space.chip }}
                        label={tr("board.note")}
                        disabled={!mounted() || busy()}
                        onPress={() => {
                          typingTarget?.()?.blur();
                          frame?.focus();
                          send("note");
                        }}
                      />
                      <View style={{ flex: 1 }} />
                      <Button
                        size="sm"
                        variant="quiet"
                        style={{ paddingHorizontal: space.chip }}
                        label={tr("board.attachSelection")}
                        disabled={!mounted() || busy()}
                        onPress={() => attach("selection")}
                      />
                      <Button
                        size="sm"
                        variant="quiet"
                        style={{ paddingHorizontal: space.chip }}
                        label={tr("board.attachWhole")}
                        disabled={!mounted() || busy()}
                        onPress={() => attach("board")}
                      />
                    </>
                  }
                >
                  <Button size="sm" variant="secondary" label={tr("board.closePreview")} onPress={closePreview} />
                </If>
                <IconButton
                  disabled={busy()}
                  icon={<Icon name="refresh" size={space.md} color={palette().textSecondary} />}
                  size="xs"
                  testID="whiteboard-reload"
                  label={tr("board.reload")}
                  tooltip={tr("board.reload")}
                  onPress={() => {
                    const ticket = opening;
                    void reload().catch((e) => reportError(String(e), ticket));
                  }}
                />
              </ToolbarGroup>
            </View>
          )}
        </If>
        <If when={Boolean(activeOwner()) && (notice() !== "" || docState() === "error" || docState() === "conflict")}>
          <Alert
            tone={docState() === "conflict" ? "warning" : "danger"}
            message={notice() === null ? tr("board.empty") : notice() || tr(docState() === "conflict" ? "board.conflict" : "board.saveFailed")}
            style={{ marginHorizontal: space.sm }}
          />
        </If>
        <If when={Boolean(activeOwner()) && !mounted() && !failed()}>
          <LoadingState
            label={
              loadingStage() === "scene"
                ? tr("board.stageScene")
                : loadingStage() === "mounting"
                  ? tr("board.stageMounting")
                  : tr("board.stageEditor")
            }
            style={{ alignItems: "center", padding: space.sm }}
          />
        </If>
        <If when={Boolean(html()) && !failed()}>
          <View
            style={{ flex: 1, minWidth: 0, minHeight: 0 }}
            onLayout={(event) => {
              const { width, height } = event.bounds.size;
              if (width !== viewport().width || height !== viewport().height) viewport.set({ width, height });
            }}
          >
            <WebView
              ref={(node) => {
                frame = node;
              }}
              html={html()}
              incognito
              accessibilityLabel="session-whiteboard-editor"
              onLoad={(event) => {
                if (
                  event.url &&
                  !["about:blank", "about:srcdoc"].includes(event.url) &&
                  !event.url.startsWith("data:text/html")
                )
                  return;
                frameLoaded = true;
                if (currentMetrics && currentMetrics.frameLoadedMs === undefined) {
                  currentMetrics.frameLoadedMs = Math.round(nowMs() - currentMetrics.openAt);
                }
                tryInjectScript();
              }}
              onMessage={(event) => void receive(event.data)}
              onError={() => {
                preview.set(null);
                evictWarmWebView();
                failed.set(true);
                reportError(tr("board.unavailable"));
              }}
              accessibilityElementsHidden={!mounted() || Boolean(preview())}
              style={
                !mounted() || preview()
                  ? { position: "absolute", left: -40000, top: 0, width: viewport().width, height: viewport().height }
                  : { flex: 1, minWidth: 0, minHeight: 0, backgroundColor: palette().canvas }
              }
            />
            <If when={activeOwner() && preview()}>
              {(drawing) => (
                <BoardProposalPreview
                  preview={drawing()}
                  viewport={viewport()}
                  onClose={closePreview}
                  onError={() => reportError(tr("board.operationFailed"))}
                />
              )}
            </If>
          </View>
        </If>
      </View>
    </UiTheme.Provider>
  );
}
