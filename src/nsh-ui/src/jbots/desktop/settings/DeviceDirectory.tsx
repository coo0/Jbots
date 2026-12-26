import { Canvas, Path2D, cleanup, computed, effect, signal, View } from "nsh";
import { accountDisplay } from "../../../accountDisplay";
import { invokeCommand, listenEvent } from "../../../bridge";
import { connectorStatus } from "../../../connectorsStore";
import type { FleetDevice } from "../../../fleetTypes";
import { tr } from "../../../i18n";
import { palette, space } from "../../../theme";
import { resolveTooltip } from "../../../ui/primitives";
import { JBotsDeviceGlyph, JBotsDeviceStatus } from "../../shared/components/JBotsDeviceStatus";

export function deviceKindWord(kind: string): string {
  if (kind === "cli") return tr("settings.devicesPage.kindServer");
  if (kind === "container") return tr("settings.devicesPage.kindContainer");
  return tr("settings.devicesPage.kindComputer");
}

/** "Computer · OpenBitFun 2.0.1": what the device is, as quiet secondary text. */
export type DeviceRow = Pick<FleetDevice, "deviceId" | "name" | "hostKind" | "isClientDevice" | "version" | "state">;

export function deviceDetail(device: DeviceRow, info?: DirectoryDeviceStatus): string {
  const kind = info?.controller_only ? tr(device.hostKind === "watch" ? "devices.watchKind"
    : info.device_form_factor === "tablet" ? "devices.tabletKind"
    : info.device_form_factor === "phone" ? "devices.phoneKind" : "devices.mobileKind")
    : deviceKindWord(device.hostKind);
  const parts = [info?.device_os, kind].filter(Boolean);
  if (device.version?.trim()) parts.push(tr("settings.devicesPage.version", { version: device.version }));
  if (info?.device_client_version_code) parts.push(tr("about.jbotsUpdate.build", { build: info.device_client_version_code }));
  return parts.join(" · ");
}

export interface DirectoryDeviceStatus {
  display_name?: string;
  device_alias?: string;
  device_name?: string;
  device_kind?: string;
  device_form_factor?: string;
  device_os?: string;
  device_client_version?: string;
  device_client_version_code?: string;
  controller_only?: boolean;
  is_local?: boolean;
  device_id: string;
  directory_online?: boolean;
  remote_control_allowed?: boolean;
}

export function useDirectoryDeviceStatus() {
  const rows = signal(new Map<string, DirectoryDeviceStatus>());
  const failed = signal(false);
  const account = () => accountDisplay().identity?.accountId;
  let serial = 0;
  async function refresh(id: string) {
    const request = ++serial;
    try {
      const result = await invokeCommand<DirectoryDeviceStatus[]>("account_list_devices");
      if (request !== serial || id !== account()) return;
      failed.set(false);
      rows.set(new Map(result.map(row => [row.device_id, row])));
    } catch {
      if (request !== serial || id !== account()) return;
      failed.set(true);
      rows.set(new Map());
    }
  }
  effect(() => {
    ++serial;
    failed.set(false);
    rows.set(new Map());
    const id = account();
    if (id) void refresh(id);
  });
  cleanup(listenEvent("account://directory-presence-changed", () => {
    const id = account();
    if (id) void refresh(id);
  }));
  cleanup(() => { ++serial; });
  // Management rows must never enter fleetStore or become selectable peers.
  const devices = computed((): DeviceRow[] => Array.from(rows().values(), row => ({
    deviceId: row.device_id,
    name: row.display_name || row.device_alias || row.device_name || row.device_id,
    hostKind: row.device_kind ?? "desktop",
    version: row.device_client_version,
    isClientDevice: row.is_local === true,
    state: row.directory_online == null ? "unknown" : row.directory_online ? "online" : "offline",
  })));
  return { devices, failed, lookup: (deviceId: string) => rows().get(deviceId) };
}

function permissionLabel(allowed?: boolean, offline = false) {
  const permission = tr(allowed === true ? "devices.remoteControlPermitted"
    : allowed === false ? "devices.remoteControlDenied" : "devices.remoteControlUnreported");
  return offline && allowed != null ? tr("devices.lastPermission", { permission }) : permission;
}

export function DirectoryStatus(props: { device: DeviceRow; info?: DirectoryDeviceStatus }) {
  const online = () => props.info?.directory_online;
  const allowed = () => props.device.isClientDevice ? connectorStatus()?.remoteControlAllowed ?? props.info?.remote_control_allowed
    : props.info?.remote_control_allowed;
  const label = () => {
    const state = tr(online() == null ? "common.unknown" : online() ? "settings.devicesPage.online" : "state.offline");
    return props.info?.controller_only ? state : `${state} · ${permissionLabel(allowed(), online() === false)}`;
  };
  return <JBotsDeviceStatus mobile={!!props.info?.controller_only} online={online()} allowed={allowed()} label={label()} />;
}

export function RemoteControlMark(props: { allowed?: boolean; deviceId: string }) {
  const label = () => permissionLabel(props.allowed);
  const path = () => props.allowed === false
    ? "M2 2l20 20M8 6H20a2 2 0 0 1 2 2v8M2 6v10a2 2 0 0 0 2 2h14M8 22h8M12 18v4"
    : "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM8 21h8m-4-4v4"
      + (props.allowed === true ? "M9 10l2 2 4-4" : "M10 8a2 2 0 1 1 2 2v1m0 3h.01");
  const draw = computed(() => {
    const outline = new Path2D(path());
    const color = palette().textSecondary;
    return (cx: import("nsh").CanvasRenderingContext2D, size: { width: number; height: number }) => {
      cx.save();
      cx.scale(size.width / 24, size.height / 24);
      cx.lineWidth = 2;
      cx.lineCap = "round";
      cx.lineJoin = "round";
      cx.strokeStyle = color;
      cx.stroke(outline);
      cx.restore();
    };
  });
  return (
    <View accessibilityLabel={label()} testID={`device-control-${props.deviceId}`} tooltip={resolveTooltip(label())}>
      <Canvas style={{ width: space.md, height: space.md, pointerEvents: "none" }} draw={draw()} />
    </View>
  );
}

export function DirectoryGlyph(props: { device: DeviceRow; info?: DirectoryDeviceStatus }) {
  const detail = () => deviceDetail(props.device, props.info);
  return (
    <View accessibilityLabel={detail()} tooltip={resolveTooltip(detail())}>
      <JBotsDeviceGlyph mobile={!!props.info?.controller_only} formFactor={props.info?.device_form_factor} />
    </View>
  );
}
