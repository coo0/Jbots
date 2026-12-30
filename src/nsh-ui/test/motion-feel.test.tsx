import { signal } from "nsh";
import { expect, open, test } from "nsh/test";
import {
  MOTION_SPRING,
  createGroupEntrance,
  staggerDelay,
} from "../src/ui/motion";
import { rubberBand } from "../../../design-system/packages/nsh-ui/src/motion";
import { ARTWORK_PEAK, artworkPlace } from "../src/ui/artworkFlight";
import { flightTo } from "../src/ui/ImageLightbox";
import { notePaneToggle, trackEdge } from "../src/ui/paneTravel";
import { createBackend } from "./support";

const PHONE = { width: 390, height: 844, platform: "ios" as const, clock: {} };
const SHEET = "./fixtures/sheetDragApp.tsx";

/** One finger: down on the sheet, then a move per tick to each `y`, then up. */
function drag(ys: number[], pause = 0) {
  return [{
    id: 1,
    actions: [
      { type: "down" as const, target: "id:sheet", position: { x: 100, y: 40 } },
      ...ys.map(y => ({ type: "move" as const, position: { x: 100, y } })),
      ...(pause ? [{ type: "pause" as const, duration: pause }] : []),
      { type: "up" as const },
    ],
  }];
}

test("springs settle without overshoot and faster for what is closer to the finger", () => {
  for (const spring of Object.values(MOTION_SPRING)) {
    expect(spring.damping >= 2 * Math.sqrt(spring.stiffness) - 0.5).toBe(true);
  }
  expect(MOTION_SPRING.pointer.stiffness > MOTION_SPRING.control.stiffness).toBe(true);
  expect(MOTION_SPRING.control.stiffness > MOTION_SPRING.surface.stiffness).toBe(true);
});

test("a stagger rises in shrinking steps and never keeps a late row waiting", () => {
  const delays = Array.from({ length: 6 }, (_, index) => staggerDelay(index));
  expect(delays[0]).toBe(0);
  for (let index = 2; index < delays.length; index += 1) {
    const step = delays[index]! - delays[index - 1]!;
    expect(step > 0 && step <= delays[index - 1]! - delays[index - 2]!).toBe(true);
  }
  expect(staggerDelay(400)).toBe(80);
  expect(staggerDelay(-1)).toBe(0);
});

test("a group entrance stays out of synchronous headless runs", () => {
  expect(createGroupEntrance()(0)).toBe(null);
});

test("a rubber band follows at first, resists more with distance and never passes its limit", () => {
  expect(rubberBand(0, 400)).toBe(0);
  expect(rubberBand(-20, 400)).toBe(0);
  expect(rubberBand(20, 0)).toBe(0);
  const near = rubberBand(20, 400, 0.04);
  const far = rubberBand(40, 400, 0.04);
  expect(near > 0 && far > near && far - near < near).toBe(true);
  expect(rubberBand(100_000, 400, 0.04) < 0.04).toBe(true);
});

test("a picture flies centre to centre, is never enlarged and does not fly to a row out of view", () => {
  const layer = { x: 300, y: 40, width: 800, height: 600 };
  const row = artworkPlace({ x: 389, y: 268, width: 32, height: 32 }, layer, ARTWORK_PEAK);
  expect(row).toEqual({ x: 105, y: 244, scale: 32 / ARTWORK_PEAK });
  const detail = artworkPlace({ x: 377, y: 118, width: ARTWORK_PEAK, height: ARTWORK_PEAK }, layer, ARTWORK_PEAK);
  expect(detail).toEqual({ x: 99, y: 100, scale: 1 });
  expect(artworkPlace({ x: 389, y: 900, width: 32, height: 32 }, layer, ARTWORK_PEAK)).toBe(null);
  expect(artworkPlace({ x: 389, y: -40, width: 32, height: 32 }, layer, ARTWORK_PEAK)).toBe(null);
});

test("an expanded image starts exactly on its thumbnail", () => {
  const place = { x: 100, y: 50, width: 800, height: 400 };
  expect(flightTo(place, place, "contain")).toEqual({ dx: 0, dy: 0, scale: 1, cropX: 1, cropY: 1 });

  const contained = flightTo({ x: 0, y: 0, width: 80, height: 80 }, place, "contain");
  expect(contained.scale).toBe(0.1);
  expect([contained.dx, contained.dy]).toEqual([40 - 500, 40 - 250]);

  // A square cover thumbnail shows the middle half of a 2:1 image.
  const covered = flightTo({ x: 0, y: 0, width: 80, height: 80 }, place, "cover");
  expect(covered.scale).toBe(0.2);
  expect(covered.cropY).toBe(1);
  expect(covered.cropX).toBe(0.5);
  expect(place.width * covered.scale * covered.cropX).toBe(80);
});

test("a sheet dragged a short way and held returns, and one dragged far closes", async () => {
  const app = await open(SHEET, { ...PHONE, host: { handlers: createBackend().handlers } });
  await app.waitFor("text:open=true present=true");
  await app.clock!.runFor(600);

  await app.touch(drag([60, 80, 100], 200));
  await app.clock!.runFor(600);
  expect(app.shows("text:open=true present=true")).toBe(true);

  await app.touch(drag([100, 180, 260], 200));
  await app.clock!.runFor(600);
  expect(app.shows("text:open=false present=false")).toBe(true);

  await app.press("id:reopen");
  await app.clock!.runFor(600);
  expect(app.shows("text:open=true present=true")).toBe(true);
});

test("a quick flick closes a sheet that has hardly moved, and a guarded one comes back", async () => {
  const app = await open(SHEET, { ...PHONE, host: { handlers: createBackend().handlers } });
  await app.clock!.runFor(600);
  await app.press("id:guard");
  await app.touch(drag([55, 75, 95]));
  await app.clock!.runFor(600);
  expect(app.shows("text:open=true present=true")).toBe(true);

  const free = await open(SHEET, { ...PHONE, host: { handlers: createBackend().handlers } });
  await free.clock!.runFor(600);
  await free.touch(drag([55, 75, 95]));
  await free.clock!.runFor(600);
  expect(free.shows("text:open=false present=false")).toBe(true);
});

test("a sheet caught while it opens or closes ends where the last intent says", async () => {
  const app = await open(SHEET, { ...PHONE, host: { handlers: createBackend().handlers } });
  await app.clock!.runFor(600);
  await app.touch(drag([100, 180, 260]));
  await app.press("id:reopen");
  await app.clock!.runFor(800);
  expect(app.shows("text:open=true present=true")).toBe(true);
});

test("Reduce Motion drops the stagger and still opens and closes a sheet", async () => {
  const app = await open(SHEET, { ...PHONE, reducedMotion: true, host: { handlers: createBackend().handlers } });
  await app.clock!.runFor(200);
  await app.touch(drag([100, 180, 260], 200));
  await app.clock!.runFor(200);
  expect(app.shows("text:open=false present=false")).toBe(true);
});

test("a pane edge that moves because of a toggle is carried, one that is dragged is not", async () => {
  const edge = signal<number | null>(null);
  const moves: number[] = [];
  trackEdge(edge, px => moves.push(px));
  // The first layout is not a move.
  notePaneToggle();
  edge.set(400);
  expect(moves).toEqual([]);
  notePaneToggle();
  edge.set(310);
  expect(moves).toEqual([90]);
  await new Promise(resolve => setTimeout(resolve, 160));
  edge.set(300);
  expect(moves).toEqual([90]);
});
