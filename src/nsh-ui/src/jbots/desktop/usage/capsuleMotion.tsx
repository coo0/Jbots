import { Animated, Canvas, cleanup, computed, createAnimatedValue, Easing, effect, signal, untracked, View } from "nsh";
import { numberFormatterAtLocale } from "../../../../../shared/i18n/formatNumber";
import { currentLocale, tr } from "../../../i18n";
import { formatUsage } from "../../shared/usage/format";
import type { UsageItem, UsageRow } from "../../shared/usage/types";
import { backendConnection, entryDeviceId, fleetActive } from "../../../bridge";
import { fleetDeviceById } from "../../../fleetStore";
import { sessionKey } from "../../../state";
import { onComposerTokenUsage } from "../../../composerStatusStore";
import { formatCount } from "../../../format";
import { palette, space, textSize } from "../../../theme";
import { isHeadlessMotionSync, motionReduced } from "../../../ui/motion";
import { liveRequest } from "./capsuleModel";

// The native entry stays connected when a peer drops. Invalidate both the
// token queue and the balance baseline until that peer is online again.
export function motionSessionKey(id: string | null, device: string) {
  if (!id || (fleetActive() && device !== entryDeviceId() && fleetDeviceById(device)?.state !== "online")) return null;
  return sessionKey(id, device);
}

type Burst = NonNullable<ReturnType<typeof liveRequest>>;

// A completed request can arrive after its turn leaves runningTurns. Scope by
// live pane, request start time and attempt id, not the current running turn.
export function tokenBurstListener(key: string, after: number, play: (burst: Burst) => void) {
  const seen = new Set<string>();
  return (payload: Record<string, unknown>, eventKey: string, seq: number | null) => {
    if (eventKey !== key || seq === null || typeof payload.turnId !== "string" || !payload.turnId) return;
    const request = liveRequest(payload, after);
    if (!request || seen.has(request.id)) return;
    if (seen.size >= 256) seen.delete(seen.values().next().value!);
    seen.add(request.id);
    play(request);
  };
}

type Provider = { deviceId?: string; row: UsageRow; item: UsageItem; remaining: number };
type Pop = { id: number; text: string; balance: boolean };

// Compare provider snapshots, not session costs. A switch, quota reset or
// refresh of an existing sample must never generate a spend event.
export function balanceTracker() {
  let previous: Provider | null = null;
  return (next: Provider | null) => {
    const old = previous;
    const changed = old?.deviceId !== next?.deviceId || old?.row.sourceId !== next?.row.sourceId || old?.row.template !== next?.row.template ||
      old?.row.primary !== next?.row.primary || old?.item.planName !== next?.item.planName ||
      old?.item.unit !== next?.item.unit || old?.item.resetsAt !== next?.item.resetsAt;
    if (changed || !next?.row.observedAt || !old?.row.observedAt) {
      previous = next;
      return { changed, amount: 0 };
    }
    if (next.row.observedAt <= old.row.observedAt) return { changed, amount: 0 };
    previous = next;
    return { changed, amount: Math.max(0, old.remaining - next.remaining) };
  };
}

function SpendPop(props: { text: string; done: () => void }) {
  const phase = createAnimatedValue(0);
  const widthPx = createAnimatedValue(0);
  const inputRange = [0, .12, .72, 1];
  // Map centered CSS percentages onto a right-anchored native text canvas.
  const scale = phase.interpolate({ inputRange, outputRange: [.72, 1, 1.22, 1.34] });
  const center = phase.interpolate({ inputRange, outputRange: [-.58, -.64, -.96, -1.10] });
  const travel = phase.interpolate({ inputRange, outputRange: [0, -28, -95, -100] });
  const x = center.add(scale.mul(.5)).mul(widthPx).add(scale.mul(space.xs)).add(travel);
  const y = phase.interpolate({ inputRange, outputRange: [0, -.01, -.04, -.05] }).mul(textSize(14));
  const opacity = phase.interpolate({ inputRange, outputRange: [0, 1, 1, 0] });
  // Restart easing at every keyframe. The slow tail before 72% gives the pause.
  const easing = Easing.bezier(.16, .84, .24, 1);
  const animation = Animated.sequence([
    Animated.timing(phase, { toValue: .12, duration: 360, easing }),
    Animated.timing(phase, { toValue: .72, duration: 1800, easing }),
    Animated.timing(phase, { toValue: 1, duration: 840, easing }),
  ]);
  const fallback = setTimeout(props.done, 3200);
  void animation.start(({ finished }) => { if (finished) props.done(); });
  cleanup(() => { clearTimeout(fallback); animation.stop(); });
  return <View testID="jbots-consumption-pop" accessibilityElementsHidden
    style={{ position: "absolute", right: "100%", top: 0, height: 24, width: 168,
      pointerEvents: "none", opacity, transformOrigin: "right center", transform: [{ translateX: x }, { translateY: y }, { scale }] }}>
    <Canvas style={{ width: "100%", height: "100%" }} draw={(ctx, { width, height }) => {
      const colors = palette();
      ctx.font = `800 ${textSize(14)}px sans-serif`;
      ctx.fontVariantNumeric = "tabular-nums";
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      const end = width - space.xs;
      const measured = Math.min(end, ctx.measureText(props.text).width);
      widthPx.set(measured);
      const gradient = ctx.createLinearGradient(end - measured, 0, end, 0);
      gradient.addColorStop(0, colors.text);
      gradient.addColorStop(.62, colors.danger);
      gradient.addColorStop(1, colors.warning);
      ctx.fillStyle = gradient;
      ctx.shadowColor = colors.dangerSoft;
      ctx.shadowBlur = 4;
      ctx.fillText(props.text, end, height / 2, end);
    }} />
  </View>;
}

export function useTokenConsumption(props: {
  sessionKey: () => string | null;
  visible: () => boolean;
  provider?: () => Provider | null;
}) {
  const pending = signal<Pop[]>([]);
  let serial = 0;
  const enqueue = (text: string, balance: boolean) => pending.update(queue => [...queue, { id: ++serial, text, balance }]);
  const activeKey = computed(() => props.visible() && !motionReduced() && !isHeadlessMotionSync() ? props.sessionKey() : null);
  const scope = computed(() => {
    const key = activeKey();
    const connection = backendConnection();
    // inlineCapsules gates the surface. Tablets use the same origin-tagged events over OBP.
    return key && connection.state() === "connected" ? { key, connection } : null;
  });
  effect(() => {
    const active = scope();
    if (!active) return;
    const receive = tokenBurstListener(active.key, Date.now(), request =>
      enqueue(tr("jbots.capsules.tokens", { tokens: formatCount(request.tokens) }), false));
    const off = onComposerTokenUsage((payload, eventKey, seq) => untracked(() => {
      if (scope() === active) receive(payload, eventKey, seq);
    }));
    return () => { off(); pending.set([]); };
  });
  const tracker = computed(() => scope() ? balanceTracker() : null);
  effect(() => {
    const track = tracker();
    if (!track) return;
    const next = props.provider?.() ?? null;
    const { changed, amount } = track(next);
    if (changed) pending.update(queue => queue.filter(pop => !pop.balance));
    if (next && amount > 0) enqueue(`−${formatUsage(next.item, amount, numberFormatterAtLocale(currentLocale()))}`, true);
  });
  return () => <Each of={pending().slice(0, 1)} key={pop => pop.id}>{pop => {
    const current = pop();
    return <SpendPop text={current.text} done={() => pending.update(queue => queue[0] === current ? queue.slice(1) : queue)} />;
  }}</Each>;
}
