import { cleanup, computed, effect, lifecycle, PanResponder, signal, Text, View, type PanHandler, type ViewRef } from "nsh";
import { Collapsible } from "nsh/base";
import { computerActionLabel } from "../computerUsePresentation";
import { observeComputerUse, type ControlStatus, type PreviewFrame } from "../computerUsePreview";
import { tr } from "../i18n";
import { compactLayout, elevationShadow, layout, palette, radii, space, textStyle } from "../theme";
import { closeImageLightbox, lightboxImage, LiveImage, openImageLightboxFromRef } from "./ImageLightbox";
import { Icon } from "./icons";
import { createPopupFade, isHeadlessMotionSync, MOTION_DURATION, MOTION_SPRING, tactileActiveStyle } from "./motion";
import { createGlide } from "./paneTravel";
import { usePopupOpen } from "./popupPresence";
import { focusRingStyle, IconButton, InlineBanner, resolveTooltip } from "./primitives";

/** Image uses contain, so the pointer must account for both letterboxing
 * and the target's own (possibly negative) desktop origin. */
export function previewPointer(frame: PreviewFrame, point: ControlStatus["pointer"], width: number, height: number) {
  if (!point || !(frame.span_width > 0 && frame.span_height > 0 && width > 0 && height > 0)) return null;
  const x = (point.x - frame.origin_x) / frame.span_width;
  const y = (point.y - frame.origin_y) / frame.span_height;
  if (!(x >= 0 && x < 1 && y >= 0 && y < 1)) return null;
  const scale = Math.min(width / frame.width, height / frame.height);
  return { left: width / 2 + (x - 0.5) * frame.width * scale, top: height / 2 + (y - 0.5) * frame.height * scale };
}

export function ComputerUsePreview(props: {
  session: () => string;
  device: () => string;
  insets: () => { left: number; right: number };
  action: () => string;
  application: () => string;
}) {
  const { status, frame, held, expanded, toggle, stop, stopping, notice, retry } = observeComputerUse(props.session, props.device);
  const bounds = signal({ width: 0, height: 0 });
  const turnOpen = usePopupOpen();
  const live = computed(() => turnOpen() && (!!status() || !!notice()));
  const fade = createPopupFade(live, MOTION_DURATION.popover, MOTION_DURATION.popover);
  // The panel leaves with what it last showed. Another session, or the app going
  // to the background, takes it off at once.
  const owner = () => props.device() + "/" + props.session();
  interface Shown {
    owner: string; status: ControlStatus | null; frame: PreviewFrame | null;
    notice: string; stopping: boolean; application: string; action: string;
  }
  const shown = computed<Shown | null>((previous: Shown | null | undefined) => {
    if (live()) {
      return { owner: owner(), status: status(), frame: frame(), notice: notice(), stopping: stopping(),
        application: props.application(), action: props.action() };
    }
    return previous && fade.present() && previous.owner === owner() && lifecycle() !== "background" ? previous : null;
  });
  // Closing the preview clears the frame; the one on screen folds away with it.
  const picture = computed<PreviewFrame | null>((previous: PreviewFrame | null | undefined) =>
    expanded() ? shown()?.frame ?? null : previous ?? null);
  const headerHeight = signal(0);
  const panel = signal({ width: 0, height: 0 });
  const width = () => Math.min(bounds().width, layout.inspectorMinWidth, Math.max(layout.navDrawerWidth, bounds().width / 3));
  const narrow = () => compactLayout() || width() < layout.navDefaultWidth;
  const offset = signal<{ x: number; y: number } | null>(null);
  const clamp = (x: number, y: number) => ({
    x: Math.max(0, Math.min(x, bounds().width - panel().width)),
    y: Math.max(0, Math.min(y, bounds().height - panel().height)),
  });
  // Leave room for the first tool row and the most recent messages below.
  const position = computed(() => clamp(offset()?.x ?? 0, offset()?.y ?? Math.round(bounds().height / 4)));
  let origin = { x: 0, y: 0 };
  const move: PanHandler = (_, gesture) => offset.set(clamp(origin.x + gesture.dx, origin.y + gesture.dy));
  const drag = PanResponder.create({
    onMoveShouldSetPanResponder: (_, gesture) =>
      gesture.numberActiveTouches === 1 && Math.hypot(gesture.dx, gesture.dy) > space.xs,
    onPanResponderGrant: () => { origin = position(); },
    onPanResponderMove: move,
    onPanResponderRelease: move,
    onPanResponderTerminate: () => offset.set(origin),
  });

  const size = signal({ width: 0, height: 0 });
  const failed = signal(false);
  // Only send a replacement to the lightbox after the thumbnail decoded.
  const loaded = signal("");
  effect(() => {
    if (!frame()) loaded.set("");
    failed.set(false);
  });
  const src = computed(() => {
    const current = picture();
    if (!current) return "";
    return failed() ? loaded() : `data:${current.mime_type};base64,${current.image_base64}`;
  });
  type Point = ReturnType<typeof previewPointer>;
  const point = computed<Point>((previous: Point | undefined) => {
    const current = frame();
    if (!current || held() || failed()) return null;
    // The old picture is still up while the new one decodes, and so is its pointer.
    if (loaded() && loaded() !== src()) return previous ?? null;
    return previewPointer(current, status()?.pointer, size().width, size().height);
  });
  const pointerX = createGlide(MOTION_SPRING.pointer);
  const pointerY = createGlide(MOTION_SPRING.pointer);
  let pointed: { at: NonNullable<Point>; size: { width: number; height: number } } | null = null;
  effect(() => {
    const at = point();
    const box = size();
    // A click moves the pointer; a preview that changes size only re-lays it out.
    if (at && pointed && pointed.size === box) {
      pointerX.from(pointed.at.left - at.left);
      pointerY.from(pointed.at.top - at.top);
    }
    pointed = at ? { at, size: box } : null;
  });
  let thumb: ViewRef | null = null;
  let mounted = true;
  const lightboxSource = () => mounted && src() ? loaded() || src() : "";
  const enlarge = () => void openImageLightboxFromRef({ src: lightboxSource, title: title(), sourceFit: "contain" }, thumb);
  const dismiss = () => {
    if (lightboxImage()?.src === lightboxSource) closeImageLightbox();
  };
  cleanup(() => { mounted = false; dismiss(); });
  effect(() => { if (!src()) dismiss(); });
  const title = () => shown()?.status?.sharing?.target_label || shown()?.application || tr("computerUse.control");
  const mode = () => {
    switch (shown()?.status?.mode) {
      case "observe": return tr("computerUse.observeOnly");
      case "foreground": return tr("computerUse.foreground");
      case "background": return tr("computerUse.background");
      default: return "";
    }
  };
  const subtitle = () => [(held() || failed()) && src() ? tr("computerUse.lastFrame") : mode(),
    computerActionLabel(shown()?.status?.action || shown()?.action || "")].filter(Boolean).join(" · ");
  const oneLine = { numberOfLines: 1, textOverflow: "ellipsis" as const };

  const preview = () => (
    <View style={{ height: Math.max(0, Math.min(width() * 9 / 16, bounds().height - headerHeight())),
      justifyContent: "center", backgroundColor: palette().surfaceTertiary, overflow: "hidden" }}>
      <If when={!!src()} else={
        <Text style={{ ...textStyle("caption"), textAlign: "center", paddingHorizontal: space.md }}>
          {tr(failed() ? "computerUse.frameError" : "computerUse.noFrame")}
        </Text>
      }>
        <View ref={el => { thumb = el; }} role="button" accessibilityLabel="computer-use-preview"
          onPress={enlarge} onLayout={event => size.set(event.bounds.size)}
          style={{ flex: 1, minHeight: 0, position: "relative", cursor: "zoom-in" }}
          activeStyle={tactileActiveStyle(0.99)} focusVisibleStyle={focusRingStyle()}>
          <LiveImage testID="computer-use-frame" src={src()}
            onLoad={() => loaded.set(src())} onError={() => failed.set(true)}
            style={{ width: "100%", height: "100%", objectFit: "contain" }} />
          <If when={point()}>{p =>
            <View testID="computer-use-pointer" style={{ position: "absolute", pointerEvents: "none",
              left: p().left - space.chip, top: p().top - space.chip, width: space.md, height: space.md,
              transform: [{ translateX: pointerX.offset }, { translateY: pointerY.offset }],
              borderRadius: radii.pill, borderWidth: 2, borderColor: palette().canvas, backgroundColor: palette().accent }} />
          }</If>
        </View>
      </If>
    </View>
  );

  return <If when={!!shown()}>
    <View testID="computer-use-overlay" onLayout={event => bounds.set(event.bounds.size)}
      style={{ position: "absolute", ...props.insets(), top: space.md, bottom: space.md,
        opacity: fade.opacity, pointerEvents: live() ? "box-none" : "none" }}>
      <View testID="computer-use-panel" onLayout={event => panel.set(event.bounds.size)}
        style={{ position: "absolute", left: position().x, top: position().y, width: width(), maxWidth: "100%", maxHeight: "100%",
          backgroundColor: palette().panelRaised, boxShadow: elevationShadow(2),
          borderRadius: radii.lg, borderCurve: "continuous", borderWidth: layout.chromeBorderWidth,
          borderColor: palette().borderSubtle, overflow: "hidden" }}>
        <If when={!!shown()?.status}>
          <Collapsible open={expanded() && !shown()?.notice && !shown()?.stopping}
            reveal={!isHeadlessMotionSync()} revealSpring={MOTION_SPRING.reveal} content={preview()}>
            <View onLayout={event => headerHeight.set(event.bounds.size.height)}
              style={{ flexDirection: "row", alignItems: "center", flexShrink: 0, gap: space.xs, padding: space.sm }}>
              <View {...drag.panHandlers} testID="computer-use-drag-handle" tooltip={resolveTooltip(title())}
                style={{ flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: space.sm,
                  alignSelf: "stretch", cursor: "grab", userSelect: "none" }}>
                <Icon name="monitor" size={space.lg} color={palette().textSecondary} />
                <View style={{ flex: 1, minWidth: 0, gap: space.hair }}>
                  <Text style={{ ...textStyle("label"), ...oneLine }}>{title()}</Text>
                  <Text style={{ ...textStyle("caption"), ...oneLine }}>{subtitle()}</Text>
                </View>
              </View>
              <IconButton icon={expanded() ? "chevron-up" : "chevron-down"} size="xs"
                boxSize={compactLayout() ? layout.touchTarget : space.xxl} expanded={expanded()}
                accessibilityLabel="computer-use-toggle" tooltip={tr(expanded() ? "common.hide" : "common.show")} onPress={toggle} />
              <If when={expanded() && !narrow()}>
                <IconButton icon="maximize" size="xs" boxSize={space.xxl} disabled={!src()}
                  tooltip={tr("files.openImageFullscreen")} accessibilityLabel={tr("files.openImageFullscreen")} onPress={enlarge} />
              </If>
              <If when={shown()?.status?.capabilities?.includes("stop-control")}>
                <IconButton testID="computer-use-stop" icon="stop" shape="circle" tone="danger" variant="fill"
                  iconColor={palette().danger} style={{ borderColor: palette().dangerBorder }}
                  boxSize={compactLayout() ? layout.touchTarget : layout.phoneActionHeight}
                  accessibilityLabel={tr("computerUse.stop")} tooltip={tr("computerUse.stop")}
                  loading={!!shown()?.stopping} disabled={!!shown()?.stopping} onPress={() => void stop()} />
              </If>
            </View>
          </Collapsible>
        </If>
        <If when={!!shown()?.notice}>
          <InlineBanner tone="warning" title={tr("computerUse.frameError")} message={shown()?.notice ?? ""}
            actionLabel={tr("common.retry")} onAction={retry} />
        </If>
      </View>
    </View>
  </If>;
}
