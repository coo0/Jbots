import { signal, effect, untracked, View, Text } from "nsh";
import { controllerAccount, controllerDevices, nasInventory, nasInventoryFailed, refreshNasInventory, syncNasDirectory } from "../../controller/controllerStore";
import { JBotsDeviceGlyph, JBotsDeviceStatus } from "../../scenes/JBotsDeviceStatus";
import type { NasInventoryDevice } from "../../controller/controllerPort";
import { tr } from "../../i18n";
import { palette, space, textStyle } from "../../theme";
import { Badge, ConfigSection, Button, focusRingStyle } from "../primitives";

type MobileDirectoryRow = NasInventoryDevice & { formFactor?: "phone" | "tablet" | null };

function mobile(row: NasInventoryDevice) {
  return row.kind === "mobile" || row.kind === "watch";
}

function status(row: MobileDirectoryRow): string {
  const parts = [row.deviceId === controllerAccount()?.deviceId ? tr("devices.thisDevice") : null, row.os];
  if (mobile(row)) parts.push(tr(row.kind === "watch" ? "devices.watchKind"
    : row.formFactor === "tablet" ? "devices.tabletKind" : row.formFactor === "phone" ? "devices.phoneKind" : "devices.mobileKind"));
  parts.push(tr(row.online === null ? "controller.nasPresenceUnknown" : row.online ? "devices.online" : "devices.offline"));
  if (!mobile(row)) {
    const label = row.remoteControlAllowed === null ? tr("controller.nasUnknown")
      : tr(row.remoteControlAllowed ? "devices.remoteControlPermitted" : "devices.remoteControlDenied");
    parts.push(row.online === false && row.remoteControlAllowed !== null ? tr("controller.nasPrevious", { status: label }) : label);
  }
  return parts.filter(Boolean).join(" · ");
}

export function NasDirectory() {
  // Reuse the foreground discovery cadence only while the inventory is mounted.
  effect(() => {
    controllerDevices();
    controllerAccount();
    untracked(() => void refreshNasInventory());
  });
  const expanded = signal<string | null>(null);
  const name = (row: NasInventoryDevice) => row.deviceId === controllerAccount()?.deviceId
    ? controllerAccount()?.deviceName || row.name : row.name;
  const factor = (row: MobileDirectoryRow) => row.formFactor;
  return <ConfigSection title={tr("controller.nasDirectory")} flush
    extra={<Button variant="secondary" label={tr("common.refresh")} onPress={() => {
      const before = controllerDevices();
      void syncNasDirectory().then(() => { if (before === controllerDevices()) void refreshNasInventory(); });
    }} />}>
    <If when={nasInventory()?.full === false}><Text style={textStyle("body")}>{tr("controller.nasLegacyInventory")}</Text></If>
    <Each of={nasInventory()?.devices ?? []} key={row => row.deviceId}>
      {row => <View role="button" testID={`nas-device-${row().deviceId}`}
        accessibilityLabel={`${name(row())} · ${status(row())}`} focusVisibleStyle={focusRingStyle()}
        onPress={() => expanded.set(expanded() === row().deviceId ? null : row().deviceId)}
        style={{ paddingHorizontal: space.md, paddingVertical: space.sm, borderBottomWidth: 1, borderBottomColor: palette().borderSubtle }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm, minHeight: 32 }}>
          <View testID={`device-platform-${row().deviceId}`} style={{ width: 24, alignItems: "center" }}>
            <JBotsDeviceGlyph mobile={mobile(row())} formFactor={factor(row())} />
          </View>
          <View style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: space.sm }}>
            <Text style={{ ...textStyle("body"), flexShrink: 1, numberOfLines: 1, textOverflow: "ellipsis" }}>{name(row())}</Text>
            <If when={row().deviceId === controllerAccount()?.deviceId}><Badge label={tr("devices.thisDevice")} size="xs" /></If>
          </View>
          <View testID={`device-status-${row().deviceId}`}>
            <JBotsDeviceStatus mobile={mobile(row())} online={row().online} allowed={row().remoteControlAllowed} label={status(row())} />
          </View>
        </View>
        <If when={expanded() === row().deviceId}>
          <Text style={{ ...textStyle("caption"), color: palette().textSecondary }}>{status(row())}</Text>
        </If>
      </View>}
    </Each>
    <If when={nasInventoryFailed()}><Text style={textStyle("body")}>{tr("controller.nasRequestError")}</Text></If>
    <If when={!nasInventory() && !nasInventoryFailed()}><Text style={textStyle("body")}>{tr("common.loading")}</Text></If>
  </ConfigSection>;
}
