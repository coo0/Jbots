// The macOS permission guide beside System Settings: numbered steps and the
// file to drag into the list (`permissionGuideStore.ts` follows the grants).
//
// A panel that does not activate the app, so System Settings keeps the focus
// and the guide stays visible above it.

import { Application, displays, isAvailable, Window, type WindowOptions, type WindowRef } from "nsh/desktop";
import { computed, effect, Text, untracked, View, type JSX } from "nsh";
import { fileDragHost } from "./fileDragHost";
import { tr } from "./i18n";
import { permissionListLabel } from "./permissionGuideLabels";
import {
  closePermissionGuide,
  installPermissionGuideWindowHost,
  permissionGuide,
  permissionGuideError,
  permissionRestartRequired,
  recheckPermissions,
  reopenPermissionSettings,
  type PermissionGuideStep,
  type ScreenRect,
} from "./permissionGuideStore";
import { palette, radii, space, textStyle, uiFontWeight } from "./theme";
import { Icon } from "./ui/icons";
import { Button, IconButton } from "./ui/primitives";

export const PERMISSION_GUIDE_WINDOW_ID = "openbitfun-permission-guide";
export const PERMISSION_GUIDE_WIDTH = 320;
/** The window follows its content; this only keeps it on the screen. */
const EXPECTED_HEIGHT = 400;
const FILE_ICON_SIZE = 40;

/**
 * Where the guide goes: right of System Settings, else left of it, else over
 * its sidebar. The list the user drops the file into is on the right.
 */
export function permissionGuidePosition(
  settings: ScreenRect,
  areas: ScreenRect[],
  size: { width: number; height: number },
): { x: number; y: number } | null {
  const centerX = settings.x + settings.width / 2;
  const centerY = settings.y + settings.height / 2;
  const area = areas.find(a => centerX >= a.x && centerX < a.x + a.width && centerY >= a.y && centerY < a.y + a.height)
    ?? areas[0];
  if (!area) return null;
  const right = settings.x + settings.width + space.md;
  const left = settings.x - space.md - size.width;
  const x = right + size.width <= area.x + area.width ? right : left >= area.x ? left : area.x + space.md;
  const lowest = area.y + area.height - size.height - space.md;
  return { x, y: Math.max(area.y + space.md, Math.min(settings.y, lowest)) };
}

function workAreas(): ScreenRect[] {
  return [...displays()]
    .sort((a, b) => Number(b.primary) - Number(a.primary))
    .map(({ visibleBounds: b }) => ({ x: b.origin.x, y: b.origin.y, width: b.size.width, height: b.size.height }));
}

function StepLine(props: { index: number; children: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: space.sm }}>
      <Text style={{ ...textStyle("label", { color: palette().accent, tabular: true }), fontWeight: uiFontWeight("600") }}>
        {String(props.index)}
      </Text>
      <Text style={{ ...textStyle("label", { color: palette().text }), flex: 1, minWidth: 0 }}>{props.children}</Text>
    </View>
  );
}

/** The whole card starts the drag; the native view on top draws the icon. */
function FileCard(props: { step: PermissionGuideStep }) {
  return (
    <View
      testID="permission-guide-file"
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: space.md,
        padding: space.md,
        borderRadius: radii.md,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: palette().accentBorder,
        backgroundColor: palette().accentSoft,
      }}
    >
      <View style={{ width: FILE_ICON_SIZE, height: FILE_ICON_SIZE, flexShrink: 0 }} />
      <View style={{ flex: 1, minWidth: 0, gap: space.hair }}>
        <Text style={{ ...textStyle("label", { color: palette().text }), fontWeight: uiFontWeight("600"), numberOfLines: 1, textOverflow: "ellipsis" }}>
          {props.step.fileName}
        </Text>
        <Text style={textStyle("caption", { color: palette().textSecondary })}>{tr("permissionGuide.dragHint")}</Text>
      </View>
      <If when={fileDragHost()}>
        {host => host().FileDrag({
          path: props.step.filePath,
          iconSize: FILE_ICON_SIZE,
          iconInset: space.md,
          accessibilityLabel: `${props.step.fileName} · ${tr("permissionGuide.dragHint")}`,
          testID: "permission-guide-drag",
          style: { position: "absolute", top: 0, right: 0, bottom: 0, left: 0 },
          onDragEnd: event => {
            if (event.accepted) recheckPermissions();
          },
        })}
      </If>
    </View>
  );
}

function Progress(props: { steps: PermissionGuideStep[]; current: number | null }) {
  return (
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.md }} testID="permission-guide-progress">
      {props.steps.map((step, index) => {
        const color = step.granted ? palette().success : index === props.current ? palette().text : palette().textMuted;
        return (
          <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
            <If when={step.granted} else={<Text style={textStyle("caption", { color, tabular: true })}>{String(index + 1)}</Text>}>
              <Icon name="check" size={12} color={color} />
            </If>
            <Text style={textStyle("caption", { color })}>{permissionListLabel(step.list)}</Text>
          </View>
        );
      })}
    </View>
  );
}

export function PermissionGuideContent(props: { onRestart?: () => void }) {
  const status = () => permissionGuide()?.status ?? null;
  const step = computed(() => {
    const value = status();
    return value && value.current !== null ? value.steps[value.current] ?? null : null;
  });
  const restart = () => {
    const value = status();
    return value !== null && permissionRestartRequired(value);
  };
  const title = () => {
    const current = step();
    if (current) return tr("permissionGuide.title", { name: current.fileName });
    return tr("permissionGuide.done");
  };
  // Under `desktop:dev` and in a terminal macOS asks for the program that started it.
  const startedByOther = () => !/openbitfun/i.test(step()?.fileName ?? "openbitfun");
  return (
    <View testID="permission-guide" style={{ flexDirection: "column", backgroundColor: palette().canvas }}>
      <View
        desktop={{ windowDrag: true }}
        style={{ flexDirection: "row", alignItems: "center", gap: space.sm, paddingLeft: space.lg, paddingRight: space.sm, paddingTop: space.sm }}
      >
        <Text style={{ ...textStyle("label", { color: palette().text }), fontWeight: uiFontWeight("600"), flex: 1, minWidth: 0, numberOfLines: 1, textOverflow: "ellipsis" }}>
          {title()}
        </Text>
        <IconButton icon="close" size="xs" accessibilityLabel="permission-guide-close" tooltip={tr("common.close")}
          onPress={() => closePermissionGuide()} />
      </View>
      <View style={{ gap: space.md, paddingHorizontal: space.lg, paddingTop: space.sm, paddingBottom: space.lg }}>
        <If when={(status()?.steps.length ?? 0) > 1}>
          <Progress steps={status()?.steps ?? []} current={status()?.current ?? null} />
        </If>
        <If when={step()}>
          {current => (
            <View style={{ gap: space.md }}>
              <View style={{ gap: space.sm }}>
                <StepLine index={1}>{tr("permissionGuide.stepOpen", { permission: permissionListLabel(current().list) })}</StepLine>
                <StepLine index={2}>{tr("permissionGuide.stepDrag", { name: current().fileName })}</StepLine>
                <StepLine index={3}>{tr("permissionGuide.stepConfirm")}</StepLine>
              </View>
              <FileCard step={current()} />
              <View style={{ gap: space.xs }}>
                <If when={startedByOther()}>
                  <Text testID="permission-guide-started-by" style={textStyle("caption", { color: palette().textSecondary })}>
                    {tr("permissionGuide.startedBy", { name: current().fileName, product: tr("product.name") })}
                  </Text>
                </If>
                <Text style={textStyle("caption", { color: palette().textMuted })}>
                  {`${tr("permissionGuide.hintListed")} ${tr("permissionGuide.hintAdd")}`}
                </Text>
                <If when={current().list === "screen_recording" && permissionGuide()?.scope === "remote_desktop"}>
                  <Text style={textStyle("caption", { color: palette().textMuted })}>{tr("permissionGuide.hintQuit")}</Text>
                </If>
              </View>
              <If when={permissionGuideError()}>
                <Text testID="permission-guide-error" style={textStyle("caption", { color: palette().danger })}>
                  {tr("permissionGuide.unavailable")}
                </Text>
              </If>
              <Button testID="permission-guide-open-settings" label={tr("computerUse.openSettings")} variant="secondary" size="sm"
                onPress={() => void reopenPermissionSettings()} />
            </View>
          )}
        </If>
        <If when={restart()}>
          <View style={{ gap: space.md }}>
            <Text style={textStyle("label", { color: palette().textSecondary })}>
              {tr("permissionGuide.restart", { product: tr("product.name") })}
            </Text>
            <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: space.sm }}>
              <Button testID="permission-guide-later" label={tr("permissionGuide.later")} variant="ghost" size="sm"
                onPress={() => closePermissionGuide()} />
              <Button testID="permission-guide-restart" label={tr("permissionGuide.restartNow")} variant="primary" size="sm"
                onPress={() => props.onRestart?.()} />
            </View>
          </View>
        </If>
      </View>
    </View>
  );
}

export interface PermissionGuideWindowHandle {
  show(): void;
  close(): void;
  moveTo(origin: { x: number; y: number }): void;
  height(): number | null;
}

export interface PermissionGuideWindowDriver {
  open(render: () => JSX.Element, options: WindowOptions, onClose: () => void): PermissionGuideWindowHandle;
  areas(): ScreenRect[];
}

const nshDriver: PermissionGuideWindowDriver = {
  open(render, options, onClose) {
    const ref: WindowRef = Window.open(render, options);
    ref.on("close", onClose);
    return {
      show: () => ref.show(),
      close: () => ref.close(),
      moveTo: origin => {
        const size = ref.state()?.bounds.size;
        if (size) ref.setBounds({ origin, size });
      },
      height: () => ref.state()?.bounds.size.height ?? null,
    };
  },
  areas: workAreas,
};

let driver: PermissionGuideWindowDriver = nshDriver;

/** Replaces the window driver (headless tests). */
export function installPermissionGuideWindowDriver(next: PermissionGuideWindowDriver | null): void {
  driver = next ?? nshDriver;
}

/** Called once from `nshDesktopShell.ts`; returns its stop function. */
export function startPermissionGuideWindow(options: { force?: boolean } = {}): () => void {
  if (!isAvailable && !options.force) return () => undefined;
  let handle: PermissionGuideWindowHandle | null = null;
  let placedBeside = "";
  let stopped = false;

  const position = (settings: ScreenRect | null | undefined) => settings
    ? permissionGuidePosition(settings, driver.areas(), {
      width: PERMISSION_GUIDE_WIDTH,
      height: handle?.height() ?? EXPECTED_HEIGHT,
    })
    : null;

  installPermissionGuideWindowHost({
    show() {
      if (handle) {
        handle.show();
        return;
      }
      const settings = untracked(() => permissionGuide()?.status.settingsWindow);
      const at = position(settings);
      placedBeside = at ? JSON.stringify(settings) : "";
      const opened: PermissionGuideWindowHandle = driver.open(
        () => <PermissionGuideContent onRestart={() => Application.restart()} />,
        {
          id: PERMISSION_GUIDE_WINDOW_ID,
          title: tr("devices.remotePermissionsGrant"),
          kind: "panel",
          titleBar: { style: "hidden", controls: "app" },
          level: "floating",
          workspaces: "all",
          activate: false,
          // A non-activating panel can still take the keyboard on mouse-down.
          // Keep it with System Settings for the password prompt after a drop.
          focusable: false,
          taskbar: false,
          resizable: false,
          minimizable: false,
          maximizable: false,
          sizeToContent: "height",
          defaultSize: { width: PERMISSION_GUIDE_WIDTH, height: EXPECTED_HEIGHT },
          defaultPosition: at ?? "center",
        },
        () => {
          if (handle !== opened) return;
          handle = null;
          closePermissionGuide();
        },
      );
      handle = opened;
    },
    close() {
      const open = handle;
      handle = null;
      open?.close();
    },
  });

  // Follows System Settings when that moves, and otherwise stays where the
  // user put it.
  effect(() => {
    const settings = permissionGuide()?.status.settingsWindow;
    if (!settings || stopped) return;
    untracked(() => {
      const key = JSON.stringify(settings);
      if (!handle || key === placedBeside) return;
      const at = position(settings);
      if (!at) return;
      placedBeside = key;
      handle.moveTo(at);
    });
  });

  return () => {
    stopped = true;
    closePermissionGuide();
    installPermissionGuideWindowHost(null);
  };
}
