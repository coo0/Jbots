import { Canvas, computed, effect, Scroll, signal, Text, untracked, View, type JSX, type Placement, type ViewRef } from "nsh";
import { numberFormatterAtLocale } from "../../../../../shared/i18n/formatNumber";
import { formatTimestamp } from "../../../format";
import { currentLocale, tr } from "../../../i18n";
import { designTokens } from "../../../generated/designTokens";
import { fontMono, palette, radii, resolvedScheme, space, textLineHeight, textSize, textStyle, uiFontWeight } from "../../../theme";
import { PopupOverlay, PopupPresence } from "../../../ui/popupPresence";
import { Button, focusRingStyle, TooltipBubble } from "../../../ui/primitives";
import { balanceColor, balanceLayers } from "../../shared/usage/format";
import { ensureUsageCurrent, refreshUsage, usageBusy, usageLabel, usageRows, watchUsage } from "../../shared/usage/store";
import { openSubscriptions } from "../../shared/usage/subscriptions";
import type { UsageItem } from "../../shared/usage/types";
import { percentLabel, primaryUsage, providerCapsuleLabel } from "./capsuleModel";

const format = computed(() => numberFormatterAtLocale(currentLocale()));
export const contextCapsuleLabel = (ratio: number | null) => ratio === null ? "—" : percentLabel(ratio, format());
export function contextRingColor(left: number | null) {
  if (left === null) return palette().borderStrong;
  const colors = designTokens[resolvedScheme()].skinPaintDefaults;
  // Subtracting the used fraction can leave an exact 30% just above .30.
  if (left <= .30 + Number.EPSILON) return colors["color.status.danger.content"];
  if (left <= .40) return colors["color.status.danger.emphasis"];
  if (left <= .50) return colors["color.identity.project.orange"];
  if (left <= .60) return colors["color.identity.project.blue"];
  return palette().success;
}

const HEIGHT = 24;
const DIAMETER = 18;
export function UsageCapsule(props: {
  testID: string;
  accessibilityLabel: string;
  accessibilityDescription?: string;
  fraction?: number | null;
  color?: string;
  balance?: number;
  tooltip?: JSX.Element;
  anchorRef?: (anchor: ViewRef) => void;
  onPress: (anchor: ViewRef | null) => void;
}) {
  let trigger: ViewRef | null = null;
  return <View ref={el => { trigger = el; props.anchorRef?.(el); }} role="button" testID={props.testID} accessibilityLabel={props.accessibilityLabel}
    accessibilityDescription={props.accessibilityDescription} tooltip={props.tooltip}
    onPress={() => props.onPress(trigger)} focusVisibleStyle={focusRingStyle()}
    hoverStyle={{ backgroundColor: palette().surfaceSubtle }}
    style={{ width: HEIGHT, height: HEIGHT, borderRadius: HEIGHT / 2, flexShrink: 0,
      alignItems: "center", justifyContent: "center", cursor: "pointer" }}>
    <Canvas style={{ width: DIAMETER, height: DIAMETER, pointerEvents: "none" }}
      draw={(ctx, { width, height }) => {
        const layers = props.balance == null ? null : balanceLayers(props.balance);
        const stroke = layers ? 3 : 2;
        const radius = (Math.min(width, height) - stroke) / 2;
        if (radius <= 0) return;
        const start = -Math.PI / 2;
        ctx.lineWidth = stroke;
        const arc = (from: number, length: number, color: string) => {
          if (length <= 0) return;
          ctx.beginPath();
          ctx.arc(width / 2, height / 2, radius, from, from + length);
          if (length === 2 * Math.PI) ctx.closePath();
          ctx.strokeStyle = color;
          ctx.stroke();
        };
        if (layers) {
          const step = 2 * Math.PI / 12;
          const gap = step * .16;
          for (let i = 0; i < 12; i++) {
            const from = start + step * i + gap / 2;
            const fill = Math.min(1, Math.max(0, layers.fraction * 12 - i));
            if (fill < 1) arc(from, step - gap, layers.base);
            arc(from, (step - gap) * fill, layers.color);
          }
          return;
        }
        const fraction = props.fraction ?? 0;
        if (fraction < 1) arc(start, 2 * Math.PI, palette().borderStrong);
        if (props.color) arc(start, 2 * Math.PI * Math.min(1, fraction), props.color);
      }} />
  </View>;
}

export function useProviderCapsule(model: () => { deviceId: string; modelId: string } | null, owner: () => string, visible: () => boolean) {
  const expires = signal(0);
  const modelId = () => model()?.modelId ?? null;
  const device = computed(() => model()?.deviceId ?? "");
  const watching = computed(() => visible() && Boolean(modelId()));
  watchUsage(watching, device);
  effect(() => {
    const id = watching() && modelId();
    const target = device();
    if (id) untracked(() => void ensureUsageCurrent(id, target));
  });
  const usage = computed(() => {
    expires();
    const sample = watching() ? primaryUsage(usageRows(device()), modelId(), Date.now()) : null;
    return sample && { ...sample, deviceId: device() };
  });
  effect(() => {
    const expiry = usage()?.expiry;
    if (expiry == null || !Number.isFinite(expiry)) return;
    const id = setTimeout(() => expires.update(n => n + 1), Math.max(0, Math.min(2_147_483_647, expiry - Date.now())));
    return () => clearTimeout(id);
  });
  const label = () => {
    const selected = usage();
    return selected ? providerCapsuleLabel(selected.item, selected.remaining, format()) : "";
  };
  const target = computed(() => usage() ? JSON.stringify([owner(), device(), modelId(), usage()?.row.sourceId]) : null);
  const popover = signal<{ target: string; anchor: ViewRef | null } | null>(null);
  const refreshing = () => usageBusy(device());
  effect(() => { target(); popover.set(null); });
  const refresh = async () => {
    const current = usage();
    if (!current || popover()?.target !== target() || refreshing()) return;
    await refreshUsage(current.row.sourceId, device());
  };
  const close = () => popover.set(null);
  const open = (anchor: ViewRef | null) => {
    const key = target();
    if (key && anchor) popover.set({ target: key, anchor });
  };
  const dismiss = () => { const anchor = popover()?.anchor; close(); anchor?.focus(); };
  const trigger = () => <If when={usage()}>{selected => <UsageCapsule
    testID="jbots-provider-capsule"
    accessibilityLabel={tr("jbots.capsules.providerValue", { name: selected().row.name, value: label() })}
    accessibilityDescription={usageLabel(selected().item)}
    balance={selected().remaining}
    tooltip={<TooltipBubble text={tr("jbots.capsules.providerValue", { name: selected().row.name, value: usageLabel(selected().item) })} />}
    onPress={open} />}</If>;
  const placement = signal<Placement>("top");
  const shown = computed(() => {
    const current = popover();
    const sample = usage();
    return current && sample && current.target === target() ? { target: current.target, sample } : null;
  });
  const detail = (Surface: (props: {
    placement: Placement; align: "end"; onClose: () => void; testID: string; children?: JSX.Element;
  }) => JSX.Element) => <PopupPresence when={shown()}>{snapshot => {
    const selected = () => snapshot().sample;
    return <PopupOverlay anchor={popover()?.anchor ?? null} placement="top" align="end" offset={6} margin={8} onPosition={pos => placement.set(pos.placement)}
      onCancel={dismiss} onPressOutside={close}>
      {/* Keep the exit animation, but never paint a snapshot after its owner changes. */}
      <If when={snapshot().target === target()}>
        <Surface testID="jbots-provider-detail" placement={placement()} align="end" onClose={dismiss}>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: space.sm }}>
            <Text style={{ color: palette().text, fontSize: textSize(13), lineHeight: textLineHeight(13, 1.3),
              fontWeight: uiFontWeight("600"), flex: 1, numberOfLines: 1, textOverflow: "ellipsis" }}>{selected().row.name}</Text>
            <Text style={{ color: balanceColor(selected().item), fontSize: textSize(12),
              lineHeight: textLineHeight(12, 1.3), fontWeight: "500", fontFamily: fontMono(), fontVariant: ["tabular-nums"],
              maxWidth: "55%", numberOfLines: 1, textOverflow: "ellipsis" }}>{providerCapsuleLabel(selected().item, selected().remaining, format())}</Text>
          </View>
          <BalanceMeter remaining={selected().remaining} />
          <ScrollDetails items={selected().row.items} />
          <If when={selected().row.severity !== "normal"}>
            <Text style={textStyle("caption", { color: palette().warning })}>{tr("jbots.capsules.low")}</Text>
          </If>
          <View style={{ gap: space.chip, paddingTop: space.xs, borderTopWidth: 1, borderColor: palette().borderSubtle }}>
            <If when={selected().row.observedAt != null}>
              <DetailLine label={tr("jbots.capsules.updated")} value={formatTimestamp(selected().row.observedAt ?? undefined)} />
            </If>
            <DetailLine label={tr("jbots.capsules.refresh")} value={selected().row.interval > 0
              ? tr("jbots.capsules.interval", { minutes: format()(selected().row.interval) }) : tr("jbots.capsules.manual")} />
          </View>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
            <Button pill variant="secondary" size="sm" label={tr("common.refresh")} disabled={refreshing()} onPress={() => void refresh()} />
            <Button pill variant="secondary" size="sm" label={tr("jbots.capsules.subscriptions")} onPress={() => { close(); openSubscriptions(device()); }} />
          </View>
        </Surface>
      </If>
    </PopupOverlay>;
  }}</PopupPresence>;
  return { usage, label, open, close, trigger, detail };
}

function BalanceMeter(props: { remaining: number }) {
  const layers = computed(() => balanceLayers(props.remaining));
  return <View style={{ height: 6, width: "100%", borderRadius: radii.pill, overflow: "hidden", backgroundColor: layers().base }}>
    <View style={{ height: "100%", width: `${layers().fraction * 100}%`, backgroundColor: layers().color }} />
  </View>;
}

function DetailLine(props: { label: string; value: string; color?: string }) {
  return <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", alignItems: "center", gap: space.xs }}>
    <Text style={{ color: palette().textMuted, fontSize: textSize(12), lineHeight: textLineHeight(12, 1.35) }}>{props.label}</Text>
    <Text style={{ color: props.color ?? palette().textSecondary, fontSize: textSize(11), lineHeight: textLineHeight(11, 1.35),
      fontFamily: fontMono(), fontVariant: ["tabular-nums"], maxWidth: "100%" }}>{props.value}</Text>
  </View>;
}

function ScrollDetails(props: { items: UsageItem[] }) {
  return <Scroll style={{ maxHeight: 220 }} contentStyle={{ gap: space.sm }}>
    <Each of={props.items}>{item => <View style={{ gap: space.hair }}>
      <If when={item().planName}><Text style={textStyle("caption", { color: palette().text })}>{item().planName}</Text></If>
      <If when={item().remaining != null}><DetailLine label={tr("jbots.capsules.remaining")} value={usageLabel(item())} color={balanceColor(item())} /></If>
      <If when={item().total != null}><DetailLine label={tr("jbots.capsules.total")} value={usageLabel({ ...item(), remaining: item().total })} /></If>
      <If when={item().used != null}><DetailLine label={tr("jbots.capsules.used")} value={usageLabel({ ...item(), remaining: item().used })} /></If>
      <If when={item().resetsAt != null}><DetailLine label={tr("jbots.capsules.reset")} value={formatTimestamp(item().resetsAt ?? undefined)} /></If>
      <If when={item().extra}><Text style={textStyle("caption", { color: palette().textMuted })}>{item().extra}</Text></If>
    </View>}</Each>
  </Scroll>;
}
