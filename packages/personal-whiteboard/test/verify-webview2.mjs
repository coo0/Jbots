// Reproducible native WebView verification for SessionWhiteboard.
// Runs NSH's Windows or macOS host headlessly, injects the
// real bundled session-whiteboard.js and mermaid.min.js without preloading
// Mermaid, and verifies:
//   1. Cold start mounted timing (no Mermaid preloaded)
//   2. Parked WebView2 does not intercept clicks underneath
//   3. Warm park + reset reuse across sessions (Session A -> Session B -> Session A)
//   4. Wrapped lazy Mermaid injection (ExecuteScript ordering) succeeds
//
// Usage (Windows or macOS with pinned nsh installed via pnpm install):
//   node packages/personal-whiteboard/test/verify-webview2.mjs
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn } from 'node:child_process';

const windows = process.platform === 'win32';
if (!windows && process.platform !== 'darwin') {
  console.error('verify-webview2.mjs requires Windows or macOS.');
  process.exit(1);
}

const here = fileURLToPath(new URL('.', import.meta.url));
const repoRoot = resolve(here, '../../..');
const nshUiDir = resolve(repoRoot, 'src/nsh-ui');
const nshBin = resolve(repoRoot, windows ? 'node_modules/.bin/nsh.cmd' : 'node_modules/.bin/nsh');
const wbPath = resolve(nshUiDir, 'assets/vendor/session-whiteboard.js');
const mmPath = resolve(nshUiDir, 'assets/vendor/mermaid-11.17.2/mermaid.min.js');

const probeDir = mkdtempSync(join(tmpdir(), 'obf-whiteboard-wv2-'));
try {
  const wb = readFileSync(wbPath, 'utf8');
  const mm = readFileSync(mmPath, 'utf8');
  const posix = (p) => p.replace(/\\/g, '/');

  writeFileSync(
    join(probeDir, 'nsh.json'),
    JSON.stringify(
      {
        name: 'WhiteboardWebViewProbe',
        id: 'com.openbitfun.whiteboard.probe',
        version: '0.1.0',
        capabilities: {
          host: true,
          webview: { hosts: ['*'] },
          windows: true,
        },
      },
      null,
      2,
    ),
  );

  writeFileSync(
    join(probeDir, 'assets.ts'),
    `export const WB_SCRIPT = ${JSON.stringify(wb)};\nexport const MM_SCRIPT = ${JSON.stringify(mm)};\n`,
  );

  writeFileSync(
    join(probeDir, 'App.tsx'),
    `import { cleanup, computed, mount, signal, Text, View } from "nsh";
import { setRendererAssets } from ${JSON.stringify(posix(resolve(nshUiDir, 'src/documentRenderers')))};
import { installBackendConnection } from ${JSON.stringify(posix(resolve(nshUiDir, 'src/bridge')))};
import type { BackendConnection } from ${JSON.stringify(posix(resolve(nshUiDir, 'src/backendConnection')))};
import { SessionWhiteboard, lastWhiteboardStartupMetrics } from ${JSON.stringify(posix(resolve(nshUiDir, 'src/ui/SessionWhiteboard')))};
import { inspectorBoardOwner, pendingBoardDiagram, type BoardOwner } from ${JSON.stringify(posix(resolve(nshUiDir, 'src/sessionWhiteboard')))};
import { WB_SCRIPT, MM_SCRIPT } from "./assets";

const loadingScene = signal(false);
let releaseScene: () => void;
const allowScene = new Promise<void>(resolve => { releaseScene = resolve; });
const loadingMermaid = signal(false);
const savedDiagram = signal(false);
let releaseMermaid: () => void;
const allowMermaid = new Promise<void>(resolve => { releaseMermaid = resolve; });

const conn: BackendConnection = {
  kind: "tauri",
  state: () => "connected",
  error: () => "",
  lastSeq: () => null,
  ready: async () => ({ version: "probe", platform: "${windows ? "windows" : "macos"}", dataDir: null }),
  subscribe: () => () => {},
  fleet: () => null,
  async invoke(command, args) {
    if (command === "read_bundled_renderer_asset") {
      const assetPath = String((args?.request as { assetPath?: string })?.assetPath ?? "");
      if (assetPath.includes("session-whiteboard.js")) return WB_SCRIPT;
      if (assetPath.includes("mermaid.min.js")) {
        loadingMermaid.set(true);
        await allowMermaid;
        return MM_SCRIPT;
      }
      throw new Error("Unknown asset: " + assetPath);
    }
    if (command === "check_path_exists") {
      const path = (args?.request as { path: string }).path;
      if (loadingMermaid() && path.endsWith("session-a.excalidraw")) {
        loadingScene.set(true);
        await allowScene;
        loadingScene.set(false);
      }
      return false;
    }
    if (command === "write_file_content") {
      const { filePath, content } = args?.request as { filePath: string; content: string };
      if (filePath.endsWith("session-a.excalidraw") && JSON.parse(content).elements.some((e: { type: string }) => e.type === "arrow")) {
        savedDiagram.set(true);
      }
    }
    return null;
  },
};

installBackendConnection(conn);
setRendererAssets({
  mermaidScript: "obf-vendor://assets/vendor/mermaid-11.17.2/mermaid.min.js",
  katexScript: "obf-vendor://assets/vendor/katex-0.16.11/katex.min.js",
  katexStyle: "obf-vendor://assets/vendor/katex-0.16.11/katex.css",
  whiteboardScript: "obf-vendor://assets/vendor/session-whiteboard.js",
});

function makeOwner(id: string): BoardOwner {
  return {
    key: "local/" + id,
    title: "Session " + id,
    sessionId: id,
    workspaceId: "ws-1",
    root: "d:/tmp",
    remote: false,
    device: "local",
    file: id + ".excalidraw",
    connection: conn,
  };
}

function Btn(props: { id: string; label: string; onPress: () => void }) {
  return (
    <View
      testID={props.id}
      role="button"
      accessibilityLabel={props.label}
      onPress={props.onPress}
      style={{ paddingHorizontal: 10, paddingVertical: 6, backgroundColor: "#ddd", borderRadius: 4 }}
    >
      <Text>{props.label}</Text>
    </View>
  );
}

function App() {
  const clicked = signal(0);
  const isMounted = signal(false);
  const status = computed(() => (!inspectorBoardOwner() ? "parked" : isMounted() ? "mounted" : "opening"));
  const timer = setInterval(() => {
    const m = lastWhiteboardStartupMetrics();
    if (m) {
      isMounted.set(m.mountedMs !== undefined);
    }
  }, 25);
  cleanup(() => clearInterval(timer));

  return (
    <View style={{ flex: 1, padding: 8 }}>
      <View style={{ flexDirection: "row", gap: 8 }}>
        <Btn id="open-a" label="Open A" onPress={() => { isMounted.set(false); inspectorBoardOwner.set(makeOwner("session-a")); }} />
        <Btn id="open-b" label="Open B" onPress={() => { isMounted.set(false); inspectorBoardOwner.set(makeOwner("session-b")); }} />
        <Btn id="close-board" label="Close" onPress={() => { isMounted.set(false); inspectorBoardOwner.set(null); }} />
        <Btn id="scene" label="Load scene" onPress={() => releaseScene()} />
        <Btn id="release" label="Release" onPress={() => releaseMermaid()} />
        <Btn
          id="insert-mermaid"
          label="Mermaid"
          onPress={() => {
            const owner = inspectorBoardOwner();
            if (owner) {
              pendingBoardDiagram.set({ owner, source: "graph LR\\n  A[Start] --> B[End]", id: "m-" + owner.sessionId });
            }
          }}
        />
      </View>
      <Text testID={"status-" + status()}>{status()}</Text>
      <Text testID={loadingScene() ? "scene-loading" : "scene-idle"}>Scene</Text>
      <Text testID={loadingMermaid() ? "mermaid-loading" : "mermaid-idle"}>Mermaid runtime</Text>
      <Text testID={savedDiagram() ? "diagram-saved" : "diagram-empty"}>Saved drawing</Text>
      <Text testID={"under-clicked-" + clicked()}>{"clicked:" + clicked()}</Text>
      <View style={{ flex: 1, position: "relative" }}>
        <Btn id="under-parked-btn" label="Under" onPress={() => clicked.set(clicked() + 1)} />
        <View style={{
          position: "absolute",
          left: inspectorBoardOwner() ? 0 : -40000,
          top: 0,
          width: 800,
          height: 500,
          visibility: inspectorBoardOwner() ? "visible" : "hidden",
          pointerEvents: inspectorBoardOwner() ? "auto" : "none",
        }}>
          <SessionWhiteboard />
        </View>
      </View>
    </View>
  );
}

mount(() => <App />);
`,
  );

  writeFileSync(
    join(probeDir, 'verify.test.tsx'),
    `import { expect, open, test } from "nsh/test";

test("native cold start, park+reset warm reuse, and a Mermaid load spanning a session change", async () => {
  const app = await open("./App.tsx", { width: 1000, height: 700 });
  await app.waitFor("Open A", { timeout: 10000 });
  await app.press("Open A");
  await app.waitFor("id:status-mounted", { timeout: 45000 });
  expect(app.shows("id:mermaid-idle")).toBe(true);

  await app.press("Close");
  await app.waitFor("id:status-parked");
  await app.press("Under");
  await app.waitFor("id:under-clicked-1");

  await app.press("Open B");
  await app.waitFor("id:status-mounted", { timeout: 15000 });

  await app.press("Mermaid");
  await app.waitFor("id:mermaid-loading");
  expect(app.shows("session-whiteboard-editor")).toBe(true);
  await app.press("Open A");
  await app.waitFor("id:scene-loading");
  expect(app.shows("session-whiteboard-editor")).toBe(false);
  await app.press("Load scene");
  await app.waitFor("id:status-mounted", { timeout: 15000 });
  await app.press("Mermaid");
  await app.press("Release");
  await app.waitFor("id:diagram-saved", { timeout: 15000 });

  await app.press("Close");
  await app.waitFor("id:status-parked");
  await app.press("Open A");
  await app.waitFor("id:status-mounted", { timeout: 15000 });

  await app.press("Close");
  await app.waitFor("id:status-parked");
  await app.press("Under");
  await app.waitFor("id:under-clicked-2");
});
`,
  );

  const code = await new Promise((resolveExit) => {
    const args = ['test', '--target', windows ? 'windows' : 'macos', '--headless', '-v', 'verify.test.tsx'];
    const child = spawn(windows ? 'cmd.exe' : nshBin, windows ? ['/c', nshBin, ...args] : args, {
      cwd: probeDir,
      stdio: 'inherit',
      windowsHide: true,
    });
    child.on('exit', (c) => resolveExit(c ?? 1));
  });
  process.exitCode = code;
} finally {
  rmSync(probeDir, { recursive: true, force: true });
}
