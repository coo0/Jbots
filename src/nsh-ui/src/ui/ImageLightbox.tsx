// Frameless full-viewport image preview lightbox + shared ImageViewerStage /
// ImageViewerToolbar reused by both the session image lightbox and FilesScene
// image preview. The file viewer keeps its zoom and rotation when expanded,
// and exports the original workspace bytes through the controller shell.

import { Animated, Canvas, Clipboard, Image, PanResponder, Scroll, Text, View, cleanup, computed, createAnimatedValue, effect, signal, untracked, windowSize, type AnimatedNode, type ImageProps, type ViewRef, type ViewStyle } from "nsh";
import { Dialog } from "nsh/base";
import { isAvailable as desktopMenusAvailable, Menu } from "nsh/desktop";
import { localBinaryFileExport } from "../bridge";
import { formatBytes, formatCount } from "../format";
import { localizeHostError, tr } from "../i18n";
import { errorMessageOf } from "../shared/errorUtils";
import { elevationShadow, palette, radii, space, textLineHeight, textSize, textStyle, uiFontWeight } from "../theme";
import { Icon } from "./icons";
import {
  MOTION_DURATION,
  MOTION_LINEAR,
  MOTION_SPRING,
  MOTION_SPRING_UNIT_PX,
  REDUCED_MOTION_FADE_MS,
  createReleaseVelocity,
  isHeadlessMotionSync,
  measureViewRect,
  motionDuration,
  motionReduced,
  pressTransition,
  tactileActiveStyle,
  type MeasuredRect,
  desktopWheelLineHeight,
} from "./motion";
import { pushToast, ToastHost, registerEscapeDismiss } from "./overlays";
import { IconButton, TooltipBubble, focusRingStyle } from "./primitives";
import { Toolbar, ToolbarSeparator } from "./Toolbar";

export interface LightboxImage {
  src: string | (() => string);
  title?: string;
  fileName?: string;
  view?: ImageViewState;
  /** Where the thumbnail is in the window when the viewer opens: the image flies from there. */
  sourceRect?: MeasuredRect | null;
  /** The thumbnail, measured again on closing: the page behind may have changed. */
  sourceRef?: ViewRef | null;
  /** How the thumbnail shows the image in its bounds (`"cover"` by default). */
  sourceFit?: "cover" | "contain";
  onClose?: () => void;
}

export type ImageZoomState = "fit" | number;
type ImageRotation = 0 | 90 | 180 | 270;

export function createImageViewState() {
  return { zoom: signal<ImageZoomState>("fit"), rotation: signal<ImageRotation>(0) };
}

type ImageViewState = ReturnType<typeof createImageViewState>;

const ZOOM_STEP = 0.25;
const ZOOM_MIN = 0.25;
const ZOOM_MAX = 5.0;

export const lightboxImage = signal<LightboxImage | null>(null);

export function openImageLightbox(image: LightboxImage): void {
  const initial = (typeof image.src === "function" ? image.src() : image.src).trim();
  if (!initial) return;
  lightboxImage.set({
    ...image,
    src: typeof image.src === "function" ? image.src : initial,
    title: image.title?.trim() || undefined,
  });
}

/** Measures `sourceRef` (when mounted) so the image flies out of its thumbnail, and back into it. */
export async function openImageLightboxFromRef(
  image: Omit<LightboxImage, "sourceRect" | "sourceRef">,
  sourceRef?: ViewRef | null,
): Promise<void> {
  const sourceRect = motionReduced() ? null : await measureViewRect(sourceRef);
  openImageLightbox({ ...image, sourceRect, sourceRef });
}

export function closeImageLightbox(): void {
  const image = lightboxImage();
  lightboxImage.set(null);
  image?.onClose?.();
}

/** Computes the fit scale (<= 1 for small images, proportional shrink for large ones). */
export function computeImageFitScale(
  natural: { width: number; height: number } | null,
  stage: { width: number; height: number } | null,
): number {
  if (!natural || natural.width <= 0 || natural.height <= 0) return 1;
  if (!stage || stage.width <= 0 || stage.height <= 0) return 1;
  return Math.min(1, stage.width / natural.width, stage.height / natural.height);
}

/** Steps zoom cleanly by 25% increments (`25%`, `50%`, `75%`, `100%`, `125%`, ...). */
export function stepImageZoom(current: ImageZoomState, direction: 1 | -1, fitScale: number): number {
  const base = current === "fit" ? fitScale : current;
  const raw =
    direction > 0
      ? (Math.floor(base / ZOOM_STEP + 1e-6) + 1) * ZOOM_STEP
      : (Math.ceil(base / ZOOM_STEP - 1e-6) - 1) * ZOOM_STEP;
  const clamped = Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, raw));
  return Math.round(clamped * 100) / 100;
}

interface ImageViewerToolbarProps {
  zoom: () => ImageZoomState;
  effectiveScale: () => number;
  src: () => string;
  onZoomChange: (next: ImageZoomState) => void;
  showClose?: boolean;
  onClose?: () => void;
  onRotate: () => void;
  fileName?: string;
  exportTitle?: string;
  canExport: boolean;
  onExpand?: () => void;
  captureExpandButton: (node: ViewRef) => void;
}

function imageExportName(value: string): string {
  const cleaned = value.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_").trim().replace(/[. ]+$/, "");
  if (!cleaned) return "image";
  return /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/i.test(cleaned) ? `_${cleaned}` : cleaned;
}

function resolveImageExportFileName(fileName: string | undefined, title: string | undefined, mimeType: string): string {
  const base = imageExportName(fileName || title || "image");
  if (/\.[a-z\d]{2,5}$/i.test(base)) return base;
  const rawExt = mimeType.split("/")[1]?.split("+")[0]?.toLowerCase() || "png";
  const ext = rawExt === "jpeg" ? "jpg" : rawExt.replace(/[^a-z\d]/g, "") || "png";
  return `${base}.${ext}`;
}

function hasExportableImageDataUrl(src: string): boolean {
  const separator = src.indexOf(",");
  return separator > 0 && separator < src.length - 1 && /^data:(image\/[a-z\d.+-]+);base64$/i.test(src.slice(0, separator));
}

function ImageViewerToolbar(props: ImageViewerToolbarProps) {
  const copied = signal(false);
  const exporting = signal(false);
  const fileExport = localBinaryFileExport();
  const share = fileExport?.kind === "share";
  const exportLabel = () => tr(share ? "files.shareImage" : "files.downloadImage");
  let copiedTimer: ReturnType<typeof setTimeout> | null = null;
  cleanup(() => {
    if (copiedTimer) {
      clearTimeout(copiedTimer);
      copiedTimer = null;
    }
  });

  const copyImage = async () => {
    const src = props.src();
    if (!src) return;
    try {
      await Clipboard.writeImage(src);
      copied.set(true);
      if (copiedTimer) clearTimeout(copiedTimer);
      copiedTimer = setTimeout(() => {
        copiedTimer = null;
        copied.set(false);
      }, 1500);
      pushToast(tr("sessions.imageCopied"), "success");
    } catch {
      pushToast(tr("sessions.imageCopyFailed"), "error");
    }
  };

  async function exportImage() {
    if (!fileExport || !props.canExport || exporting()) return;
    const src = props.src();
    const separator = src.indexOf(",");
    const header = /^data:(image\/[a-z\d.+-]+);base64$/i.exec(src.slice(0, separator));
    if (!header || separator === src.length - 1) return;
    exporting.set(true);
    try {
      const outcome = await fileExport.run({
        title: exportLabel(),
        fileName: resolveImageExportFileName(props.fileName, props.exportTitle, header[1]),
        mimeType: header[1],
        base64: src.slice(separator + 1),
      });
      if (outcome === "started") pushToast(tr("files.imageDownloadStarted"), "info");
    } catch (error) {
      pushToast(errorMessageOf(error).includes("IMAGE_SHARE_TOO_LARGE")
        ? tr("files.imageShareTooLarge") : localizeHostError(error), "error");
    } finally {
      exporting.set(false);
    }
  }

  const pct = () => `${Math.max(1, Math.round(props.effectiveScale() * 100))}%`;
  const atMin = () => props.effectiveScale() <= ZOOM_MIN + 1e-4;
  const atMax = () => props.effectiveScale() >= ZOOM_MAX - 1e-4;

  return (
    <View
      accessibilityLabel="image-viewer-toolbar"
      onPress={() => undefined}
      style={[{
        flexDirection: "row",
        alignItems: "center",
        flexShrink: 0,
        gap: 2,
      }, props.fileName ? undefined : {
        paddingHorizontal: 6,
        paddingVertical: 4,
        borderRadius: radii.md, borderCurve: "continuous",
        borderWidth: 1,
        borderColor: palette().border,
        backgroundColor: palette().glassOverlayBg,
        backdropFilter: "blur(16px) saturate(1.2)",
        boxShadow: `${elevationShadow(2)}, ${palette().innerHighlight}`,
      }]}
    >
      <IconButton
        icon="minus"
        size="xs"
        iconSize={13}
        disabled={atMin()}
        tooltip={tr("files.zoomOut")}
        accessibilityLabel="image-zoom-out"
        onPress={() => props.onZoomChange(stepImageZoom(props.zoom(), -1, props.effectiveScale()))}
      />
      <View
        role="button"
        accessibilityLabel="image-zoom-percent"
        tooltip={<TooltipBubble text={tr("files.zoomFit")} />}
        onPress={() => props.onZoomChange("fit")}
        style={{
          minWidth: 46,
          minHeight: 24,
          paddingHorizontal: space.xs,
          borderRadius: radii.sm, borderCurve: "continuous",
          alignItems: "center",
          justifyContent: "center",
          cursor: "pointer",
          userSelect: "none",
          ...pressTransition(MOTION_DURATION.fast),
        }}
        hoverStyle={{ backgroundColor: palette().panelHover }}
        activeStyle={tactileActiveStyle(0.96)}
        focusVisibleStyle={focusRingStyle()}
      >
        <Text
          style={{
            ...textStyle("caption", { color: palette().text, tabular: true }),
            fontWeight: uiFontWeight("500"),
          }}
        >
          {pct()}
        </Text>
      </View>
      <IconButton
        icon="plus"
        size="xs"
        iconSize={13}
        disabled={atMax()}
        tooltip={tr("files.zoomIn")}
        accessibilityLabel="image-zoom-in"
        onPress={() => props.onZoomChange(stepImageZoom(props.zoom(), 1, props.effectiveScale()))}
      />

      <ToolbarSeparator />

      <View
        role="button"
        accessibilityLabel={props.zoom() === "fit" ? "image-zoom-actual" : "image-zoom-fit"}
        onPress={() => props.onZoomChange(props.zoom() === "fit" ? 1 : "fit")}
        style={{
          minHeight: 24,
          paddingHorizontal: space.sm,
          borderRadius: radii.sm, borderCurve: "continuous",
          alignItems: "center",
          justifyContent: "center",
          cursor: "pointer",
          userSelect: "none",
          ...pressTransition(MOTION_DURATION.fast),
        }}
        hoverStyle={{ backgroundColor: palette().panelHover }}
        activeStyle={tactileActiveStyle(0.96)}
        focusVisibleStyle={focusRingStyle()}
      >
        <Text
          style={{
            ...textStyle("caption", { color: palette().textSecondary, tabular: true }),
            fontWeight: uiFontWeight("500"),
          }}
        >
          {props.zoom() === "fit" ? "1:1" : tr("files.zoomFit")}
        </Text>
      </View>

      <ToolbarSeparator />

      <IconButton icon="rotate-cw" size="xs" tooltip={tr("files.rotateImage")}
        accessibilityLabel="image-rotate-clockwise" disabled={!props.canExport} onPress={props.onRotate} />
      <IconButton
        icon={copied() ? "check" : "copy"}
        size="xs"
        iconSize={13}
        accessibilityLabel="image-lightbox-copy"
        tooltip={tr("sessions.copyImage")}
        onPress={() => void copyImage()}
      />

      <If when={Boolean(fileExport && (props.fileName || hasExportableImageDataUrl(props.src())))}>
        <IconButton icon={share ? "upload" : "download"} size="xs" tooltip={exportLabel()}
          accessibilityLabel={share ? "image-share" : "image-download"} disabled={!props.canExport || exporting()}
          onPress={() => void exportImage()} />
      </If>
      <If when={Boolean(props.onExpand)}>
        <IconButton icon="maximize" size="xs" tooltip={tr("files.openImageFullscreen")}
          accessibilityLabel="image-fullscreen" disabled={!props.canExport}
          buttonRef={props.captureExpandButton} onPress={() => props.onExpand?.()} />
      </If>
      <If when={Boolean(props.showClose && props.onClose)}>
        <ToolbarSeparator />
        <IconButton
          icon={props.fileName ? "minimize" : "close"}
          size="xs"
          iconSize={13}
          accessibilityLabel="image-lightbox-close"
          tooltip={tr(props.fileName ? "files.exitImageFullscreen" : "common.close")}
          onPress={() => props.onClose?.()}
        />
      </If>
    </View>
  );
}

/** Replacing an Image's src clears its native contents before decoding.
 * Keep at most the displayed frame and its replacement, including in the
 * lightbox. An empty source revokes both immediately. */
export function LiveImage(props: Pick<ImageProps, "style" | "onLoad" | "onError" | "testID" | "accessibilityLabel"> & { src: string }) {
  let sequence = 0;
  const next = computed(() => ({ id: ++sequence, src: props.src }));
  const shown = signal<{ id: number; src: string } | null>(null);
  effect(() => { if (!props.src) shown.set(null); });
  const frames = computed(() => {
    const image = next();
    const previous = shown();
    if (!image.src) return [];
    if (!previous) return [image];
    return image.src === previous.src ? [previous] : [previous, image];
  });
  return <Each of={frames()} key={image => image.id}>{image => {
    const pending = () => !!shown() && shown()?.id !== image().id;
    return <Image src={image().src} fadeDuration={0}
      testID={pending() ? undefined : props.testID}
      accessibilityLabel={pending() ? undefined : props.accessibilityLabel}
      accessibilityElementsHidden={pending()}
      style={[props.style, pending() ? { position: "absolute", opacity: 0, pointerEvents: "none" } : undefined]}
      onLoad={event => {
        if (image().id !== next().id) return;
        shown.set(image());
        props.onLoad?.(event);
      }}
      onError={event => { if (image().id === next().id) props.onError?.(event); }} />;
  }}</Each>;
}

export interface ImageViewerSurfaceProps {
  src: () => string;
  live?: boolean;
  imageAccessibilityLabel?: () => string;
  view: ImageViewState;
  fileName?: string;
  exportTitle?: string;
  showClose?: boolean;
  onClose?: () => void;
  onBackdropPress?: () => void;
  onError?: (message: string) => void;
  padding?: number;
  /** The expanded viewer's motion. The controls fade while the image itself travels. */
  motion?: LightboxMotion;
}

/** Files docks the controls above the image. Session previews use the floating toolbar. */
export function ImageViewerSurface(props: ImageViewerSurfaceProps) {
  const ViewerImage = props.live ? LiveImage : Image;
  const naturalSize = signal<{ width: number; height: number } | null>(null);
  const stageSize = signal<{ width: number; height: number } | null>(null);
  const loadFailed = signal(false);
  let expandButton: ViewRef | null = null;
  let imageBox: ViewRef | null = null;
  let mounted = true;
  cleanup(() => { mounted = false; });

  effect(() => {
    if (!props.src() || !props.live) naturalSize.set(null);
    loadFailed.set(false);
  });

  const isSideways = () => props.view.rotation() === 90 || props.view.rotation() === 270;
  const imageBounds = (size: { width: number; height: number } | null) =>
    size && isSideways() ? { width: size.height, height: size.width } : size;
  const fitScale = computed(() => computeImageFitScale(imageBounds(naturalSize()), stageSize()));
  const effectiveScale = computed(() => {
    const z = props.view.zoom();
    return z === "fit" ? fitScale() : z;
  });
  const displayDimensions = computed<{ width: number; height: number } | null>(() => {
    const nat = naturalSize();
    if (!nat || nat.width <= 0 || nat.height <= 0) return null;
    const scale = effectiveScale();
    return {
      width: Math.max(1, Math.round(nat.width * scale)),
      height: Math.max(1, Math.round(nat.height * scale)),
    };
  });
  const displayBounds = computed(() => imageBounds(displayDimensions()));
  // The image has its final place once both its own size and the stage's are known.
  effect(() => {
    const motion = props.motion;
    if (!motion || !stageSize() || !displayBounds()) return;
    untracked(() => void measureViewRect(imageBox).then(rect => { if (mounted && rect) motion.placed(rect); }));
  });
  const fileSize = computed(() => {
    const source = props.src();
    const comma = source.indexOf(",");
    if (!source.startsWith("data:image/") || comma < 0) return 0;
    const padding = source.endsWith("==") ? 2 : source.endsWith("=") ? 1 : 0;
    return Math.floor((source.length - comma - 1) * 3 / 4) - padding;
  });

  const copyViaContextMenu = async () => {
    const src = props.src();
    if (!src) return;
    try {
      await Clipboard.writeImage(src);
      pushToast(tr("sessions.imageCopied"), "success");
    } catch {
      pushToast(tr("sessions.imageCopyFailed"), "error");
    }
  };

  const pad = props.padding ?? space.lg;
  const expandedElsewhere = () => !props.showClose && lightboxImage()?.view === props.view;
  const toolbar = () => <ImageViewerToolbar
    zoom={props.view.zoom}
    effectiveScale={effectiveScale}
    src={props.src}
    onZoomChange={props.view.zoom.set}
    onRotate={() => props.view.rotation.set(((props.view.rotation() + 90) % 360) as ImageRotation)}
    fileName={props.fileName}
    exportTitle={props.exportTitle}
    canExport={!loadFailed() && !!props.src()}
    onExpand={props.fileName && !props.showClose ? () => void openImageLightboxFromRef({
      src: props.src(), title: props.fileName, fileName: props.fileName, view: props.view, sourceFit: "contain",
      onClose: () => requestAnimationFrame(() => requestAnimationFrame(() => {
        if (mounted && !lightboxImage()) expandButton?.focus();
      })),
    }, isUpright(props.view) ? imageBox : null) : undefined}
    captureExpandButton={node => { expandButton = node; }}
    showClose={props.showClose}
    onClose={props.onClose}
  />;

  return (
    <View style={{ flex: 1, width: "100%", minWidth: 0, minHeight: 0 }}>
      <If when={Boolean(props.fileName)}>
        <View accessibilityElementsHidden={expandedElsewhere()}
          style={{ opacity: props.motion?.chrome, pointerEvents: expandedElsewhere() ? "none" : "auto" }}>
          <Toolbar size="sm" leading={<View style={{ flex: 1, minWidth: 0, flexDirection: "row",
            alignItems: "center", gap: space.sm }}>
            <Text style={{ ...textStyle("caption", { color: palette().text }),
              fontWeight: uiFontWeight("600"), flexShrink: 1, numberOfLines: 1, textOverflow: "ellipsis-middle" }}>{props.fileName}</Text>
            <If when={(stageSize()?.width ?? 0) >= 560 ? naturalSize() : null}>{size =>
              <Text style={{ ...textStyle("caption", { color: palette().textMuted, tabular: true }), flexShrink: 0 }}>
                {`${formatCount(size().width)} × ${formatCount(size().height)}`}
              </Text>}
            </If>
            <If when={(stageSize()?.width ?? 0) >= 560 && fileSize() > 0}>
              <Text style={{ ...textStyle("caption", { color: palette().textMuted, tabular: true }), flexShrink: 0 }}>
                {formatBytes(fileSize())}
              </Text>
            </If>
          </View>} trailing={toolbar()} />
        </View>
      </If>
    <View
      style={{
        flex: 1,
        width: "100%",
        minWidth: 0,
        minHeight: 0,
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        padding: pad,
        gap: space.md,
      }}
    >
      <View
        accessibilityLabel="image-lightbox-stage"
        onPress={props.onBackdropPress}
        onLayout={event => {
          const w = Math.floor(event.bounds.size.width);
          const h = Math.floor(event.bounds.size.height);
          const prev = stageSize();
          if (w > 0 && h > 0 && (!prev || Math.abs(prev.width - w) > 1 || Math.abs(prev.height - h) > 1)) {
            stageSize.set({ width: w, height: h });
          }
        }}
        style={{
          flex: 1,
          width: "100%",
          minWidth: 0,
          minHeight: 0,
          alignItems: "center",
          justifyContent: "center",
          overflow: "hidden",
          transform: props.motion?.stageTransform(),
        }}
      >
        <If when={Boolean(props.fileName)}>
          <Canvas accessibilityElementsHidden
            style={{ position: "absolute", top: 0, right: 0, bottom: 0, left: 0, opacity: props.motion?.chrome,
              pointerEvents: "none", backgroundColor: palette().canvas }}
            draw={(context, { width, height }) => {
              const cell = 10;
              context.fillStyle = palette().panelHover;
              context.beginPath();
              for (let y = 0, row = 0; y < height; y += cell, row += 1) {
                for (let x = (row % 2) * cell; x < width; x += cell * 2) {
                  context.rect(x, y, cell, cell);
                }
              }
              context.fill();
            }} />
        </If>
        <If
          when={!loadFailed()}
          else={
            <View style={{ alignItems: "center", gap: space.sm, padding: space.xl }}>
              <Icon name="image" size={28} color={palette().textMuted} />
              <Text style={{ color: palette().textMuted, fontSize: textSize(13), lineHeight: textLineHeight(13, 1.4) }}>
                {tr("sessions.imagePreviewFailed")}
              </Text>
            </View>
          }
        >
          <Scroll
            wheelLineHeight={desktopWheelLineHeight()}
            smoothWheel
            horizontal={false}
            scrollable={props.view.zoom() !== "fit"}
            scrollbar={props.view.zoom() !== "fit"}
            style={{ flex: 1, width: "100%", minHeight: 0 }}
            contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center" }}
          >
            <Scroll
              wheelLineHeight={desktopWheelLineHeight()}
              smoothWheel
              horizontal
              scrollable={props.view.zoom() !== "fit"}
              scrollbar={props.view.zoom() !== "fit"}
              style={{ flex: 1, minWidth: 0 }}
              contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center" }}
            >
              <View
                ref={node => { imageBox = node; }}
                onPress={() => undefined}
                onContextMenu={event => {
                  // Desktops only: the toolbar's copy button is the same action elsewhere.
                  if (!desktopMenusAvailable) return;
                  void Menu.popup(
                    [{ label: tr("sessions.copyImage"), onSelect: () => void copyViaContextMenu() }],
                    event.pagePosition,
                  );
                }}
                style={{
                  width: displayBounds()?.width ?? stageSize()?.width ?? "100%",
                  height: displayBounds()?.height ?? stageSize()?.height ?? "100%",
                  alignItems: "center",
                  justifyContent: "center",
                  ...props.motion?.cropStyle(),
                }}
              >
                <View style={{ alignItems: "center", justifyContent: "center", width: "100%", height: "100%",
                  transform: props.motion?.uncropTransform() }}>
                <ViewerImage
                  src={props.src()}
                  accessibilityLabel={props.imageAccessibilityLabel?.() ?? "image-lightbox-img"}
                  onLoad={event => {
                    loadFailed.set(false);
                    if (event.size.width > 0 && event.size.height > 0) {
                      naturalSize.set(event.size);
                    }
                  }}
                  onError={event => {
                    loadFailed.set(true);
                    props.onError?.(event.message);
                  }}
                  style={{
                    width: displayDimensions()?.width ?? "100%",
                    height: displayDimensions()?.height ?? "100%",
                    objectFit: "contain",
                    borderRadius: radii.md,
                    transform: [{ rotate: `${props.view.rotation()}deg` }],
                  }}
                />
                </View>
              </View>
            </Scroll>
          </Scroll>
        </If>
      </View>

      <If when={!props.fileName}><View style={{ opacity: props.motion?.chrome }}>{toolbar()}</View></If>
    </View>
    </View>
  );
}

/** The thumbnail shows the whole image upright, so only that view of it lines up with the thumbnail. */
function isUpright(view: ImageViewState): boolean {
  return untracked(() => view.zoom() === "fit" && view.rotation() === 0);
}

/** From the image's place in the viewer to its thumbnail. */
interface Flight {
  dx: number;
  dy: number;
  /** The image's own scale, and that of the part of it the thumbnail shows. */
  scale: number;
  cropX: number;
  cropY: number;
}

export function flightTo(source: MeasuredRect, place: MeasuredRect, fit: "cover" | "contain"): Flight {
  const scaleX = source.width / place.width;
  const scaleY = source.height / place.height;
  const scale = fit === "contain" ? Math.min(scaleX, scaleY) : Math.max(scaleX, scaleY);
  return {
    dx: source.x + source.width / 2 - (place.x + place.width / 2),
    dy: source.y + source.height / 2 - (place.y + place.height / 2),
    scale,
    cropX: Math.min(1, scaleX / scale),
    cropY: Math.min(1, scaleY / scale),
  };
}

/** An image that takes longer than this to decode fades in instead of keeping the viewer empty. */
const FLIGHT_WAIT_MS = 180;

/**
 * Motion of the expanded viewer. The image is one element with its thumbnail:
 * it travels between the two places while the backdrop and controls fade.
 * A drag moves the same image, so letting go flies it on from the finger.
 */
function createLightboxMotion() {
  /** Backdrop and controls. */
  const chrome = createAnimatedValue(0);
  /** The image when it has no thumbnail to fly from. */
  const fade = createAnimatedValue(0);
  /** 0 on the thumbnail, 1 in place. */
  const travel = createAnimatedValue(1);
  // In spring units, not px: see `MOTION_SPRING`.
  const dragX = createAnimatedValue(0);
  const dragY = createAnimatedValue(0);
  const flight = signal<Flight | null>(null);
  const flying = signal(false);
  let place: MeasuredRect | null = null;
  let opening: LightboxImage | null = null;
  let waiting: ReturnType<typeof setTimeout> | null = null;
  let release = { x: 0, y: 0 };
  let run = 0;

  const stopWaiting = () => {
    if (waiting !== null) clearTimeout(waiting);
    waiting = null;
    opening = null;
  };
  cleanup(() => {
    run += 1;
    stopWaiting();
    for (const value of [chrome, fade, travel, dragX, dragY]) void value.stop();
  });

  const spring = () => untracked(windowSize).width < 720 ? MOTION_SPRING.surfaceCompact : MOTION_SPRING.surface;
  const fadeTo = (value: ReturnType<typeof createAnimatedValue>, to: 0 | 1) => value.timing(to, {
    duration: motionReduced() ? REDUCED_MOTION_FADE_MS : to
      ? motionDuration(MOTION_DURATION.lightboxMobile, { desktopMs: MOTION_DURATION.lightboxDesktop })
      : MOTION_DURATION.lightboxOut,
    easing: MOTION_LINEAR,
  });
  const settleDrag = (velocity = { x: 0, y: 0 }) => {
    void dragX.spring(0, { ...spring(), velocity: velocity.x / MOTION_SPRING_UNIT_PX });
    void dragY.spring(0, { ...spring(), velocity: velocity.y / MOTION_SPRING_UNIT_PX });
  };

  /** `null` places the image without a flight. */
  const depart = (source: MeasuredRect | null, fit: "cover" | "contain" = "cover") => {
    stopWaiting();
    if (!source || !place) {
      flying.set(false);
      travel.set(1);
      void fadeTo(fade, 1);
      return;
    }
    flight.set(flightTo(source, place, fit));
    travel.set(0);
    flying.set(true);
    void travel.spring(1, spring());
  };

  const open = (image: LightboxImage) => {
    run += 1;
    stopWaiting();
    release = { x: 0, y: 0 };
    place = null;
    flight.set(null);
    flying.set(false);
    dragX.set(0);
    dragY.set(0);
    travel.set(1);
    if (isHeadlessMotionSync()) {
      chrome.set(1);
      fade.set(1);
      return;
    }
    chrome.set(0);
    fade.set(0);
    void fadeTo(chrome, 1);
    if (!image.sourceRect || motionReduced() || (image.view && !isUpright(image.view))) {
      depart(null);
      return;
    }
    opening = image;
    waiting = setTimeout(() => depart(null), FLIGHT_WAIT_MS);
  };

  /** The image is laid out in the viewer: a flight that waited for it can start. */
  const placed = (rect: MeasuredRect) => {
    place = rect;
    if (opening) depart(opening.sourceRect ?? null, opening.sourceFit);
  };

  const close = async (image: LightboxImage, view: ImageViewState | null, done: () => void) => {
    const ticket = ++run;
    const interrupted = opening !== null;
    stopWaiting();
    const thrown = release;
    release = { x: 0, y: 0 };
    if (isHeadlessMotionSync()) {
      done();
      return;
    }
    void fadeTo(chrome, 0);
    const source = interrupted || motionReduced() || (view && !isUpright(view)) || !image.sourceRef
      ? null : await measureViewRect(image.sourceRef);
    if (ticket !== run) return;
    const finish = ({ finished }: { finished: boolean }) => { if (finished && ticket === run) done(); };
    if (source && place) {
      flight.set(flightTo(source, place, image.sourceFit ?? "cover"));
      flying.set(true);
      settleDrag(thrown);
      void travel.spring(0, spring()).then(finish);
      return;
    }
    // No thumbnail to return to: the image leaves the way it was thrown, or fades where it is.
    if (thrown.y !== 0 && !motionReduced()) {
      const away = Math.sign(thrown.y) * untracked(windowSize).height / MOTION_SPRING_UNIT_PX;
      void dragY.spring(away, { ...spring(), velocity: thrown.y / MOTION_SPRING_UNIT_PX });
    }
    if (untracked(flying)) {
      fade.set(1);
      flying.set(false);
    }
    void fadeTo(fade, 0).then(finish);
  };

  const between = (from: number, to = 1) => travel.interpolate({ inputRange: [0, 1], outputRange: [from, to], extrapolate: "extend" });
  const dragScale = dragY.interpolate({
    inputRange: [-320 / MOTION_SPRING_UNIT_PX, 0, 320 / MOTION_SPRING_UNIT_PX],
    outputRange: [0.82, 1, 0.82],
    extrapolate: "clamp",
  });
  const dragDim = dragY.interpolate({
    inputRange: [-320 / MOTION_SPRING_UNIT_PX, 0, 320 / MOTION_SPRING_UNIT_PX],
    outputRange: [0.2, 1, 0.2],
    extrapolate: "clamp",
  });
  const whole = createAnimatedValue(1);
  const rise = fade.interpolate({ inputRange: [0, 1], outputRange: [0.96, 1] });

  return {
    open,
    close,
    placed,
    chrome,
    backdrop: Animated.multiply(chrome, dragDim) as AnimatedNode,
    drag(dx: number, dy: number) {
      dragX.set(dx / MOTION_SPRING_UNIT_PX);
      dragY.set(dy / MOTION_SPRING_UNIT_PX);
    },
    grab() {
      void dragX.stop();
      void dragY.stop();
    },
    settleDrag,
    /** The next `close` carries on from this speed (px/s). */
    throwBy(x: number, y: number) { release = { x, y }; },
    /** The stage clips the image, so it moves as a whole, the image at its center. */
    stageTransform(): ViewStyle["transform"] | undefined {
      if (motionReduced()) return undefined;
      const x = dragX.mul(MOTION_SPRING_UNIT_PX);
      const y = dragY.mul(MOTION_SPRING_UNIT_PX);
      const path = flight();
      if (!flying() || !path) return [{ translateX: x }, { translateY: y }, { scale: Animated.multiply(dragScale, rise) }];
      return [
        { translateX: Animated.add(between(path.dx, 0), x) },
        { translateY: Animated.add(between(path.dy, 0), y) },
        { scale: Animated.multiply(between(path.scale), dragScale) },
      ];
    },
    cropStyle(): ViewStyle {
      const path = flight();
      if (!flying() || !path) return { opacity: fade };
      return {
        opacity: 1,
        overflow: "hidden",
        transform: [{ scaleX: between(path.cropX) }, { scaleY: between(path.cropY) }],
      };
    },
    /** Undoes the crop's scale for the image inside it, which must not look squeezed. */
    uncropTransform(): ViewStyle["transform"] | undefined {
      const path = flight();
      if (!flying() || !path) return undefined;
      return [
        { scaleX: Animated.divide(whole, between(path.cropX)) },
        { scaleY: Animated.divide(whole, between(path.cropY)) },
      ];
    },
  };
}

type LightboxMotion = ReturnType<typeof createLightboxMotion>;

function ImageLightboxView(props: {
  image: LightboxImage;
  view: ImageViewState;
  open: () => boolean;
  motion: LightboxMotion;
}) {
  const view = props.view;
  const motion = props.motion;
  let dragging = false;

  effect(() => (props.open() ? registerEscapeDismiss(() => closeImageLightbox()) : undefined));

  const release = createReleaseVelocity();
  const panResponder = PanResponder.create({
    onStartShouldSetPanResponder: () => false,
    onMoveShouldSetPanResponder: (_event, state) =>
      props.open() && view.zoom() === "fit" && Math.abs(state.dy) > 10 && Math.abs(state.dy) > Math.abs(state.dx) * 1.2,
    onPanResponderTerminationRequest: () => false,
    onPanResponderGrant: () => {
      dragging = true;
      release.start();
      motion.grab();
    },
    onPanResponderMove: (event, state) => {
      release.move(event.timestamp);
      if (dragging) motion.drag(state.dx, state.dy);
    },
    onPanResponderRelease: (event, state) => {
      dragging = false;
      const { vx, vy } = release.read(event.timestamp, state);
      const landing = state.dy + vy * 0.16;
      // Thrown back towards the middle, it stays: only a throw outwards closes.
      const outwards = landing * state.dy > 0;
      const dismiss = outwards && (Math.abs(landing) > 110 || Math.abs(vy) > 520);
      if (dismiss) {
        motion.throwBy(vx, vy || Math.sign(state.dy));
        closeImageLightbox();
        return;
      }
      if (motionReduced()) motion.drag(0, 0);
      else motion.settleDrag({ x: vx, y: vy });
    },
    onPanResponderTerminate: () => {
      dragging = false;
      if (motionReduced()) motion.drag(0, 0);
      else motion.settleDrag();
    },
  });

  return (
    <View
      {...panResponder.panHandlers}
      role="dialog"
      accessibilityLabel="image-lightbox-dialog"
      accessibilityElementsHidden={!props.open()}
      style={{
        flex: 1,
        width: "100%",
        height: "100%",
        flexDirection: "column",
        pointerEvents: props.open() ? "auto" : "none",
      }}
    >
      <If when={Boolean(props.image.fileName)}>
        <View accessibilityElementsHidden style={{ position: "absolute", top: 0, right: 0, bottom: 0, left: 0,
          pointerEvents: "none", backgroundColor: palette().canvas, opacity: motion.backdrop }} />
      </If>
      <ImageViewerSurface
        src={() => (typeof props.image.src === "function" ? props.image.src() : props.image.src)}
        live={typeof props.image.src === "function"}
        view={view}
        fileName={props.image.fileName}
        exportTitle={props.image.title}
        showClose={true}
        onClose={closeImageLightbox}
        onBackdropPress={closeImageLightbox}
        padding={space.xl}
        motion={motion}
      />
    </View>
  );
}

export function ImageLightboxHost() {
  const held = signal<{ image: LightboxImage; view: ImageViewState } | null>(null);
  const motion = createLightboxMotion();

  effect(() => {
    const image = lightboxImage();
    if (image) {
      held.set({ image, view: image.view ?? createImageViewState() });
      untracked(() => motion.open(image));
      return;
    }
    const shown = untracked(held);
    if (!shown) return;
    untracked(() => void motion.close(shown.image, shown.view, () => {
      if (!lightboxImage()) held.set(null);
    }));
  });

  return (
    <If when={held()}>
      {shown => (
        <Dialog
          open={true}
          animation="none"
          autoFocus={false}
          accessibilityLabel="image-lightbox-modal"
          closeOnBackdropPress={true}
          closeOnEscape={true}
          onOpenChange={event => {
            if (!event.open) closeImageLightbox();
          }}
          onCancel={closeImageLightbox}
          backdropStyle={{
            position: "absolute",
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            opacity: motion.backdrop,
            backgroundColor: shown().image.fileName ? undefined : palette().scrimBg,
            backdropFilter: shown().image.fileName ? undefined : "blur(16px)",
            pointerEvents: lightboxImage() ? "auto" : "none",
          }}
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
            alignItems: "stretch",
            justifyContent: "center",
            pointerEvents: lightboxImage() ? "box-none" : "none",
          }}
        >
          <ImageLightboxView
            image={shown().image}
            view={shown().view}
            open={() => Boolean(lightboxImage())}
            motion={motion}
          />
          <ToastHost inOverlay />
        </Dialog>
      )}
    </If>
  );
}
