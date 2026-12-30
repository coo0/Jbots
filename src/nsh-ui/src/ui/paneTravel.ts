// What a pane shows travels from where it was when a split, the sidebar or the
// inspector opens or closes. The layout settles in one commit, so a transcript
// is never wrapped anew on every frame; a transform then carries it across.

import { Animated, computed, createAnimatedValue, effect, signal, untracked, type AnimatedNode, type Bounds } from "nsh";
import { isHeadlessMotionSync, MOTION_SPRING, MOTION_SPRING_UNIT_PX, motionReduced } from "./motion";

/** A layout that moves later than this after the toggle was moved by something else. */
const TOGGLE_WINDOW_MS = 120;

/** Left edge of the scene in the window. The shell keeps it current. */
export const sceneLeft = signal(0);

let toggledAt = Number.NEGATIVE_INFINITY;

/** A split, the sidebar or the inspector was opened, closed or moved, not dragged or resized. */
export function notePaneToggle(): void {
  toggledAt = Date.now();
}

export function paneToggled(): boolean {
  return Date.now() - toggledAt <= TOGGLE_WINDOW_MS;
}

export interface Glide {
  /** Horizontal offset, in points. */
  offset: AnimatedNode;
  /** Shows the content `px` away from its place and springs it there. Adds to a glide under way. */
  from(px: number): void;
}

export function createGlide(spring: { stiffness: number; damping: number; mass: number } = MOTION_SPRING.reveal): Glide {
  const value = createAnimatedValue(0);
  return {
    offset: value.mul(MOTION_SPRING_UNIT_PX),
    from: px => {
      if (Math.abs(px) < 1 || isHeadlessMotionSync() || motionReduced()) return;
      value.setOffset(px / MOTION_SPRING_UNIT_PX);
      value.flattenOffset();
      void value.spring(0, spring);
    },
  };
}

/** Calls `moved` with how far `edge` was from its new place, for a toggle but not for a drag. */
export function trackEdge(edge: () => number | null, moved: (px: number) => void): void {
  let last: number | null = null;
  effect(() => {
    const next = edge();
    const previous = last;
    last = next;
    if (next === null || previous === null || next === previous || !paneToggled()) return;
    untracked(() => moved(previous - next));
  });
}

export interface PaneTravel {
  /** The whole pane, for one that slides in or changes places with its neighbour. */
  pane: Glide;
  /** The conversation. */
  body: Glide;
  /** The composer: also moved by what covers a side of the pane. */
  controls: AnimatedNode;
  frame: () => Bounds | null;
  setFrame: (bounds: Bounds) => void;
  /** Left edge of the text column in the window; null before the first layout. */
  columnLeft: () => number | null;
}

/** Text column geometry and the insets covering the composer, in points. */
export function createPaneTravel(column: { width: () => number; center: () => number }, inset: () => { left: number; right: number }): PaneTravel {
  const frame = signal<Bounds | null>(null);
  const pane = createGlide();
  const body = createGlide();
  const covered = createGlide();
  // The start of the lines is what the eye holds on to, not the middle of the pane.
  const columnLeft = computed(() => {
    const bounds = frame();
    return bounds && bounds.size.width > 0
      ? sceneLeft() + bounds.origin.x + column.center() - column.width() / 2
      : null;
  });
  trackEdge(columnLeft, body.from);
  // The composer shares the body glide but not the transcript's toolbar gutter.
  trackEdge(() => {
    const bounds = frame();
    if (!bounds || bounds.size.width <= 0) return null;
    const { left, right } = inset();
    return (bounds.size.width + left - right) / 2 - column.center();
  }, covered.from);
  return { pane, body, controls: Animated.add(body.offset, covered.offset), frame, setFrame: frame.set, columnLeft };
}
