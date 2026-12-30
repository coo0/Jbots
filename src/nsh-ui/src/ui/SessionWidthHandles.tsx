import { cleanup, computed, context, effect, keymap, lifecycle, signal, View, type AnimatedNode, type ViewRef } from "nsh";
import { currentWindow, isAvailable as desktopWindowsAvailable } from "nsh/desktop";
import { CONTENT_WIDTH_STEP, contentWidth, MIN_CONTENT_WIDTH, resetContentWidth, setContentWidth } from "../contentWidthStore";
import { tr } from "../i18n";
import { compactLayout, palette, radii, space } from "../theme";
import { motionReduced, MOTION_DURATION } from "./motion";
import { registerEscapeDismiss } from "./overlays";

// A split pane previews its own column. Only the committed preference is shared.
export const SessionColumnWidth = context<() => number>(contentWidth);

/** How far the conversation is from its place while its pane changes size (`createPaneTravel`). */
export const PaneBodyOffset = context<AnimatedNode | number>(0);

export function createSessionColumn(padX: () => number, bodyInsets?: () => { left: number; right: number }) {
  const pane = signal(0);
  const draft = signal<number | null>(null);
  const bodyWidth = () => pane() - (bodyInsets?.().left ?? 0) - (bodyInsets?.().right ?? 0);
  const max = computed(() => Math.max(0, Math.floor(bodyWidth() - 2 * padX())));
  const center = computed(() => (bodyInsets?.().left ?? 0) + bodyWidth() / 2);
  const width = computed(() => compactLayout() || !max() ? contentWidth() : Math.min(draft() ?? contentWidth(), max()));
  return { pane, draft, width, max, center };
}

type Side = "left" | "right";

export function SessionWidthHandles(props: {
  column: ReturnType<typeof createSessionColumn>;
  session: () => string | null;
  id: string;
}) {
  const { draft, width, max, center } = props.column;
  const visible = () => !compactLayout() && Boolean(props.session()) && max() > MIN_CONTENT_WIDTH;
  const clamp = (n: number) => Math.max(MIN_CONTENT_WIDTH, Math.min(max(), Math.round(n)));
  let drag: { side: Side; pointer: number; x: number; start: number; next: number } | null = null;
  let frame: number | undefined;

  function finish(commit = false) {
    const current = drag;
    if (!current) return;
    drag = null;
    if (frame !== undefined) cancelAnimationFrame(frame);
    frame = undefined;
    if (commit && current.next !== current.start) setContentWidth(current.next);
    draft.set(null);
  }

  // Discard an unfinished gesture if its session, geometry or saved setting changes.
  const win = desktopWindowsAvailable ? currentWindow() : null;
  const windowFocused = computed(() => win?.state()?.focused);
  const dragging = computed(() => draft() !== null);
  effect(() => {
    if (!dragging()) return;
    props.session();
    max();
    center();
    compactLayout();
    contentWidth();
    lifecycle();
    windowFocused();
    return () => finish();
  });
  effect(() => dragging() ? registerEscapeDismiss(() => finish()) : undefined);
  cleanup(() => finish());

  function handle(side: Side) {
    const direction = side === "left" ? -1 : 1;
    const focused = signal(false);
    let ref: ViewRef | null = null;
    const move = (steps: number) => {
      if (!drag) setContentWidth(clamp(width() + direction * CONTENT_WIDTH_STEP * steps));
    };
    effect(() => focused() ? keymap.bind({
      left: () => move(-1),
      right: () => move(1),
      "shift+left": () => move(-5),
      "shift+right": () => move(5),
      home: () => { if (!drag) setContentWidth(MIN_CONTENT_WIDTH); },
      end: () => { if (!drag) setContentWidth(max()); },
    }, { forFocus: true, repeat: true }) : undefined);
    return (
      <View
        ref={node => { ref = node; }}
        testID={`${props.id}-width-${side}`}
        role="adjustable"
        focusable
        accessibilityLabel={tr(side === "left" ? "chat.resizeLeft" : "chat.resizeRight")}
        accessibilityValue={{ min: MIN_CONTENT_WIDTH, max: max(), now: width() }}
        onFocus={() => focused.set(true)}
        onBlur={() => {
          focused.set(false);
          if (drag?.side === side) finish();
        }}
        onStartShouldSetResponder={() => !drag}
        onResponderGrant={event => {
          const start = width();
          drag = { side, pointer: event.identifier, x: event.pageX, start, next: start };
          draft.set(start);
          ref?.focus();
        }}
        onResponderMove={event => {
          if (!drag || drag.pointer !== event.identifier) return;
          drag.next = clamp(drag.start + 2 * direction * (event.pageX - drag.x));
          if (frame === undefined) {
            frame = requestAnimationFrame(() => {
              frame = undefined;
              if (drag) draft.set(drag.next);
            });
          }
        }}
        onResponderRelease={event => { if (drag?.pointer === event.identifier) finish(true); }}
        onResponderTerminate={() => finish()}
        onResponderTerminationRequest={() => false}
        onPress={event => {
          if (event.clickCount === 2) {
            finish();
            resetContentWidth();
          }
        }}
        hoverStyle={{ opacity: 1 }}
        focusVisibleStyle={{ opacity: 1 }}
        style={{
          position: "absolute", top: space.x5l, bottom: space.x5l,
          left: center() + (direction * width() - space.md) / 2,
          width: space.md, alignItems: "center", justifyContent: "center",
          cursor: "ew-resize", userSelect: "none", backgroundColor: "transparent",
          opacity: dragging() ? 1 : 0,
          transitionProperty: "opacity", transitionDuration: motionReduced() ? 0 : MOTION_DURATION.fast,
        }}
      >
        <View style={{
          height: "50%", width: "100%", alignItems: "center", justifyContent: "center",
          pointerEvents: "none",
        }}>
          <View style={{ position: "absolute", width: 1, height: "100%", backgroundColor: palette().border, opacity: 0.5 }} />
          <View style={{ width: space.hair, height: space.x3l, borderRadius: radii.pill,
            backgroundColor: focused() && draft() === null ? palette().accent : palette().textSecondary }} />
        </View>
      </View>
    );
  }

  return <If when={visible()}>{handle("left")}{handle("right")}</If>;
}
