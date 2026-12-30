import { cleanup, createAnimatedValue, PanResponder, platform, signal, untracked, View, windowSize, type JSX } from "nsh";
import { popSettingsCompactSubpage } from "../../settingsNav";
import { activeScene, auxPaneOpen, canGoBack, goBackScene, navigateScene } from "../../state";
import { createReleaseVelocity, isHeadlessMotionSync, MOTION_LINEAR, MOTION_SPRING, motionReduced } from "../motion";

const touchEdgePlatform = () => platform.os === "ios" || platform.os === "android";
/** One unit of the drag value in px (springs rest at 0.001 units). */
const EDGE_BACK_SPAN_PX = 320;
/** How far to the left the page below starts, as a share of the width: it trails the page that leaves. */
const PARALLAX = 0.22;
/** The leaving page keeps the finger's speed, within these times. */
const EXIT_MS = { min: 50, max: 130 };

/** True while a swipe lands on the page it went back to, which the gesture moves into place itself. */
export const edgeBackLanding = signal(false);

export function PhoneEdgeBackGesture(props: { enabled: boolean; children?: JSX.Element }): JSX.Element {
  const canSwipeBack = () => auxPaneOpen() || canGoBack() || activeScene() === "settings" || activeScene() === "sessions";
  const offset = createAnimatedValue(0);
  let committing = false;
  let dragging = false;
  let disposed = false;
  cleanup(() => {
    disposed = true;
    edgeBackLanding.set(false);
    void offset.stop();
  });

  const performBack = () => {
    if (auxPaneOpen()) {
      auxPaneOpen.set(false);
      return;
    }
    if (activeScene() === "settings" && popSettingsCompactSubpage()) return;
    if (activeScene() === "sessions") {
      navigateScene("all-sessions");
      return;
    }
    if (canGoBack()) goBackScene();
  };

  const endDrag = () => {
    if (!dragging) return;
    dragging = false;
    offset.flattenOffset();
  };

  const settle = (velocity?: number) => {
    if (motionReduced() || isHeadlessMotionSync()) {
      offset.set(0);
      return;
    }
    void offset.spring(0, { ...MOTION_SPRING.surfaceCompact, ...(velocity === undefined ? undefined : { velocity }) });
  };

  const commit = async (dx: number, vx: number) => {
    if (motionReduced() || isHeadlessMotionSync()) {
      offset.set(0);
      performBack();
      return;
    }
    committing = true;
    const width = untracked(windowSize).width;
    const remaining = Math.max(0, width - dx);
    const duration = Math.max(EXIT_MS.min, Math.min(EXIT_MS.max, remaining / Math.max(1, vx) * 1000));
    await offset.timing(width / EDGE_BACK_SPAN_PX, { duration, easing: MOTION_LINEAR });
    if (disposed) return;
    edgeBackLanding.set(true);
    performBack();
    offset.set(-PARALLAX * width / EDGE_BACK_SPAN_PX);
    settle();
    // The page that arrives reads the flag as it mounts, within this turn's commit.
    setTimeout(() => {
      committing = false;
      if (!disposed) edgeBackLanding.set(false);
    }, 0);
  };

  const release = createReleaseVelocity();
  const responder = PanResponder.create({
    onStartShouldSetPanResponder: (_event, state) =>
      !committing && touchEdgePlatform() && props.enabled && canSwipeBack() && state.x0 <= 24,
    onMoveShouldSetPanResponder: (_event, state) =>
      !committing && touchEdgePlatform() && props.enabled && canSwipeBack() && state.x0 <= 24 && state.dx > 12 && Math.abs(state.dx) > Math.abs(state.dy),
    onPanResponderTerminationRequest: () => false,
    onPanResponderGrant: () => {
      release.start();
      // A page still settling is caught where it is.
      offset.extractOffset();
      dragging = true;
    },
    onPanResponderMove: (event, state) => {
      release.move(event.timestamp);
      if (!dragging || motionReduced()) return;
      offset.set(Math.max(0, state.dx) / EDGE_BACK_SPAN_PX);
    },
    onPanResponderRelease: (event, state) => {
      endDrag();
      const { vx } = release.read(event.timestamp, state);
      const projected = state.dx + vx * 0.16;
      // Dragged far but thrown back to the edge, the page stays.
      const committed = projected >= 72 && (state.dx >= 72 || (state.dx >= 24 && (vx > 460 || projected >= 110)))
        && Math.abs(state.dy) < 90;
      if (committed) void commit(state.dx, vx);
      else settle(vx / EDGE_BACK_SPAN_PX);
    },
    onPanResponderTerminate: () => {
      endDrag();
      if (!committing) settle();
    },
  });

  return (
    <View
      {...responder.panHandlers}
      style={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        flexDirection: "column",
        position: "relative",
        transform: [{ translateX: offset.mul(EDGE_BACK_SPAN_PX) }],
      }}
    >
      {props.children}
    </View>
  );
}
