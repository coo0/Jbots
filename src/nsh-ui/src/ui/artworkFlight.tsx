// One picture that a list row and the page it opens both show, flown between
// the two. NSH's own `sharedElement` does not pair with a view inside a
// virtual `<List>`, moves the frame without scaling what is in it, and is cut
// off by the list's clip. A copy above both ends has none of these limits.

import { cleanup, createAnimatedValue, effect, platform, signal, untracked, View, type JSX, type ViewRef } from "nsh";
import {
  isHeadlessMotionSync,
  measureViewRect,
  MOTION_DURATION,
  MOTION_SPRING,
  MOTION_SPRING_UNIT_PX,
  motionReduced,
  paintTransition,
  type MeasuredRect,
} from "./motion";

/** A press never waits longer than this for its row to be measured. */
const MEASURE_WAIT_MS = 32;
/** Frames the end is looked at again: a list may still restore its scroll offset. */
const SETTLE_FRAMES = 4;
/** Frames the other end has to appear: a virtual list mounts its rows after its first layout. */
const MOUNT_FRAMES = 12;

/**
 * On the web NSH plays about 100 ms of a running spring ahead of a heavy
 * commit, and shows nothing newer until that has played. A flight turned
 * around in that time would jump to its new path at the end of it, so the turn
 * waits. Native hosts have no such lead.
 */
const WEB_TURN_WAIT_MS = 120;

/** Size of the largest picture that flies. The copy is drawn at this size, so it is never enlarged. */
export const ARTWORK_PEAK = 44;

interface ArtworkEndEntry {
  view: ViewRef | null;
  render: (size: number) => JSX.Element;
}

/** Centre and scale of a flight for an end, in the layer's own points; null when the layer does not show the end. */
export function artworkPlace(
  end: MeasuredRect,
  layer: MeasuredRect,
  peak: number,
): { x: number; y: number; scale: number } | null {
  const x = end.x + end.width / 2 - layer.x;
  const y = end.y + end.height / 2 - layer.y;
  if (x < 0 || y < 0 || x > layer.width || y > layer.height) return null;
  return { x, y, scale: end.width / peak };
}

/**
 * The layer has to stay where it is while the two ends swap, so the owner is
 * the view around both, including any header that only one of them shows.
 */
export function createArtworkFlight() {
  const ends = new Map<string, ArtworkEndEntry>();
  const flying = signal<{ name: string; render: ArtworkEndEntry["render"] } | null>(null);
  // Positions are in spring units, not px: see `MOTION_SPRING`.
  const x = createAnimatedValue(0);
  const y = createAnimatedValue(0);
  const scale = createAnimatedValue(1);
  let layer: ViewRef | null = null;
  let run = 0;
  let leg = 0;

  const land = () => {
    leg += 1;
    flying.set(null);
  };
  cleanup(() => {
    run += 1;
    leg += 1;
  });

  const placeOf = async (view: ViewRef | null) => {
    const [end, bounds] = await Promise.all([measureViewRect(view), measureViewRect(layer)]);
    return end && bounds ? artworkPlace(end, bounds, ARTWORK_PEAK) : null;
  };

  // Springs replace the running ones, so a flight turned around keeps its speed.
  const flyTo = (to: { x: number; y: number; scale: number }) => {
    const current = ++leg;
    void Promise.all([
      x.spring(to.x / MOTION_SPRING_UNIT_PX, MOTION_SPRING.surface),
      y.spring(to.y / MOTION_SPRING_UNIT_PX, MOTION_SPRING.surface),
      scale.spring(to.scale, MOTION_SPRING.surface),
    ]).then(results => {
      if (current === leg && results.every(result => result.finished)) land();
    });
  };

  return {
    /** The other end is hidden while the copy is on its way to it. */
    isFlying: (name: string | undefined) => name !== undefined && flying()?.name === name,
    flying,
    transform: () => [
      { translateX: x.mul(MOTION_SPRING_UNIT_PX) },
      { translateY: y.mul(MOTION_SPRING_UNIT_PX) },
      { scale },
    ],
    /** Drops the flight, for when the view around both ends goes to something else. */
    cancel: () => {
      run += 1;
      land();
    },
    setLayer: (view: ViewRef | null) => { layer = view; },
    register: (name: string, entry: ArtworkEndEntry) => {
      ends.set(name, entry);
      return () => {
        if (ends.get(name) === entry) ends.delete(name);
      };
    },
    /** Runs `apply`, which swaps the two ends, and flies the picture `name` across. */
    change: async (name: string | undefined, apply: () => void): Promise<void> => {
      const token = ++run;
      const source = name === undefined ? undefined : ends.get(name);
      if (name === undefined || !source || motionReduced() || isHeadlessMotionSync()) {
        land();
        apply();
        return;
      }
      const turned = untracked(flying)?.name === name;
      if (!turned) {
        const from = await Promise.race([
          placeOf(source.view),
          new Promise<null>(resolve => setTimeout(() => resolve(null), MEASURE_WAIT_MS)),
        ]);
        if (token !== run) return;
        if (!from) {
          land();
          apply();
          return;
        }
        x.set(from.x / MOTION_SPRING_UNIT_PX);
        y.set(from.y / MOTION_SPRING_UNIT_PX);
        scale.set(from.scale);
        leg += 1;
        flying.set({ name, render: source.render });
      }
      apply();
      if (turned && platform.os === "web") {
        await new Promise<void>(resolve => setTimeout(resolve, WEB_TURN_WAIT_MS));
        if (token !== run) return;
      }
      let last: { x: number; y: number } | null = null;
      let looks = 0;
      for (let frame = 0; frame < MOUNT_FRAMES && looks < SETTLE_FRAMES; frame += 1) {
        await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
        const end = ends.get(name);
        const to = end && end !== source ? await placeOf(end.view) : null;
        if (token !== run) return;
        if (!to) continue;
        looks += 1;
        if (!last || Math.hypot(to.x - last.x, to.y - last.y) > 0.5) flyTo(to);
        last = to;
      }
      if (!last) land();
    },
  };
}

export type ArtworkFlight = ReturnType<typeof createArtworkFlight>;

/** One end of a flight. Without a `name` it is only the picture, as when both ends are on screen at once. */
export function ArtworkEnd(props: {
  flight: ArtworkFlight;
  name: string | undefined;
  size: number;
  children: (size: number) => JSX.Element;
}) {
  const entry: ArtworkEndEntry = { view: null, render: size => props.children(size) };
  // A virtual list gives a row that scrolled away to another item.
  effect(() => {
    const name = props.name;
    if (name !== undefined) cleanup(props.flight.register(name, entry));
  });
  return (
    <View
      ref={node => { entry.view = node; }}
      style={{ flexShrink: 0, opacity: props.flight.isFlying(props.name) ? 0 : 1 }}
    >
      {props.children(props.size)}
    </View>
  );
}

/** What belongs to one end only, such as an edit badge: it comes in once the picture has landed. */
export function artworkExtraStyle(flight: ArtworkFlight, name: string | undefined) {
  return { opacity: flight.isFlying(name) ? 0 : 1, ...paintTransition(MOTION_DURATION.fast) };
}

/** Put it last in the owner of the flight, over both ends. */
export function ArtworkFlightLayer(props: { flight: ArtworkFlight }) {
  const flight = props.flight;
  return (
    <View
      ref={node => flight.setLayer(node)}
      accessibilityElementsHidden
      style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, pointerEvents: "none" }}
    >
      <If when={flight.flying()}>
        {current => (
          <View
            testID="artwork-flight"
            style={{
              position: "absolute",
              left: -ARTWORK_PEAK / 2,
              top: -ARTWORK_PEAK / 2,
              width: ARTWORK_PEAK,
              height: ARTWORK_PEAK,
              transform: flight.transform(),
            }}
          >
            {current().render(ARTWORK_PEAK)}
          </View>
        )}
      </If>
    </View>
  );
}
