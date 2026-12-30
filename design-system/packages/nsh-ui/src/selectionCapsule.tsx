import { Animated, View, cleanup, createAnimatedValue, effect, signal, untracked,
  type CompositeAnimation, type ViewStyle } from "nsh";
import {
  MOTION_DURATION, MOTION_LINEAR, MOTION_SPRING, MOTION_SPRING_UNIT_PX, motionReduced,
} from "./motion";

/** Measured layout box for one tab inside a tablist container. */
export interface CapsuleFrame {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * Selection indicator shared by tabs with measured label frames.
 * Keep the animated center and width in tablist coordinates (in spring units).
 * A second click retargets them in flight, position and speed included.
 * Wrapped tabs change rows only while invisible. Reflow snaps into place.
 */
export interface SelectionCapsuleProps {
  value: () => string;
  frames: () => Record<string, CapsuleFrame>;
  style: () => ViewStyle;
  mode?: "pill" | "underline";
  compact?: boolean;
  instantMotion?: boolean;
  testID?: string;
}

export function SelectionCapsule(props: SelectionCapsuleProps) {
  const mode = () => props.mode ?? "pill";
  const displayedBox = signal<CapsuleFrame | null>(null);
  const center = createAnimatedValue(0);
  const width = createAnimatedValue(1 / MOTION_SPRING_UNIT_PX);
  const opacity = createAnimatedValue(1);
  const midpoint = (box: CapsuleFrame) => box.x + box.width / 2;
  let committedValue: string | null = null;
  let destination: CapsuleFrame | null = null;
  let activeAnim: CompositeAnimation | null = null;

  const stopFlight = () => {
    const previous = activeAnim;
    activeAnim = null;
    previous?.stop();
  };
  cleanup(stopFlight);

  const place = (x: number, w: number) => {
    center.set(x / MOTION_SPRING_UNIT_PX);
    width.set(w / MOTION_SPRING_UNIT_PX);
  };

  // Replaces a flight without stopping it first, so the springs keep their velocity.
  const moveTo = (x: number, w: number, alpha: number, fadeMs: number, done?: () => void) => {
    const spring = props.compact ? MOTION_SPRING.surface : MOTION_SPRING.control;
    const fade = Animated.timing(opacity, { toValue: alpha, duration: fadeMs, easing: MOTION_LINEAR });
    const animation = alpha === 0 ? fade : Animated.parallel([
      Animated.spring(center, { ...spring, toValue: x / MOTION_SPRING_UNIT_PX }),
      Animated.spring(width, { ...spring, toValue: w / MOTION_SPRING_UNIT_PX }),
      fade,
    ]);
    activeAnim = animation;
    void animation.start(({ finished }) => {
      if (activeAnim !== animation) return;
      activeAnim = null;
      if (finished) done?.();
    });
  };

  effect(() => {
    const nextValue = props.value();
    if (!nextValue) {
      stopFlight();
      committedValue = null;
      destination = null;
      displayedBox.set(null);
      return;
    }
    const target = props.frames()[nextValue];
    if (!target || target.width <= 0 || target.height <= 0) return;

    const from = untracked(displayedBox);
    const sameSelection = committedValue === nextValue;
    const instant = motionReduced() || props.instantMotion;
    // Layout events from unrelated tabs must not interrupt the active transition.
    if (!instant && sameSelection && destination &&
        destination.x === target.x && destination.y === target.y &&
        destination.width === target.width && destination.height === target.height) return;

    committedValue = nextValue;
    destination = target;
    const x = midpoint(target);
    if (!from || sameSelection || instant) {
      stopFlight();
      place(x, target.width);
      opacity.set(1);
      displayedBox.set(target);
      return;
    }

    const duration = props.compact ? MOTION_DURATION.capsuleMobile : MOTION_DURATION.capsuleDesktop;
    if (Math.abs(from.y - target.y) <= 4) {
      displayedBox.set(target);
      moveTo(x, target.width, 1, duration);
      return;
    }

    const shift = target.y > from.y ? 8 : -8;
    stopFlight();
    moveTo(0, 0, 0, MOTION_DURATION.instant, () => {
      place(x - shift, target.width);
      displayedBox.set(target);
      moveTo(x, target.width, 1, duration);
    });
  });

  return (
    <If when={displayedBox()}>
      {box => (
        <View
          testID={props.testID}
          focusable={false}
          accessibilityElementsHidden
          style={[
            {
              pointerEvents: "none",
              position: "absolute",
              left: box().x,
              width: box().width,
              ...(mode() === "underline" ? { bottom: -1, height: 2 } : { top: box().y, height: box().height }),
              opacity,
              transform: [
                { translateX: center.mul(MOTION_SPRING_UNIT_PX).sub(midpoint(box())) },
                { scaleX: width.mul(MOTION_SPRING_UNIT_PX / box().width) },
              ],
            },
            props.style(),
          ]}
        />
      )}
    </If>
  );
}
