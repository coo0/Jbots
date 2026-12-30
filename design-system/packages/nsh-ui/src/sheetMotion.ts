import {
  Animated, PanResponder, cleanup, createAnimatedValue, effect, signal, untracked, windowSize,
  type AnimatedNode, type CompositeAnimation, type ViewStyle,
} from "nsh";
import {
  MOTION_DURATION, MOTION_EASE_OUT_BEZIER, MOTION_LINEAR, MOTION_SPRING, REDUCED_MOTION_FADE_MS,
  createReleaseVelocity, motionReduced, recentPress, rubberBand,
} from "./motion";

export type SheetEdge = "bottom" | "left" | "right" | "center";

export interface SheetMotionOptions {
  open: () => boolean;
  edge: () => SheetEdge;
  /** Full slide distance in px (sheet height for bottom, drawer width for left/right). */
  extent: () => number;
  /** Keep mounted during exit animation even in headless test host (for in-tree overlays). */
  animateHeadlessExit?: boolean;
  compact?: () => boolean;
  instant?: () => boolean;
  /** Return false to keep the sheet open (e.g. unsaved form). */
  canDismiss?: () => boolean;
  onDismiss?: () => void;
}

/** Dragging past fully open stretches the sheet by up to this fraction of its size. */
const STRETCH_LIMIT = 0.04;
/** A centered card starts this far towards the press that opened it. */
const ORIGIN_NUDGE = { fraction: 0.06, limit: 20 };
/** Seconds of the release velocity that count towards where the sheet would land. */
const RELEASE_PROJECTION_S = 0.18;

/**
 * One native progress value drives both the sheet position and backdrop.
 * Opening, restoring and flinging away are springs, so a sheet caught or
 * reversed midway goes on from the speed it already has.
 */
export function createSheetMotion(options: SheetMotionOptions) {
  const present = signal(untracked(options.open));
  const progress = createAnimatedValue(0);
  let activeAnim: CompositeAnimation | null = null;
  let dragging = false;
  /** Release speed (progress/s) that a drag hands to the dismissal it causes. */
  let releaseVelocity = 0;
  const originOffset = signal({ x: 0, y: 8 });
  const captureOrigin = () => {
    const press = recentPress();
    const { width, height } = windowSize();
    const nudge = (distance: number) =>
      Math.max(-ORIGIN_NUDGE.limit, Math.min(ORIGIN_NUDGE.limit, distance * ORIGIN_NUDGE.fraction));
    originOffset.set(press ? { x: nudge(press.x - width / 2), y: nudge(press.y - height / 2) } : { x: 0, y: 8 });
  };
  if (untracked(options.open)) untracked(captureOrigin);

  const stopAnim = () => {
    const previous = activeAnim;
    activeAnim = null;
    previous?.stop();
  };
  cleanup(stopAnim);

  const endDrag = () => {
    if (!dragging) return;
    dragging = false;
    progress.flattenOffset();
  };

  // A running animation is replaced, not stopped: stopping would drop its velocity.
  const moveTo = (target: 0 | 1, velocity?: number, onDone?: (finished: boolean) => void) => {
    const centered = untracked(options.edge) === "center";
    const compact = options.compact?.();
    const animation = motionReduced()
      ? Animated.timing(progress, { toValue: target, duration: REDUCED_MOTION_FADE_MS, easing: MOTION_LINEAR })
      : target === 0 && !velocity
        // A fixed time, not a spring's tail: a closing sheet unmounts only once it is done.
        ? Animated.timing(progress, {
            toValue: 0,
            duration: centered ? MOTION_DURATION.sheetOutDesktop
              : compact ? MOTION_DURATION.sheetOutMobile : MOTION_DURATION.drawerOut,
            easing: MOTION_EASE_OUT_BEZIER,
          })
        : Animated.spring(progress, {
            ...(compact ? MOTION_SPRING.surfaceCompact : MOTION_SPRING.surface),
            toValue: target,
            ...(velocity === undefined ? undefined : { velocity }),
          });
    activeAnim = animation;
    void animation.start(({ finished }) => {
      if (animation !== activeAnim) return;
      activeAnim = null;
      onDone?.(finished);
    });
  };

  effect(() => {
    const isOpen = options.open();
    if (isOpen) {
      if (!untracked(present)) {
        stopAnim();
        untracked(captureOrigin);
        progress.set(0);
        present.set(true);
      }
      if (dragging) return;
      if (options.instant?.()) {
        stopAnim();
        progress.set(1);
        return;
      }
      moveTo(1);
      return;
    }

    if (!untracked(present)) return;
    endDrag();
    const velocity = releaseVelocity;
    releaseVelocity = 0;
    if (options.instant?.() && !options.animateHeadlessExit) {
      stopAnim();
      progress.set(0);
      present.set(false);
      return;
    }

    moveTo(0, velocity, finished => {
      if (finished && !options.open()) present.set(false);
    });
  });

  const restoreOpen = (velocity: number) => {
    if (motionReduced() || options.instant?.()) {
      stopAnim();
      progress.set(1);
      return;
    }
    moveTo(1, velocity);
  };

  const release = createReleaseVelocity();
  const panResponder = PanResponder.create({
    onStartShouldSetPanResponder: () => false,
    onMoveShouldSetPanResponder: (_event, state) => {
      if (!options.open() || !options.onDismiss) return false;
      const edge = options.edge();
      if (edge === "center") return false;
      if (edge === "bottom") return state.dy > 8 && Math.abs(state.dy) > Math.abs(state.dx) * 1.2;
      if (edge === "left") return state.dx < -8 && Math.abs(state.dx) > Math.abs(state.dy) * 1.2;
      return state.dx > 8 && Math.abs(state.dx) > Math.abs(state.dy) * 1.2;
    },
    onPanResponderTerminationRequest: () => false,
    onPanResponderGrant: () => {
      release.start();
      stopAnim();
      // Keep the exact presentation value on the UI thread, even when a
      // finger takes over during an animation.
      progress.extractOffset();
      dragging = true;
    },
    onPanResponderMove: (event, state) => {
      if (!dragging) return;
      release.move(event.timestamp);
      const edge = options.edge();
      const span = Math.max(180, options.extent());
      const rawDelta = edge === "bottom" ? state.dy : edge === "left" ? -state.dx : state.dx;
      progress.set(rawDelta >= 0 ? -Math.min(1, rawDelta / span) : rubberBand(-rawDelta, span, STRETCH_LIMIT));
    },
    onPanResponderRelease: (event, state) => {
      if (!dragging) return;
      endDrag();
      const edge = options.edge();
      const span = Math.max(180, options.extent());
      const rawDelta = edge === "bottom" ? state.dy : edge === "left" ? -state.dx : state.dx;
      const { vx, vy } = release.read(event.timestamp, state);
      const velocity = edge === "bottom" ? vy : edge === "left" ? -vx : vx;
      const allowed = options.canDismiss ? options.canDismiss() : true;
      // Where the finger was heading decides, so a flick back up keeps the sheet.
      const landing = rawDelta + velocity * RELEASE_PROJECTION_S;
      const progressVelocity = Math.max(-8, Math.min(4, -velocity / span));
      if (allowed && (landing > span * 0.32 || velocity > 480)) {
        releaseVelocity = Math.min(0, progressVelocity);
        options.onDismiss?.();
        // A guarded form can decline dismissal.
        if (!options.open()) return;
        releaseVelocity = 0;
      }
      restoreOpen(Math.max(-4, progressVelocity));
    },
    onPanResponderTerminate: () => {
      if (!dragging) return;
      endDrag();
      if (options.open()) restoreOpen(0);
    },
  });

  const backdropOpacity = progress.interpolate({
    inputRange: [0, 1],
    outputRange: [0, 1],
    extrapolate: "clamp",
  });

  const surfaceTransform = (): ViewStyle["transform"] | undefined => {
    if (motionReduced()) return undefined;
    const edge = options.edge();
    const span = Math.max(180, options.extent());
    if (edge !== "center") {
      // Past fully open the sheet stretches from its docked edge. Moving it
      // instead would open a gap between the sheet and the edge of the screen.
      const away = edge === "left" ? -1 : 1;
      const travel = progress.interpolate({
        inputRange: [0, 1, 1 + STRETCH_LIMIT], extrapolate: "clamp",
        outputRange: [away * span, 0, -away * options.extent() * STRETCH_LIMIT / 2],
      });
      const stretch = progress.interpolate({
        inputRange: [0, 1, 1 + STRETCH_LIMIT], extrapolate: "clamp", outputRange: [1, 1, 1 + STRETCH_LIMIT],
      });
      return edge === "bottom"
        ? [{ translateY: travel }, { scaleY: stretch }]
        : [{ translateX: travel }, { scaleX: stretch }];
    }
    const from = originOffset();
    return [
      { translateX: progress.interpolate({ inputRange: [0, 1], outputRange: [from.x, 0] }) },
      { translateY: progress.interpolate({ inputRange: [0, 1], outputRange: [from.y, 0] }) },
      { scale: progress.interpolate({ inputRange: [0, 1], outputRange: [0.975, 1] }) },
    ];
  };

  const surfaceOpacity = (): number | AnimatedNode => {
    if (motionReduced() || options.edge() === "center") {
      return progress.interpolate({ inputRange: [0, 1], outputRange: [0, 1], extrapolate: "clamp" });
    }
    // Edge sheets & drawers remain solid and opaque while sliding from off-screen.
    return 1;
  };

  return {
    present,
    progress,
    backdropOpacity,
    surfaceTransform,
    surfaceOpacity,
    panHandlers: panResponder.panHandlers,
  };
}
