import { Animated, Canvas, cleanup, computed, createAnimatedValue, Easing, effect, signal, untracked, View } from "nsh";
import { tr } from "../../../i18n";
import { backendConnection, entryDeviceId, fleetActive } from "../../../bridge";
import { fleetDeviceById } from "../../../fleetStore";
import { sessionKey } from "../../../state";
import { isLinkedSubagentDescendant } from "../../../subagentLinkStore";
import { onComposerTokenUsage } from "../../../composerStatusStore";
import { formatCount } from "../../../format";
import { palette, space, textSize } from "../../../theme";
import { isHeadlessMotionSync, motionReduced } from "../../../ui/motion";
import { liveRequest } from "./capsuleModel";

// The native entry stays connected when a peer drops. Invalidate the
// token queue until that peer is online again.
export function motionSessionKey(id: string | null, device: string) {
  if (!id || (fleetActive() && device !== entryDeviceId() && fleetDeviceById(device)?.state !== "online")) return null;
  return sessionKey(id, device);
}

type Burst = NonNullable<ReturnType<typeof liveRequest>>;

// A completed request can arrive after its turn leaves runningTurns. Use
// device-scoped lineage, not current turn state, for child request attribution.
export function tokenBurstListener(key: string, after: number, play: (burst: Burst) => void) {
  const seen = new Set<string>();
  return (payload: Record<string, unknown>, eventKey: string, seq: number | null) => {
    if (seq === null || typeof payload.turnId !== "string" || !payload.turnId) return;
    const request = liveRequest(payload, after);
    if (!request) return;
    const belongs = eventKey === key ? payload.isSubagent === false
      : payload.isSubagent === true && isLinkedSubagentDescendant(eventKey, key);
    if (!belongs) return;
    const attemptKey = `${eventKey}\u0000${request.id}`;
    if (seen.has(attemptKey)) return;
    if (seen.size >= 256) seen.delete(seen.values().next().value!);
    seen.add(attemptKey);
    play(request);
  };
}

type Pop = { id: number; text: string };

export function drawTokenBurst(ctx: import("nsh").CanvasRenderingContext2D, text: string, end: number, height: number) {
  const colors = palette();
  ctx.font = `800 ${textSize(14)}px sans-serif`;
  ctx.fontVariantNumeric = "tabular-nums";
  ctx.textAlign = "right";
  ctx.textBaseline = "middle";
  const width = ctx.measureText(text).width;
  if (width <= 0 || end <= 0) return 0;
  // Android translates the shader with fillText's origin. Keep both the text
  // and gradient local to the right edge, including when long counts shrink.
  ctx.save();
  ctx.translate(end, height / 2);
  if (width > end) ctx.scale(end / width, 1);
  const gradient = ctx.createLinearGradient(-width, 0, 0, 0);
  gradient.addColorStop(0, colors.text);
  gradient.addColorStop(.62, colors.danger);
  gradient.addColorStop(1, colors.warning);
  ctx.fillStyle = gradient;
  ctx.shadowColor = colors.dangerSoft;
  ctx.shadowBlur = 4;
  ctx.fillText(text, 0, 0);
  ctx.restore();
  return Math.min(end, width);
}

// Anchor to the actual gap, not the window width. At the last keyframe the
// left edge reaches (1.10 + 1.34/2) text widths before the extra travel.
export function tokenBurstLayout(room: number, start: number, end: number, compact: boolean) {
  const inset = space.md + space.xs;
  const gap = room - start - end - 2 * inset;
  // A short single-row editor uses the gap for the draft. Float just above
  // the card there and when the two sets of buttons leave no readable lane.
  const floating = compact || !end || gap < 144;
  const available = floating ? Math.max(0, room - 2 * inset) : gap;
  const distance = floating ? 0 : Math.min(100, Math.max(0, available - 180));
  const width = Math.max(1, Math.min(168, Math.floor((available - distance) / 1.8)));
  return { floating, width, distance, right: inset + (floating ? 0 : end) };
}

function SpendPop(props: { text: string; layout: () => ReturnType<typeof tokenBurstLayout>; bottom: () => number; done: () => void }) {
  const phase = createAnimatedValue(0);
  const widthPx = createAnimatedValue(0);
  const inputRange = [0, .12, .72, 1];
  // Map centered CSS percentages onto a right-anchored native text canvas.
  const scale = phase.interpolate({ inputRange, outputRange: [.72, 1, 1.22, 1.34] });
  const center = phase.interpolate({ inputRange, outputRange: [-.58, -.64, -.96, -1.10] });
  const distance = createAnimatedValue(0);
  effect(() => distance.set(props.layout().distance));
  const travel = phase.interpolate({ inputRange, outputRange: [0, -.28, -.95, -1] }).mul(distance);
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
    style={{ position: "absolute", right: props.layout().right, height: 24, width: props.layout().width,
      bottom: props.layout().floating ? "100%" : props.bottom(),
      pointerEvents: "none", opacity, transformOrigin: "right center", transform: [{ translateX: x }, { translateY: y }, { scale }] }}>
    <Canvas style={{ width: "100%", height: "100%" }} draw={(ctx, { width, height }) => {
      widthPx.set(drawTokenBurst(ctx, props.text, width - space.xs, height));
    }} />
  </View>;
}

export function useTokenConsumption(props: {
  sessionKey: () => string | null;
  visible: () => boolean;
  room: () => number;
  startWidth: () => number;
  endWidth: () => number;
  compact: () => boolean;
  bottom: () => number;
}) {
  const layout = computed(() => tokenBurstLayout(props.room(), props.startWidth(), props.endWidth(), props.compact()));
  const pending = signal<Pop[]>([]);
  let serial = 0;
  const enqueue = (text: string) => pending.update(queue => [...queue, { id: ++serial, text }]);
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
      enqueue(tr("jbots.capsules.tokens", { tokens: formatCount(request.tokens) })));
    const off = onComposerTokenUsage((payload, eventKey, seq) => untracked(() => {
      if (scope() === active) receive(payload, eventKey, seq);
    }));
    return () => { off(); pending.set([]); };
  });
  return () => <Each of={pending().slice(0, 1)} key={pop => pop.id}>{pop => {
    const current = pop();
    return <SpendPop layout={layout} bottom={props.bottom} text={current.text} done={() => pending.update(queue => queue[0] === current ? queue.slice(1) : queue)} />;
  }}</Each>;
}
