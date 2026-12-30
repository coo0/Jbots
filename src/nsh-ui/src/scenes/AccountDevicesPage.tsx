// Settings › Account › Devices and chat apps (visual spec §4.9, ux-redesign §3.8).
//
// Two sections that match what their controls do. Devices: the account's
// devices as informative rows, then this device's own switch (may the others
// control it) and "Open on your phone", whose address and QR open in a sheet.
// Chat apps: account-level Telegram, Feishu and WeChat channels projected by
// the Fleet entry (`fleet_bots`), each with its live host device, pause/resume,
// E2E peer migration, and live/offline unbind actions. Older 2.0 hosts fall
// back cleanly to local status.

import { cleanup, computed, effect, lifecycle, platform, signal, Text, untracked, View } from "nsh";
import { backendConnection, checkLocalDesktopSetup, localDesktopSettingsAvailable } from "../bridge";
import {
  deviceDetail, deviceKindWord, DirectoryGlyph, DirectoryStatus, RemoteControlMark, useDirectoryDeviceStatus,
  type DeviceRow, type DirectoryDeviceStatus,
} from "../jbots/desktop/settings/DeviceDirectory";
import { accountDisplay } from "../accountDisplay";
import { formatCount } from "../format";
import {
  connectorBusy,
  connectorError,
  connectorNotice,
  connectorStatus,
  connectorsLoading,
  connectorsSupported,
  defaultBotHostId,
  ensureConnectors,
  holdFleetBotsWatch,
  feishuAppId,
  feishuAppSecret,
  fleetBots,
  forceUnbindBotChannel,
  loadConnectors,
  migrateBotChannel,
  onlineBotHostCandidates,
  openRemoteDisclaimer,
  pauseBotChannel,
  pollWeixinQr,
  refreshConnectorStatus,
  remoteControlSaving,
  resumeBotChannel,
  saveAndConnectFeishu,
  saveAndConnectTelegram,
  selectedBotHostId,
  setRemoteControlAllowed,
  startWeixinQr,
  stopBotConnector,
  telegramToken,
  unbindBotChannel,
  weixinQr,
  weixinVerifyCode,
  type FleetBotChannelView,
} from "../connectorsStore";
import { openRenameDevice } from "../deviceActions";
import { fleetDevices } from "../fleetStore";
import { isViewerMachine, unnamedHostLabel } from "../shared/deviceScope";
import { localizeHostError, tr } from "../i18n";
import { loadObpStatus, obpStatus } from "../obpStore";
import {
  checkPermissions,
  closePermissionGuide,
  missingPermissions,
  permissionGuide,
  permissionGuideAvailable,
  remoteDesktopPermissions,
  startPermissionGuide,
} from "../permissionGuideStore";
import { permissionListLabel } from "../permissionGuideLabels";
import { superAgentUi } from "../productGates";
import {
  formatRemoteDesktopError,
  remoteDesktopUiAvailable,
  loadRemoteDesktopUnlockStatus,
  remoteDesktopUnlockLoaded,
  remoteDesktopUnlockSaving,
  remoteDesktopUnlockStatus,
  saveRemoteDesktopUnlock,
} from "../remoteDesktopStore";
import { compactLayout, layout, palette, space, textStyle } from "../theme";
import { deviceException, stateColor, StateMark } from "../ui/fleet";
import { Icon, type IconName } from "../ui/icons";
import {
  FloatingNotice,
  ModalDialog,
  SelectDropdown,
  pushToast,
  type DropdownMenuItem,
  type SelectDropdownOption,
} from "../ui/overlays";
import { Badge, Button, ConfigRow, ConfigSection, IconButton, InlineBanner, InputBox, ToggleSwitch } from "../ui/primitives";
import { MoreMenu, QrCodeView } from "../ui/studio";
import { ObpPairingCard } from "./ObpPairingCard";
import { productService } from "../productLinks";
import { webControllerUrl } from "../phoneStore";
import { UseOnPhonePanel } from "./UseOnPhonePanel";

type ChannelId = "telegram" | "feishu" | "weixin";
type BannerOwner = ChannelId | "page" | "device" | "migrate" | "unbind";

interface MigrateTarget {
  channel: ChannelId;
  fromDeviceId: string;
  fromDeviceName: string;
}

interface UnbindTarget {
  channel: ChannelId;
  deviceId?: string;
  deviceName: string;
  force: boolean;
}

const activeChannelModal = signal<ChannelId | null>(null);
const migrateModal = signal<MigrateTarget | null>(null);
const migrateToDeviceId = signal<string>("");
const unbindModal = signal<UnbindTarget | null>(null);
const connectorBannerOwner = signal<BannerOwner>("page");
const phoneSheetOpen = signal(false);

function channelLabel(channel: ChannelId): string {
  if (channel === "telegram") return tr("devices.telegram");
  if (channel === "feishu") return tr("devices.feishu");
  return tr("devices.wechat");
}

function hostDisplayLabel(deviceName: string | undefined, isClientDevice: boolean): string {
  if (isViewerMachine(isClientDevice)) return tr("devices.thisDevice");
  return deviceName?.trim() || unnamedHostLabel();
}

function openChannelModal(channel: ChannelId, preferredHostId?: string): void {
  connectorNotice.set("");
  connectorError.set("");
  if (channel === "weixin") {
    weixinQr.set(null);
    weixinVerifyCode.set("");
  }
  const host = preferredHostId || defaultBotHostId();
  if (host) {
    selectedBotHostId.set(host);
  }
  connectorBannerOwner.set(channel);
  activeChannelModal.set(channel);
}

function closeChannelModal(): void {
  activeChannelModal.set(null);
  connectorBannerOwner.set("page");
  connectorNotice.set("");
  connectorError.set("");
}

function openMigrateModal(channel: ChannelId, view: FleetBotChannelView): void {
  if (!view.ownerDeviceId) return;
  const targets = onlineBotHostCandidates().filter(c => c.deviceId !== view.ownerDeviceId);
  connectorNotice.set("");
  connectorError.set("");
  connectorBannerOwner.set("migrate");
  migrateToDeviceId.set(targets[0]?.deviceId ?? "");
  migrateModal.set({
    channel,
    fromDeviceId: view.ownerDeviceId,
    fromDeviceName: hostDisplayLabel(view.ownerDeviceName, view.ownerIsClientDevice),
  });
}

function closeMigrateModal(): void {
  migrateModal.set(null);
  connectorBannerOwner.set("page");
  connectorError.set("");
}

function openUnbindModal(channel: ChannelId, view: FleetBotChannelView, force: boolean): void {
  connectorNotice.set("");
  connectorError.set("");
  connectorBannerOwner.set("unbind");
  unbindModal.set({
    channel,
    deviceId: view.ownerDeviceId,
    deviceName: hostDisplayLabel(view.ownerDeviceName, view.ownerIsClientDevice),
    force,
  });
}

function closeUnbindModal(): void {
  unbindModal.set(null);
  connectorBannerOwner.set("page");
  connectorError.set("");
}

/**
 * Runs a page-level connector action. Its confirmation is a toast, so nothing
 * on the page moves; an error stays inline under the owning section.
 */
async function runPageAction(owner: "page" | "device", action: () => Promise<void>): Promise<void> {
  connectorBannerOwner.set(owner);
  connectorNotice.set("");
  await action();
  const notice = connectorNotice();
  if (notice && activeChannelModal() === null && migrateModal() === null && unbindModal() === null) {
    pushToast(localizeHostError(notice), "success");
    connectorNotice.set("");
  }
}

const CHANNEL_KEYWORDS: Record<ChannelId, readonly string[]> = {
  telegram: ["telegram"],
  feishu: ["feishu", "lark"],
  weixin: ["weixin", "wechat"],
};

/** Legacy fallback: the chat app whose bot this device runs on older backends without `fleet_bots`. */
function legacyActiveChannel(): ChannelId | null {
  const connected = (connectorStatus()?.botConnected ?? "").toLowerCase();
  if (!connected) return null;
  for (const id of Object.keys(CHANNEL_KEYWORDS) as ChannelId[]) {
    if (CHANNEL_KEYWORDS[id].some(keyword => connected.includes(keyword))) return id;
  }
  return null;
}

/** Legacy fallback: host reports `Telegram(<chat>)`; show the chat only. */
function legacyConnectedChat(): string {
  const raw = connectorStatus()?.botConnected ?? "";
  const match = /^[^()]*\((.+)\)\s*$/.exec(raw);
  return match ? match[1] : raw;
}

function fleetChannelView(channel: ChannelId): FleetBotChannelView | null {
  const fleet = fleetBots();
  if (!fleet) return null;
  return fleet.channels.find(item => item.botType === channel) ?? null;
}

function fleetChannelDetail(view: FleetBotChannelView): string {
  const device = hostDisplayLabel(view.ownerDeviceName, view.ownerIsClientDevice);
  switch (view.state) {
    case "listening":
      return tr("devices.botStateListening", { device });
    case "awaiting_pairing":
      return view.pairingCode
        ? tr("devices.botStateAwaitingPairingCode", { code: view.pairingCode, device })
        : tr("devices.botStateAwaitingPairing", { device });
    case "stopped":
      return tr("devices.botStateStopped", { device });
    case "login_required":
      return tr("devices.botStateLoginRequired", { device });
    case "host_offline":
      return tr("devices.botStateHostOffline", { device });
    case "error":
      return tr("devices.botStateError", { device });
    default:
      return tr("devices.noBotConnected");
  }
}

function DisconnectButton() {
  return (
    <Button
      label={tr("devices.chatAppDisconnect")}
      variant="secondary"
      size="sm"
      accessibilityLabel="connector-bot-stop"
      disabled={connectorBusy()}
      onPress={() => void runPageAction("page", stopBotConnector)}
    />
  );
}

function candidateIcon(hostKind: string): IconName {
  if (hostKind === "cli" || hostKind === "container") return "server";
  return "laptop";
}

function candidateDescription(hostKind: string, isClientDevice: boolean): string {
  const parts: string[] = [];
  if (isViewerMachine(isClientDevice)) parts.push(tr("devices.thisDevice"));
  parts.push(deviceKindWord(hostKind));
  return parts.join(" · ");
}

/**
 * Host selector shown inside Connect modals when `fleet_bots` is active.
 * Pre-selects the backend's recommended host; collapses to a quiet summary
 * line when only one online device can host bots.
 */
function HostPickerField(props: { channel: ChannelId }) {
  const candidates = () => onlineBotHostCandidates();
  const options = (): SelectDropdownOption<string>[] =>
    candidates().map(cand => ({
      value: cand.deviceId,
      label: cand.deviceName,
      description: candidateDescription(cand.hostKind, cand.isClientDevice),
      icon: candidateIcon(cand.hostKind),
    }));
  const singleHostName = () => {
    const first = candidates()[0];
    return first ? hostDisplayLabel(first.deviceName, first.isClientDevice) : "";
  };

  return (
    <If when={fleetBots() !== null}>
      <View style={{ width: "100%", gap: space.xs }}>
        <If when={candidates().length === 0}>
          <InlineBanner tone="warning" message={tr("devices.botHostNoneOnline")} />
        </If>
        <If when={candidates().length === 1}>
          <Text style={textStyle("caption", { color: palette().textMuted })}>
            {tr("devices.botHostSummary", { device: singleHostName() })}
          </Text>
        </If>
        <If when={candidates().length > 1}>
          <View style={{ gap: space.xs }}>
            <Text style={textStyle("label", { color: palette().textSecondary })}>
              {tr("devices.botHostLabel")}
            </Text>
            <SelectDropdown
              fullWidth
              options={options()}
              value={selectedBotHostId() || defaultBotHostId()}
              accessibilityLabel={`connector-host-select-${props.channel}`}
              disabled={connectorBusy()}
              onChange={nextId => {
                selectedBotHostId.set(nextId);
                if (props.channel === "weixin" && weixinQr()) {
                  weixinQr.set(null);
                  weixinVerifyCode.set("");
                }
              }}
            />
          </View>
        </If>
      </View>
    </If>
  );
}

function fleetChannelMenuItems(channel: ChannelId, view: FleetBotChannelView): DropdownMenuItem[] {
  const items: DropdownMenuItem[] = [];
  if (view.canMigrate && view.ownerDeviceId) {
    items.push({
      id: "migrate",
      label: tr("devices.botActionMigrate"),
      icon: "arrow-right",
      disabled: connectorBusy(),
      accessibilityLabel: `channel-migrate-${channel}`,
      onSelect: () => openMigrateModal(channel, view),
    });
  }
  if (!view.canManage && view.state === "host_offline" && onlineBotHostCandidates().length > 0) {
    items.push({
      id: "rebind",
      label: tr("devices.botActionRebindElsewhere"),
      icon: "refresh",
      disabled: connectorBusy(),
      accessibilityLabel: `channel-rebind-${channel}`,
      onSelect: () => openChannelModal(channel),
    });
  }
  if (view.canManage && view.ownerDeviceId) {
    items.push({
      id: "unbind",
      label: tr("devices.botActionUnbind"),
      icon: "trash",
      danger: true,
      disabled: connectorBusy(),
      accessibilityLabel: `channel-unbind-${channel}`,
      onSelect: () => openUnbindModal(channel, view, false),
    });
  } else if (view.canForceUnbind) {
    items.push({
      id: "force-unbind",
      label: tr("devices.botActionForceUnbind"),
      icon: "trash",
      danger: true,
      disabled: connectorBusy(),
      accessibilityLabel: `channel-force-unbind-menu-${channel}`,
      onSelect: () => openUnbindModal(channel, view, true),
    });
  }
  return items;
}

/** Trailing controls for a bound channel in distributed `fleet_bots` mode. */
function FleetChannelActions(props: { channel: ChannelId }) {
  const v = () => fleetChannelView(props.channel);
  const menuItems = () => {
    const view = v();
    return view ? fleetChannelMenuItems(props.channel, view) : [];
  };

  return (
    <If when={v()}>
      {view => (
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
          <If when={menuItems().length > 0}>
            <MoreMenu
              accessibilityLabel={`channel-menu-${props.channel}`}
              tooltip={tr("common.actions")}
              items={menuItems()}
            />
          </If>
          <If when={view().canManage && (view().state === "listening" || view().state === "awaiting_pairing")}>
            <Button
              label={tr("devices.botActionPause")}
              variant="secondary"
              size="sm"
              accessibilityLabel={`channel-stop-${props.channel}`}
              disabled={connectorBusy()}
              onPress={() => {
                const owner = view().ownerDeviceId;
                if (owner) void runPageAction("page", () => pauseBotChannel(props.channel, owner));
              }}
            />
          </If>
          <If when={view().canManage && (view().state === "stopped" || view().state === "error")}>
            <Button
              label={tr("devices.botActionResume")}
              variant="secondary"
              size="sm"
              accessibilityLabel={`channel-start-${props.channel}`}
              disabled={connectorBusy()}
              onPress={() => {
                const owner = view().ownerDeviceId;
                if (owner) void runPageAction("page", () => resumeBotChannel(props.channel, owner));
              }}
            />
          </If>
          <If when={view().canManage && view().state === "login_required"}>
            <Button
              label={tr("devices.botActionRelogin")}
              variant="secondary"
              size="sm"
              accessibilityLabel={`channel-relogin-${props.channel}`}
              disabled={connectorBusy()}
              onPress={() => openChannelModal(props.channel, view().ownerDeviceId)}
            />
          </If>
          <If when={!view().canManage && view().canForceUnbind}>
            <Button
              label={tr("devices.botActionForceUnbind")}
              variant="secondary"
              size="sm"
              accessibilityLabel={`channel-force-unbind-${props.channel}`}
              disabled={connectorBusy()}
              onPress={() => openUnbindModal(props.channel, view(), true)}
            />
          </If>
        </View>
      )}
    </If>
  );
}

/** One chat app: its own account-wide state on the second line and the right actions for it. */
function ChannelRow(props: { first?: boolean; channel: ChannelId; label: string }) {
  const fleetView = () => fleetChannelView(props.channel);
  const legacyActive = () => fleetBots() === null && legacyActiveChannel() === props.channel;

  const detailText = () => {
    const view = fleetView();
    if (view) return fleetChannelDetail(view);
    return legacyActive()
      ? tr("devices.channelConnected", { bot: legacyConnectedChat() })
      : tr("devices.noBotConnected");
  };

  const isBoundInFleet = () => {
    const view = fleetView();
    return Boolean(view && view.state !== "unconnected");
  };

  return (
    <ConfigRow
      label={props.label}
      description={detailText()}
      accessibilityLabel={`channel-row-${props.channel}`}
      divider={false}
      topDivider={!props.first}
    >
      <If when={isBoundInFleet()} else={
        <If when={legacyActive()} else={
          <Button
            label={tr("devices.channelConnect")}
            variant="secondary"
            size="sm"
            accessibilityLabel={`channel-toggle-${props.channel}`}
            onPress={() => openChannelModal(props.channel)}
          />
        }>
          <DisconnectButton />
        </If>
      }>
        <FleetChannelActions channel={props.channel} />
      </If>
    </ConfigRow>
  );
}

function channelMenuItems(): DropdownMenuItem[] {
  return [
    {
      id: "refresh",
      label: tr("devices.refreshChannels"),
      icon: "refresh",
      disabled: connectorsLoading(),
      accessibilityLabel: "connectors-refresh",
      onSelect: () => {
        connectorBannerOwner.set("page");
        void loadConnectors();
      },
    },
    {
      id: "disclaimer",
      label: tr("devices.remote.disclaimerReview"),
      icon: "shield",
      accessibilityLabel: "remote-disclaimer-review",
      onSelect: () => openRemoteDisclaimer(),
    },
  ];
}

/** Inline errors of a page-level action, under the section that owns it. */
function PageError(props: { owner: "page" | "device" }) {
  return (
    <If
      when={
        activeChannelModal() === null &&
        migrateModal() === null &&
        unbindModal() === null &&
        connectorBannerOwner() === props.owner &&
        connectorError()
          ? connectorError()
          : ""
      }
    >
      {err => <FloatingNotice tone="danger" message={localizeHostError(err())} onDismiss={() => connectorError.set("")} />}
    </If>
  );
}

function ChannelsSection() {
  ensureConnectors();
  cleanup(holdFleetBotsWatch());

  const canConnectOnHost = () => fleetBots() === null || onlineBotHostCandidates().length > 0;

  const migrateOptions = (): SelectDropdownOption<string>[] => {
    const target = migrateModal();
    if (!target) return [];
    return onlineBotHostCandidates()
      .filter(cand => cand.deviceId !== target.fromDeviceId)
      .map(cand => ({
        value: cand.deviceId,
        label: cand.deviceName,
        description: candidateDescription(cand.hostKind, cand.isClientDevice),
        icon: candidateIcon(cand.hostKind),
      }));
  };

  async function submitMigration(): Promise<void> {
    const target = migrateModal();
    const toId = migrateToDeviceId();
    if (!target || !toId || connectorBusy()) return;
    const toCand = onlineBotHostCandidates().find(c => c.deviceId === toId);
    const toName = toCand ? hostDisplayLabel(toCand.deviceName, toCand.isClientDevice) : toId;
    connectorBannerOwner.set("migrate");
    const ok = await migrateBotChannel(target.channel, target.fromDeviceId, toId, toName);
    if (ok) {
      const notice = connectorNotice();
      closeMigrateModal();
      if (notice) {
        pushToast(localizeHostError(notice), "success");
        connectorNotice.set("");
      }
    }
  }

  async function confirmUnbind(): Promise<void> {
    const target = unbindModal();
    if (!target || connectorBusy()) return;
    connectorBannerOwner.set("unbind");
    const ok = target.force || !target.deviceId
      ? await forceUnbindBotChannel(target.channel)
      : await unbindBotChannel(target.channel, target.deviceId);
    if (ok) {
      const notice = connectorNotice();
      closeUnbindModal();
      if (notice) {
        pushToast(localizeHostError(notice), "success");
        connectorNotice.set("");
      }
    }
  }

  return (
    <>
      <ConfigSection flush
        title={tr("devices.chatAppsTitle")}
        accessibilityLabel="channels-section"
        subtitle={
          connectorsSupported() === true
            ? fleetBots() !== null
              ? tr("devices.fleetBotsFootnote")
              : connectorStatus()?.remoteControlAllowed === false
                ? tr("devices.chatAppsPaused")
                : tr("devices.channelsSubtitle")
            : undefined
        }
        extra={
          <MoreMenu
            accessibilityLabel="channels-menu"
            tooltip={tr("common.actions")}
            items={channelMenuItems()}
          />
        }
        notice={<PageError owner="page" />}
      >
        <If when={connectorsSupported() === false}>
          <ConfigRow label={tr("devices.connectorsUnavailable")}
            description={tr("devices.connectorsUnavailableSubtitle")} divider={false} />
        </If>
        <If when={connectorsSupported() === true}>
          <View accessibilityLabel="channels-list">
            <ChannelRow first channel="telegram" label={tr("devices.telegram")} />
            <ChannelRow channel="feishu" label={tr("devices.feishu")} />
            <ChannelRow channel="weixin" label={tr("devices.wechat")} />
            {/* An unlisted legacy bot can still be disconnected. */}
            <If
              when={
                fleetBots() === null && connectorStatus()?.botConnected && legacyActiveChannel() === null
                  ? connectorStatus()!.botConnected!
                  : ""
              }
            >
              {name => (
                <ConfigRow label={name()} description={tr("devices.channelConnected", { bot: legacyConnectedChat() })}
                  divider={false} topDivider>
                  <DisconnectButton />
                </ConfigRow>
              )}
            </If>
          </View>
        </If>
      </ConfigSection>

      {/* Telegram Modal */}
      <ModalDialog
        open={activeChannelModal() === "telegram"}
        title={tr("devices.telegramBot")}
        subtitle={tr("devices.telegramSubtitle")}
        size="sm"
        accessibilityLabel="connector-modal-telegram"
        onClose={closeChannelModal}
        onSubmit={() => {
          if (connectorBusy() || !canConnectOnHost()) return;
          connectorBannerOwner.set("telegram");
          void saveAndConnectTelegram();
        }}
        footer={
          <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "flex-end", gap: space.sm, flex: 1 }}>
            <Button
              label={tr("common.done")}
              variant="secondary"
              size="sm"
              onPress={closeChannelModal}
            />
            <Button
              label={tr("devices.saveConnectTelegram")}
              variant="primary"
              size="sm"
              accessibilityLabel="connector-telegram-connect"
              disabled={connectorBusy() || !canConnectOnHost()}
              onPress={() => {
                connectorBannerOwner.set("telegram");
                void saveAndConnectTelegram();
              }}
            />
          </View>
        }
      >
        <View style={{ gap: space.md }}>
          <HostPickerField channel="telegram" />
          <InputBox
            label={tr("devices.botToken")}
            leadingIcon="key"
            masked={true}
            monospace
            value={telegramToken()}
            placeholder={tr("devices.botTokenPlaceholder")}
            accessibilityLabel="connector-telegram-token"
            onChange={val => telegramToken.set(val)}
          />
          <If when={connectorBannerOwner() === "telegram" && connectorNotice() ? connectorNotice() : ""}>
            {msg => <FloatingNotice tone="success" message={localizeHostError(msg())} />}
          </If>
          <If when={connectorBannerOwner() === "telegram" && connectorError() ? connectorError() : ""}>
            {err => <FloatingNotice tone="danger" message={localizeHostError(err())} />}
          </If>
        </View>
      </ModalDialog>

      {/* Feishu Modal */}
      <ModalDialog
        open={activeChannelModal() === "feishu"}
        title={tr("devices.feishuBot")}
        subtitle={tr("devices.feishuSubtitle")}
        size="md"
        accessibilityLabel="connector-modal-feishu"
        onClose={closeChannelModal}
        onSubmit={() => {
          if (connectorBusy() || !canConnectOnHost()) return;
          connectorBannerOwner.set("feishu");
          void saveAndConnectFeishu();
        }}
        footer={
          <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "flex-end", gap: space.sm, flex: 1 }}>
            <Button
              label={tr("common.done")}
              variant="secondary"
              size="sm"
              onPress={closeChannelModal}
            />
            <Button
              label={tr("devices.saveConnectFeishu")}
              variant="primary"
              size="sm"
              accessibilityLabel="connector-feishu-connect"
              disabled={connectorBusy() || !canConnectOnHost()}
              onPress={() => {
                connectorBannerOwner.set("feishu");
                void saveAndConnectFeishu();
              }}
            />
          </View>
        }
      >
        <View style={{ gap: space.md }}>
          <HostPickerField channel="feishu" />
          <InputBox
            label={tr("devices.appId")}
            monospace
            value={feishuAppId()}
            placeholder={tr("devices.appIdPlaceholder")}
            accessibilityLabel="connector-feishu-app-id"
            onChange={val => feishuAppId.set(val)}
          />
          <InputBox
            label={tr("devices.appSecret")}
            leadingIcon="key"
            masked={true}
            monospace
            value={feishuAppSecret()}
            placeholder={tr("devices.appSecretPlaceholder")}
            accessibilityLabel="connector-feishu-app-secret"
            onChange={val => feishuAppSecret.set(val)}
          />
          <If when={connectorBannerOwner() === "feishu" && connectorNotice() ? connectorNotice() : ""}>
            {msg => <FloatingNotice tone="success" message={localizeHostError(msg())} />}
          </If>
          <If when={connectorBannerOwner() === "feishu" && connectorError() ? connectorError() : ""}>
            {err => <FloatingNotice tone="danger" message={localizeHostError(err())} />}
          </If>
        </View>
      </ModalDialog>

      {/* WeChat Modal — single focused step at a time, centered QR, no raw URL clutter */}
      <ModalDialog
        open={activeChannelModal() === "weixin"}
        title={tr("devices.wechatBot")}
        subtitle={tr("devices.wechatSubtitle")}
        size="sm"
        accessibilityLabel="connector-modal-weixin"
        // The QR is scanned on a phone: the click that brings the window back must not end it.
        keepOpenOnBackdrop={Boolean(weixinQr()) && weixinQr()!.status !== "confirmed"}
        onClose={closeChannelModal}
        footer={
          <If when={weixinQr()}>
            {qr => (
              <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "flex-end", gap: space.sm, flex: 1 }}>
                <If
                  when={qr().status === "confirmed"}
                  else={
                    <>
                      <Button
                        label={tr("devices.refreshWechatQr")}
                        variant={qr().status === "error" ? "primary" : "secondary"}
                        size="sm"
                        leadingIcon="refresh"
                        accessibilityLabel="connector-weixin-qr-start"
                        loading={qr().status === "error" && connectorBusy()}
                        disabled={connectorBusy() || !canConnectOnHost()}
                        onPress={() => {
                          connectorBannerOwner.set("weixin");
                          void startWeixinQr();
                        }}
                      />
                      <If when={qr().status !== "error"}>
                        <Button
                          label={tr("devices.checkWechatQr")}
                          variant={qr().status === "need_verify_code" ? "secondary" : "primary"}
                          size="sm"
                          accessibilityLabel="connector-weixin-qr-poll"
                          loading={qr().status !== "need_verify_code" && connectorBusy()}
                          disabled={connectorBusy()}
                          onPress={() => {
                            connectorBannerOwner.set("weixin");
                            void pollWeixinQr();
                          }}
                        />
                      </If>
                    </>
                  }
                >
                  <Button
                    label={tr("common.done")}
                    variant="primary"
                    size="sm"
                    onPress={closeChannelModal}
                  />
                </If>
              </View>
            )}
          </If>
        }
      >
        <View style={{ alignItems: "center", gap: space.lg, minWidth: 0, paddingVertical: space.xs }}>
          <HostPickerField channel="weixin" />
          <If
            when={weixinQr()}
            else={
              <Button
                label={tr("devices.startWechatQr")}
                variant="primary"
                size="sm"
                leadingIcon="smartphone"
                accessibilityLabel="connector-weixin-qr-start"
                loading={connectorBusy()}
                disabled={connectorBusy() || !canConnectOnHost()}
                onPress={() => {
                  connectorBannerOwner.set("weixin");
                  void startWeixinQr();
                }}
              />
            }
          >
            {qr => (
              <View style={{ width: "100%", alignItems: "center", gap: space.md, minWidth: 0 }}>
                <If
                  when={
                    (qr().status === "wait" || qr().status === "expired") &&
                    qr().qrImageUrl &&
                    !/^data:image\//i.test(qr().qrImageUrl) &&
                    !/\.(png|jpe?g|gif|webp|svg)(\?|#|$)/i.test(qr().qrImageUrl)
                      ? qr().qrImageUrl
                      : ""
                  }
                >
                  {content => (
                    <QrCodeView
                      value={content()}
                      size={compactLayout() ? 176 : 192}
                      accessibilityLabel="connector-weixin-qr"
                    />
                  )}
                </If>
                <If when={qr().status === "expired" && qr().message}>
                  <Text style={{ ...textStyle("caption", { color: palette().textMuted }), textAlign: "center" }}>
                    {localizeHostError(qr().message)}
                  </Text>
                </If>
                <If when={qr().status === "scanned"}>
                  <Text style={{ ...textStyle("label", { color: palette().textSecondary }), textAlign: "center" }}>
                    {tr("devices.weixinScanned")}
                  </Text>
                </If>
                <If when={qr().status === "need_verify_code"}>
                  <View style={{ width: "100%", gap: space.sm, minWidth: 0 }}>
                    <Text style={textStyle("caption", { color: palette().textSecondary })}>
                      {tr("devices.weixinVerifyHint")}
                    </Text>
                    <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "flex-end", gap: space.sm }}>
                      <View style={{ flex: 1, minWidth: 140 }}>
                        <InputBox
                          value={weixinVerifyCode()}
                          placeholder={tr("devices.weixinVerifyPlaceholder")}
                          accessibilityLabel="connector-weixin-verify-code"
                          onChange={value => weixinVerifyCode.set(value)}
                          onSubmit={() => {
                            if (weixinVerifyCode().trim()) {
                              connectorBannerOwner.set("weixin");
                              void pollWeixinQr();
                            }
                          }}
                        />
                      </View>
                      <Button
                        label={tr("devices.weixinVerifySubmit")}
                        variant="primary"
                        size="sm"
                        accessibilityLabel="connector-weixin-verify-submit"
                        loading={connectorBusy()}
                        disabled={connectorBusy() || !weixinVerifyCode().trim()}
                        onPress={() => {
                          connectorBannerOwner.set("weixin");
                          void pollWeixinQr();
                        }}
                      />
                    </View>
                  </View>
                </If>
                <If when={qr().status === "confirmed"}>
                  <View style={{ width: "100%" }}>
                    <InlineBanner
                      tone="success"
                      message={
                        qr().pairingCode
                          ? tr("devices.botPairingCodeNotice", { code: qr().pairingCode! })
                          : tr("devices.store.weixinConnected")
                      }
                    />
                  </View>
                </If>
                <If when={qr().status === "error" && qr().message}>
                  <FloatingNotice tone="danger" message={localizeHostError(qr().message)} />
                </If>
              </View>
            )}
          </If>
          <If when={connectorBannerOwner() === "weixin" && connectorError() ? connectorError() : ""}>
            {err => (
              <FloatingNotice tone="danger" message={localizeHostError(err())} />
            )}
          </If>
        </View>
      </ModalDialog>

      {/* Migrate Host Modal */}
      <ModalDialog
        open={migrateModal() !== null}
        title={migrateModal() ? tr("devices.botMigrateTitle", { channel: channelLabel(migrateModal()!.channel) }) : ""}
        size="sm"
        accessibilityLabel="connector-modal-migrate"
        onClose={closeMigrateModal}
        footer={
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "flex-end", gap: space.sm, flex: 1 }}>
            <Button
              label={tr("common.cancel")}
              variant="secondary"
              size="sm"
              disabled={connectorBusy()}
              onPress={closeMigrateModal}
            />
            <Button
              label={tr("devices.botMigrateSubmit")}
              variant="primary"
              size="sm"
              accessibilityLabel="connector-migrate-confirm"
              loading={connectorBusy()}
              disabled={connectorBusy() || !migrateToDeviceId()}
              onPress={() => void submitMigration()}
            />
          </View>
        }
      >
        <If when={migrateModal()}>
          {target => (
            <View style={{ gap: space.md }}>
              <Text style={textStyle("caption", { color: palette().textMuted })}>
                {tr("devices.botMigrateCurrentHost", { device: target().fromDeviceName })}
              </Text>
              <View style={{ gap: space.xs }}>
                <Text style={textStyle("label", { color: palette().textSecondary })}>
                  {tr("devices.botMigrateTargetLabel")}
                </Text>
                <SelectDropdown
                  fullWidth
                  options={migrateOptions()}
                  value={migrateToDeviceId()}
                  accessibilityLabel="connector-migrate-target"
                  disabled={connectorBusy()}
                  onChange={next => migrateToDeviceId.set(next)}
                />
              </View>
              <Text style={textStyle("caption", { color: palette().textMuted })}>
                {tr("devices.botMigrateNote")}
              </Text>
              <If when={connectorBannerOwner() === "migrate" && connectorError() ? connectorError() : ""}>
                {err => <FloatingNotice tone="danger" message={localizeHostError(err())} />}
              </If>
            </View>
          )}
        </If>
      </ModalDialog>

      {/* Unbind / Force-Unbind Confirmation Modal */}
      <ModalDialog
        open={unbindModal() !== null}
        title={
          unbindModal()
            ? unbindModal()!.force
              ? tr("devices.botForceUnbindTitle", { channel: channelLabel(unbindModal()!.channel) })
              : tr("devices.botUnbindTitle", { channel: channelLabel(unbindModal()!.channel) })
            : ""
        }
        size="sm"
        accessibilityLabel="connector-modal-unbind"
        onClose={closeUnbindModal}
        footer={
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "flex-end", gap: space.sm, flex: 1 }}>
            <Button
              label={tr("common.cancel")}
              variant="secondary"
              size="sm"
              disabled={connectorBusy()}
              onPress={closeUnbindModal}
            />
            <Button
              label={
                unbindModal()?.force
                  ? tr("devices.botActionForceUnbind")
                  : tr("devices.botActionUnbind")
              }
              variant="danger"
              size="sm"
              accessibilityLabel="connector-unbind-confirm"
              loading={connectorBusy()}
              disabled={connectorBusy()}
              onPress={() => void confirmUnbind()}
            />
          </View>
        }
      >
        <If when={unbindModal()}>
          {target => (
            <View style={{ gap: space.md }}>
              <Text style={textStyle("body", { color: palette().textSecondary })}>
                {target().force
                  ? tr("devices.botForceUnbindBody", { device: target().deviceName })
                  : tr("devices.botUnbindBody", { device: target().deviceName })}
              </Text>
              <If when={connectorBannerOwner() === "unbind" && connectorError() ? connectorError() : ""}>
                {err => <FloatingNotice tone="danger" message={localizeHostError(err())} />}
              </If>
            </View>
          )}
        </If>
      </ModalDialog>
    </>
  );
}

/** Pair a status word with a mark so reachability never depends on color. */
function DeviceStateText(props: { device: DeviceRow; directoryOnline?: boolean }) {
  const state = () => props.directoryOnline === true ? "online"
    : props.directoryOnline === false ? "offline" : props.device.state;
  const exception = () => deviceException(state());
  const word = () => {
    if (exception() === "update_required") return tr("state.updateNeeded");
    if (exception() === "offline") return tr("state.offline");
    return tr(state() === "online" ? "settings.devicesPage.online" : "common.unknown");
  };
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
      <StateMark size={12} label={word()} state={state() === "online" ? "done"
        : exception() === "update_required" ? "needs_you" : "idle"} />
      <Text style={textStyle("caption", { color: palette().textSecondary })}>{word()}</Text>
    </View>
  );
}

/**
 * Whether the account's other devices (and the chat apps this device serves)
 * may reach this device (`remote_connect_set_allowed`). A host that does not
 * report it says so instead of drawing a switch that would do nothing.
 */
function AllowControlRow(props: { showChatApps: boolean }) {
  if (props.showChatApps) ensureConnectors();
  else void refreshConnectorStatus(false);
  return (
    <ConfigRow label={tr("devices.remoteControlAllowed")} divider={false}
      description={tr(props.showChatApps ? "devices.remoteControlAllowedHint" : "settings.connections.remoteControlAllowedHint")}>
      <If when={!props.showChatApps}>
        <RemoteControlMark deviceId="local" allowed={connectorStatus()?.remoteControlAllowed} />
      </If>
      <If when={connectorStatus()?.remoteControlAllowed !== undefined}
        else={props.showChatApps ? <Text style={textStyle("label", { color: palette().textSecondary })}>{tr("devices.remoteControlUnreported")}</Text> : undefined}>
        <ToggleSwitch
          value={connectorStatus()?.remoteControlAllowed === true}
          disabled={remoteControlSaving()}
          accessibilityLabel="remote-control-allowed"
          onChange={next => void runPageAction("device", () => setRemoteControlAllowed(next, props.showChatApps))}
        />
      </If>
    </ConfigRow>
  );
}

/** What still keeps other devices from controlling this desktop. */
interface DesktopAccess {
  /** Missing permissions, where the guide cannot walk through them. */
  missing: string[];
  /** Linux asks on the screen at each connection. */
  portal: boolean;
  error: string | null;
}

/**
 * Local-only "Allow remote desktop control", directly under "Allow other devices to control
 * this device". It is the only switch for remote desktop. Turning it on confirms this device's
 * login password once (Windows asks for administrator approval instead) and then walks through
 * the system permissions a session needs.
 */
function AllowRemoteDesktopRow() {
  const modalOpen = signal(false);
  const passwordDraft = signal("");
  const showPassword = signal(false);
  const modalError = signal<string | null>(null);
  const access = signal<DesktopAccess | null>(null);
  const checking = signal(false);
  let revision = 0;

  const statusUnavailable = () => remoteDesktopUnlockLoaded() && remoteDesktopUnlockStatus() === null;
  const remoteControlEnabled = () => connectorStatus()?.remoteControlAllowed === true;
  const enabled = () => remoteDesktopUnlockStatus()?.enabled === true;
  const isWindows = () => (remoteDesktopUnlockStatus()?.platform || platform.os) === "windows";
  const inUse = computed(() => localDesktopSettingsAvailable() && enabled() && remoteControlEnabled());
  const needsServiceInstall = () => inUse() && isWindows() && remoteDesktopUnlockStatus()?.helperReady !== true;
  const needsServiceUpdate = () =>
    inUse() && !needsServiceInstall() && remoteDesktopUnlockStatus()?.updateAvailable === true;
  const missing = () => permissionGuideAvailable()
    ? missingPermissions(remoteDesktopPermissions()).map(step => permissionListLabel(step.list))
    : access()?.missing ?? [];

  /** Reads what is missing. Never prompts and never opens a window. */
  async function checkAccess() {
    if (!inUse()) return;
    const connection = backendConnection();
    const ticket = ++revision;
    const current = () => ticket === revision && inUse() && connection === backendConnection();
    checking.set(true);
    try {
      const next: DesktopAccess = { missing: [], portal: false, error: null };
      if (permissionGuideAvailable()) {
        await checkPermissions("remote_desktop");
      } else {
        const status = await checkLocalDesktopSetup(connection);
        next.portal = status === "portal_consent";
        if (status === "needs_screen") next.missing = [permissionListLabel("screen_recording")];
        if (status === "needs_input") next.missing = [permissionListLabel("accessibility")];
      }
      if (current()) access.set(next);
    } catch (error) {
      if (current()) access.set({ missing: [], portal: false, error: formatRemoteDesktopError(error) });
    } finally {
      if (current()) checking.set(false);
    }
  }

  // A replacement connection cannot inherit an open credential dialog.
  effect(() => {
    const local = localDesktopSettingsAvailable();
    modalOpen.set(false);
    passwordDraft.set("");
    showPassword.set(false);
    modalError.set(null);
    if (local) untracked(() => void loadRemoteDesktopUnlockStatus());
  });
  // The user may change the permissions in System Settings and come back.
  effect(() => {
    const active = lifecycle() === "active";
    const used = inUse();
    revision++;
    checking.set(false);
    if (!used) access.set(null);
    if (used && active) untracked(() => void checkAccess());
  });
  cleanup(() => {
    revision++;
    passwordDraft.set("");
  });

  const description = () => {
    if (!remoteDesktopUnlockLoaded()) return tr("common.loading");
    if (statusUnavailable()) return tr("devices.remoteUnlockStatusUnavailable");
    const status = remoteDesktopUnlockStatus();
    if (status?.supported === false) return tr("remoteDesktop.error.unlockUnsupported");
    if (inUse()) {
      if (status?.helperReady !== true && status?.setupReason) return formatRemoteDesktopError(status.setupReason);
      if (needsServiceInstall()) return tr("devices.remoteUnlockServiceMissingHint");
      if (missing().length > 0) {
        return tr("devices.remotePermissionsMissing", { names: missing().join(tr("common.listSeparator")) });
      }
      const problem = access()?.error;
      if (problem) return problem;
      if (needsServiceUpdate()) return tr("devices.remoteUnlockUpdateAvailable");
      if (access()?.portal) return tr("devices.screenAccessPortal");
    }
    if (!enabled() && isWindows()) {
      return `${tr("devices.remoteUnlockAllowedHint")} ${tr("devices.remoteUnlockWindowsSetupHint")}`;
    }
    return tr("devices.remoteUnlockAllowedHint");
  };

  /** Shows nothing but the toast when no permission is missing. */
  const openGuide = async (done: string) => {
    try {
      await startPermissionGuide("remote_desktop", status => {
        if (status.current === null) pushToast(done, "success");
      });
    } catch (error) {
      pushToast(formatRemoteDesktopError(error), "error");
    }
  };

  const enable = async (password: string | null) => {
    const status = await saveRemoteDesktopUnlock({ enabled: true, password });
    modalOpen.set(false);
    if (permissionGuideAvailable()) await openGuide(tr("devices.remoteUnlockEnabledToast"));
    else if (status.helperReady && status.enabled) pushToast(tr("devices.remoteUnlockEnabledToast"), "success");
    else pushToast(description(), "info");
  };

  const closeModal = () => {
    if (remoteDesktopUnlockSaving()) return;
    modalOpen.set(false);
    showPassword.set(false);
    passwordDraft.set("");
    modalError.set(null);
  };

  const submitUnlock = async () => {
    if (remoteDesktopUnlockSaving() || !remoteControlEnabled()) return;
    const pw = passwordDraft();
    if (!pw) {
      modalError.set(tr("remoteDesktop.error.unlockPasswordRequired"));
      return;
    }
    modalError.set(null);
    showPassword.set(false);
    passwordDraft.set("");
    try {
      await enable(pw);
    } catch (error) {
      modalError.set(formatRemoteDesktopError(error));
    }
  };

  const handleToggle = (next: boolean) => {
    if (next && (!localDesktopSettingsAvailable() || !remoteControlEnabled() || !remoteDesktopUnlockStatus()?.supported)) return;
    if (next && !isWindows()) {
      closeModal();
      modalOpen.set(true);
      return;
    }
    void (async () => {
      try {
        if (next) {
          await enable(null);
          return;
        }
        await saveRemoteDesktopUnlock({ enabled: false });
        if (permissionGuide()?.scope === "remote_desktop") closePermissionGuide();
        pushToast(tr("devices.remoteUnlockDisabledToast"), "info");
      } catch (error) {
        pushToast(formatRemoteDesktopError(error), "error");
      }
    })();
  };

  const handleInstallService = () => {
    if (!(needsServiceInstall() || needsServiceUpdate())) return;
    void (async () => {
      try {
        const status = await saveRemoteDesktopUnlock({ enabled: true });
        if (status.helperReady && status.enabled) pushToast(tr("devices.remoteUnlockServiceInstalledToast"), "success");
        else pushToast(description(), "info");
      } catch (error) {
        pushToast(formatRemoteDesktopError(error), "error");
      }
    })();
  };

  return (
    <If when={localDesktopSettingsAvailable() && connectorStatus()?.remoteControlAllowed !== undefined}>
      <ConfigRow
        label={tr("devices.remoteUnlockAllowed")}
        description={description()}
        topDivider
        divider={false}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
          <If when={statusUnavailable()}>
            <Button
              testID="remote-unlock-refresh"
              label={tr("common.refresh")}
              variant="secondary"
              size="sm"
              disabled={remoteDesktopUnlockSaving()}
              onPress={() => void loadRemoteDesktopUnlockStatus()}
            />
          </If>
          <If when={needsServiceInstall() || needsServiceUpdate()}>
            <Button
              testID="remote-unlock-install-service"
              label={tr(needsServiceUpdate() ? "devices.remoteUnlockUpdateService" : "devices.remoteUnlockInstallService")}
              variant="secondary"
              size="sm"
              loading={remoteDesktopUnlockSaving()}
              disabled={remoteDesktopUnlockSaving()}
              onPress={handleInstallService}
            />
          </If>
          <If when={inUse() && permissionGuideAvailable() && missing().length > 0}>
            <Button
              testID="remote-permissions-grant"
              label={tr("devices.remotePermissionsGrant")}
              variant="secondary"
              size="sm"
              onPress={() => void openGuide(tr("permissionGuide.granted"))}
            />
          </If>
          <If when={inUse() && !needsServiceInstall()
            && (Boolean(access()?.error) || (!permissionGuideAvailable() && missing().length > 0))}>
            <Button
              testID="remote-permissions-check"
              label={tr("devices.screenAccessCheck")}
              variant="secondary"
              size="sm"
              loading={checking()}
              disabled={checking()}
              onPress={() => void checkAccess()}
            />
          </If>
          <If when={remoteDesktopUnlockLoaded() && remoteDesktopUnlockStatus() !== null}>
            <ToggleSwitch
              value={enabled()}
              disabled={(!enabled() && (!remoteControlEnabled() || !remoteDesktopUnlockStatus()?.supported)) || remoteDesktopUnlockSaving()}
              accessibilityLabel="remote-unlock-allowed"
              onChange={handleToggle}
            />
          </If>
        </View>
      </ConfigRow>

      <ModalDialog
        open={modalOpen()}
        title={tr("devices.remoteUnlockModalTitle")}
        size="sm"
        accessibilityLabel="remote-unlock-password-modal"
        onClose={closeModal}
        footer={
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "flex-end", gap: space.sm, flex: 1 }}>
            <Button
              testID="remote-unlock-submit"
              label={tr("devices.remoteUnlockSave")}
              variant="primary"
              size="sm"
              accessibilityLabel="remote-unlock-submit"
              loading={remoteDesktopUnlockSaving()}
              disabled={remoteDesktopUnlockSaving() || !remoteControlEnabled() || !passwordDraft()}
              onPress={() => void submitUnlock()}
            />
          </View>
        }
      >
        <View style={{ gap: space.md }}>
          <InputBox
            variant="soft"
            label={tr("devices.remoteUnlockPasswordLabel")}
            leadingIcon="key"
            masked={!showPassword()}
            value={passwordDraft()}
            placeholder={tr("devices.remoteUnlockPasswordPlaceholder")}
            accessibilityLabel="remote-unlock-password-input"
            testID="remote-unlock-password-input"
            trailing={
              <IconButton
                icon={showPassword() ? "eye-off" : "eye"}
                size="xs"
                accessibilityLabel="remote-unlock-toggle-password"
                onPress={() => showPassword.update(v => !v)}
              />
            }
            onChange={v => {
              passwordDraft.set(v);
              if (modalError()) modalError.set(null);
            }}
            onSubmit={() => void submitUnlock()}
          />
          <View style={{ flexDirection: "row", alignItems: "flex-start", gap: space.xs }}>
            <View style={{ paddingTop: 2 }}>
              <Icon name="shield-check" size={14} color={palette().textSecondary} />
            </View>
            <Text style={{ ...textStyle("caption", { color: palette().textSecondary }), flex: 1 }}>
              {tr("devices.remoteUnlockLocalOnlyNotice")}
            </Text>
          </View>
          <If when={modalError()}>
            {err => <InlineBanner tone="danger" message={err()} />}
          </If>
        </View>
      </ModalDialog>
    </If>
  );
}

const DEVICE_ROWS_PER_PAGE = 5;

/** Keep the navigator's display order. Only mount the visible page of each disclosure. */
function DeviceRows(props: { rows: DeviceRow[]; offline: boolean; directoryStatus?: (id: string) => DirectoryDeviceStatus | undefined }) {
  const requested = signal(0);
  const pages = () => Math.ceil(props.rows.length / DEVICE_ROWS_PER_PAGE);
  const page = () => Math.max(0, Math.min(requested(), pages() - 1));
  const visibleDevices = computed(() => props.rows.slice(page() * DEVICE_ROWS_PER_PAGE, (page() + 1) * DEVICE_ROWS_PER_PAGE));
  const group = props.offline ? "offline" : "online";
  return (
    <>
      <Each of={visibleDevices()} key={device => device.deviceId}>
        {(device, index) => (
          <ConfigRow
            accessibilityLabel={`account-device-${device().deviceId}`}
            label={device().name}
            description={!props.directoryStatus || device().version || props.directoryStatus(device().deviceId)?.device_client_version_code
              ? deviceDetail(device(), props.directoryStatus?.(device().deviceId)) : undefined}
            labelLeading={props.directoryStatus ? (
              <DirectoryGlyph device={device()} info={props.directoryStatus(device().deviceId)} />
            ) : undefined}
            wrap={false}
            padding={space.sm}
            divider={false}
            topDivider={props.offline || index() > 0}
            labelTrailing={
              device().deviceId && device().hostKind.toLowerCase() !== "cloud" ? (
                <IconButton
                  icon="edit"
                  size="sm"
                  iconColor={palette().textSecondary}
                  tooltip={tr("device.menuRename")}
                  testID={`account-device-rename-${device().deviceId}`}
                  accessibilityLabel={tr("settings.devicesPage.rename", { name: device().name })}
                  style={compactLayout() ? { width: layout.touchTarget, height: layout.touchTarget } : undefined}
                  onPress={() => openRenameDevice(device().deviceId, device().name, !!props.directoryStatus)}
                />
              ) : undefined
            }
          >
            <View style={{ alignItems: "flex-end", flexDirection: compactLayout() ? "column" : "row",
              gap: compactLayout() ? space.xs : space.md }}>
              <If when={isViewerMachine(device().isClientDevice)}>
                <Badge label={tr("devices.thisDevice")} size="xs" />
              </If>
              <If when={props.directoryStatus !== undefined} else={<DeviceStateText device={device()} />}>
                <DirectoryStatus device={device()} info={props.directoryStatus?.(device().deviceId)} />
              </If>
            </View>
          </ConfigRow>
        )}
      </Each>
      <If when={pages() > 1}>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "flex-end",
          paddingHorizontal: space.lg, paddingVertical: space.sm, gap: space.md }}>
          <Text style={textStyle("caption", { tabular: true })} accessibilityLiveRegion="polite">
            {tr("settings.devicesPage.range", {
              start: formatCount(page() * DEVICE_ROWS_PER_PAGE + 1),
              end: formatCount(page() * DEVICE_ROWS_PER_PAGE + visibleDevices().length),
              total: formatCount(props.rows.length),
            })}
          </Text>
          <IconButton icon="chevron-left" size="sm" tooltip={tr("settings.devicesPage.previous")}
            testID={`account-devices-${group}-previous`} disabled={page() === 0} onPress={() => requested.set(page() - 1)} />
          <IconButton icon="chevron-right" size="sm" tooltip={tr("settings.devicesPage.next")}
            testID={`account-devices-${group}-next`} disabled={page() + 1 >= pages()} onPress={() => requested.set(page() + 1)} />
        </View>
      </If>
    </>
  );
}

function AccountDevicesSection(props: { showChatApps: boolean }) {
  const showOffline = signal(false);
  const directory = props.showChatApps ? undefined : useDirectoryDeviceStatus();
  const directoryStatus = directory?.lookup;
  const visibleDevices = computed(() => directory && accountDisplay().identity?.accountId
    ? directory.devices() : superAgentUi() ? fleetDevices()
    : fleetDevices().filter(device => device.hostKind.toLowerCase() !== "cloud"));
  const isOffline = (device: DeviceRow) => {
    const online = directoryStatus?.(device.deviceId)?.directory_online;
    return typeof online === "boolean" ? !online : deviceException(device.state) === "offline";
  };
  const active = computed(() => directory ? visibleDevices() : visibleDevices().filter(device => !isOffline(device)));
  const offline = computed(() => directory ? [] : visibleDevices().filter(isOffline));
  return (
    <View accessibilityLabel="account-devices-section" style={{ gap: layout.sectionGap }}>
      <ConfigSection title={tr("settings.devicesPage.devices")} accessibilityLabel="account-devices-list" flush>
        <If when={visibleDevices().length > 0}
          else={<ConfigRow label={tr(directory?.failed() ? "common.sceneLoadFailed" : "settings.devicesPage.none")} divider={false} />}>
          <DeviceRows rows={active()} offline={false} directoryStatus={directoryStatus} />
          <If when={offline().length > 0}>
            <ConfigRow label={tr("state.offline")} topDivider={active().length > 0} divider={false}
              accessibilityLabel="account-devices-offline" expanded={showOffline()} wrap={false}
              onPress={() => showOffline.update(value => !value)}>
              <Text style={textStyle("caption", { tabular: true })}>{formatCount(offline().length)}</Text>
              <Icon name={showOffline() ? "chevron-down" : "chevron-right"} size={14} color={palette().textMuted} />
            </ConfigRow>
            <If when={showOffline()}><DeviceRows rows={offline()} offline directoryStatus={directoryStatus} /></If>
          </If>
        </If>
      </ConfigSection>
      <ConfigSection title={tr("settings.devicesPage.access")} accessibilityLabel="account-this-device-group" flush notice={<PageError owner="device" />}>
        <AllowControlRow showChatApps={props.showChatApps} />
        {remoteDesktopUiAvailable() && <AllowRemoteDesktopRow />}
        <If when={webControllerUrl()}>
          <ConfigRow
            label={tr("settings.devicesPage.phone")}
            accessibilityLabel="account-open-on-phone"
            divider={false}
            topDivider
            onPress={() => phoneSheetOpen.set(true)}
          >
            <Icon name="chevron-right" size={12} color={palette().textMuted} />
          </ConfigRow>
        </If>
      </ConfigSection>
      <ModalDialog
        open={phoneSheetOpen()}
        title={tr("settings.devicesPage.phone")}
        size="sm"
        accessibilityLabel="account-phone-sheet"
        onClose={() => phoneSheetOpen.set(false)}
      >
        <UseOnPhonePanel />
      </ModalDialog>
    </View>
  );
}

/** The page body Settings draws for Account › Devices and chat apps. */
export function AccountDevicesPage(props: { showChatApps?: boolean }) {
  const showChatApps = props.showChatApps !== false;
  void loadObpStatus();
  return (
    <View style={{ gap: layout.sectionGap }}>
      {(!showChatApps || productService("remote")) ? <AccountDevicesSection showChatApps={showChatApps} /> : null}
      <If when={obpStatus()?.available === true && (obpStatus()?.pairedClients?.length ?? 0) > 0}>
        <ObpPairingCard autoload={false} />
      </If>
      {showChatApps ? <ChannelsSection /> : null}
    </View>
  );
}
