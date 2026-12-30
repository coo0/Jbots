import { computed, effect, signal, Text, View } from "nsh";
import { backendConnection } from "../../../bridge";
import { fleetDeviceById } from "../../../fleetStore";
import { formatCount, formatRelativeTime, formatTimestamp } from "../../../format";
import { tr } from "../../../i18n";
import { spacesView } from "../../../miniAppMarketStore";
import { LibraryActionButton, LibraryRefreshButton, libraryTouchStyle } from "../../../scenes/LibraryChrome";
import { closeSpacePage, openSpace, spaceHostMode } from "../../../spaceViewStore";
import { deviceContext, navigateScene, selectDeviceContext } from "../../../state";
import { compactLayout, palette, space, textStyle } from "../../../theme";
import { stateColor } from "../../../ui/fleet";
import { Icon } from "../../../ui/icons";
import { ModalDialog } from "../../../ui/overlays";
import { Button, InlineBanner, LoadingSpinner } from "../../../ui/primitives";
import { ResourceList, ResourceRow } from "../../../ui/ResourceList";
import { StudioEmpty } from "../../../ui/studio";
import { openUsageEditor } from "../../desktop/usage/editor";
import { balanceColor } from "./format";
import { canEditUsage, refreshUsage, usageBusy, usageEnabled, usageError, usageLabel, usageRows, watchUsage } from "./store";
import type { UsageItem, UsageRow } from "./types";

export function openSubscriptions(device: string): void {
  if (!usageEnabled()) return;
  navigateScene("spaces", () => {
    if (device && device !== deviceContext()) void selectDeviceContext(device);
    if (openSpace() && spaceHostMode() === "page") closeSpacePage();
    spacesView.set("subscriptions");
  });
}

export function SubscriptionsRefresh() {
  return (
    <LibraryActionButton
      label={tr("jbots.subscriptions.refreshAll")}
      accessibilityLabel="jbots-subscription-refresh-all"
      leadingIcon="refresh"
      variant="secondary"
      loading={usageBusy()}
      disabled={usageBusy() || (!usageError() && !usageRows().some(row => row.state !== "unsupported"))}
      onPress={() => void refreshUsage()}
    />
  );
}

function statusLabel(state: string): string {
  switch (state) {
    case "ready": return "";
    case "stale": return tr("jbots.subscriptions.pending");
    case "expired": return tr("jbots.subscriptions.expired");
    case "pending": return tr("jbots.subscriptions.pending");
    case "failed": return tr("jbots.subscriptions.failed");
    case "auth": return tr("jbots.subscriptions.auth");
    case "unsupported": return tr("jbots.subscriptions.unsupported");
    default: return tr("jbots.subscriptions.unknown");
  }
}

function itemLabel(item: UsageItem): string {
  return item.remaining == null ? tr("jbots.subscriptions.unknown") : usageLabel(item);
}

function itemNote(item: UsageItem): string {
  const reset = formatRelativeTime(item.resetsAt ?? undefined);
  return [item.extra, reset && tr("jbots.subscriptions.resets", { when: reset })].filter(Boolean).join(" · ");
}

function summaryColor(row: UsageRow): string {
  if (row.state === "auth" || row.state === "failed") return stateColor("failed");
  if (row.state === "stale" || row.state === "expired") return stateColor("needs_you");
  if (row.state !== "ready") return palette().textMuted;
  return balanceColor(row.primary == null ? undefined : row.items[row.primary]);
}

function SubscriptionRow(props: { row: () => UsageRow; onOpen: () => void }) {
  const row = props.row;
  const primary = () => {
    const entry = row();
    return entry.primary == null ? undefined : entry.items[entry.primary];
  };
  const value = () => {
    const item = primary();
    if ((row().state === "expired" || row().state === "stale") && item?.remaining != null) return itemLabel(item);
    return statusLabel(row().state) || (item ? itemLabel(item) : tr("jbots.subscriptions.details"));
  };
  const description = () => {
    const item = primary();
    return row().state === "ready" && item ? [row().severity !== "normal" && tr("jbots.capsules.low"), item.planName, itemNote(item)].filter(Boolean).join(" · ") : "";
  };
  return (
    <ResourceRow
      title={row().name}
      label={tr("jbots.subscriptions.openDetails", { name: row().name, value: value() })}
      testID={`jbots-subscription-${row().sourceId}`}
      description={description()}
      leading={<Icon name="activity" size={space.lg} color={palette().textSecondary} />}
      notice={<If when={description()}>{text => <Text style={textStyle("caption")}>{text()}</Text>}</If>}
      trailing={
        <Text style={{ ...textStyle("label", { color: primary()?.remaining != null && (row().state === "expired" || row().state === "stale")
            ? balanceColor(primary()) : summaryColor(row()), tabular: true }),
          flexShrink: 1, maxWidth: "45%", textAlign: "right" }}>
          {value()}
        </Text>
      }
      actions={
        <LibraryRefreshButton
          tooltip={tr("jbots.subscriptions.refreshOne", { name: row().name })}
          accessibilityLabel={`jbots-subscription-refresh-${row().sourceId}`}
          disabled={usageBusy() || row().state === "unsupported"}
          onPress={() => void refreshUsage(row().sourceId)}
        />
      }
      onOpen={props.onOpen}
    />
  );
}

function subscriptionsEditable(): boolean {
  return !compactLayout() && canEditUsage();
}

function SubscriptionDetails(props: { row: () => UsageRow; onClose: () => void }) {
  const row = props.row;
  return (
    <ModalDialog
      open
      title={row().name}
      subtitle={tr("jbots.subscriptions.details")}
      onClose={props.onClose}
      footer={
        <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: space.sm }}>
          <If when={subscriptionsEditable()}>
            <Button label={tr("jbots.subscriptions.configure")} variant="secondary" size="sm" style={libraryTouchStyle()}
              accessibilityLabel="jbots-subscription-configure" onPress={() => {
                if (!subscriptionsEditable()) return;
                const { sourceId, name } = row();
                props.onClose();
                openUsageEditor(sourceId, name);
              }} />
          </If>
          <Button label={tr("jbots.subscriptions.close")} variant="secondary" size="sm" style={libraryTouchStyle()}
            accessibilityLabel="jbots-subscription-close" onPress={props.onClose} />
        </View>
      }
    >
      <View style={{ gap: space.md }}>
        <If when={statusLabel(row().state)}>
          {status => <Text style={textStyle("body", { color: summaryColor(row()) })}>{status()}</Text>}
        </If>
        <If when={row().state !== "ready" && row().items.length > 0}>
          <Text style={textStyle("caption")}>{tr("jbots.subscriptions.historical")}</Text>
        </If>
        <If when={row().state === "ready" && row().severity !== "normal"}>
          <Text style={textStyle("caption", { color: palette().warning })}>{tr("jbots.capsules.low")}</Text>
        </If>
        <If when={row().state === "ready" && row().items.length === 0}>
          <Text style={textStyle("body")}>{tr("jbots.subscriptions.noItems")}</Text>
        </If>
        <Each of={row().items} key="index">
          {item => (
            <View style={{ gap: space.xs }}>
              <View style={{ flexDirection: "row", alignItems: "baseline", gap: space.sm }}>
                <Text style={{ ...textStyle("body"), flex: 1, minWidth: 0 }}>
                  {item().planName || tr("jbots.subscriptions.quota")}
                </Text>
                <Text style={{ ...textStyle("label", { color: balanceColor(item()), tabular: true }), maxWidth: "45%", textAlign: "right" }}>
                  {itemLabel(item())}
                </Text>
              </View>
              <If when={item().used != null}>
                <Text style={textStyle("caption")}>
                  {tr("jbots.subscriptions.used", { value: usageLabel({ remaining: item().used, unit: item().unit }) })}
                </Text>
              </If>
              <If when={item().total != null}>
                <Text style={textStyle("caption")}>
                  {tr("jbots.subscriptions.total", { value: usageLabel({ remaining: item().total, unit: item().unit }) })}
                </Text>
              </If>
              <If when={itemNote(item())}>{note => <Text style={textStyle("caption")}>{note()}</Text>}</If>
            </View>
          )}
        </Each>
        <Text style={textStyle("caption")}>
          {row().interval > 0
            ? tr("jbots.subscriptions.autoRefresh", { minutes: formatCount(row().interval) })
            : tr("jbots.subscriptions.manualRefresh")}
        </Text>
        <Text style={textStyle("caption")}>
          {tr("jbots.subscriptions.updated", {
            time: formatTimestamp(row().observedAt ?? undefined) || tr("jbots.subscriptions.neverUpdated"),
          })}
        </Text>
      </View>
    </ModalDialog>
  );
}

export function SubscriptionsView() {
  watchUsage();
  const selection = signal<{ sourceId: string; device: string; connection: ReturnType<typeof backendConnection> } | null>(null);
  const selectedRow = computed(() => {
    const selected = selection();
    if (!selected || selected.device !== deviceContext() || selected.connection !== backendConnection()) return;
    return usageRows().find(row => row.sourceId === selected.sourceId);
  });
  effect(() => {
    if (selection() && !selectedRow()) selection.set(null);
  });
  const emptyDetail = () => {
    const name = fleetDeviceById(deviceContext())?.name;
    return name ? tr("jbots.subscriptions.emptyOnDevice", { device: name }) : tr("jbots.subscriptions.emptyGuide");
  };
  return (
    <View accessibilityLabel="jbots-subscriptions" style={{ minWidth: 0, gap: space.sm }}>
      <If when={usageError()}>{error => <InlineBanner tone="neutral" message={error()} />}</If>
      <If when={usageRows().length > 0} else={
        <If when={!usageError()}>
          <If when={usageBusy()} else={
            <StudioEmpty icon="activity" message={tr("jbots.subscriptions.empty")} detail={emptyDetail()} />
          }>
            <LoadingSpinner />
          </If>
        </If>
      }>
        <ResourceList items={usageRows()} keyOf={row => row.sourceId}>
          {row => <SubscriptionRow row={row} onOpen={() => selection.set({
            sourceId: row().sourceId, device: deviceContext(), connection: backendConnection(),
          })} />}
        </ResourceList>
      </If>
      <If when={selectedRow()}>
        {row => <SubscriptionDetails row={row} onClose={() => selection.set(null)} />}
      </If>
    </View>
  );
}
