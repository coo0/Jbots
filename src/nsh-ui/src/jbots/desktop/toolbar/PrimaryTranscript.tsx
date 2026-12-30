import { computed, effect, lifecycle, Overlay, PanResponder, Scroll, signal, View, type JSX, type ViewRef, type ViewStyle } from "nsh";
import { windowShellId } from "../../../bridge";
import { contentWidth } from "../../../contentWidthStore";
import { tr } from "../../../i18n";
import { hasProductPolicy } from "../../../productLinks";
import { activeScene, activeSessionKey, auxPaneMaximized, sessionToolbarRatio } from "../../../state";
import { compactLayout, palette, radii, space } from "../../../theme";
import { menuSurfaceStyle, registerEscapeDismiss } from "../../../ui/overlays";
import { focusRingStyle, IconButton } from "../../../ui/primitives";
import { toolbarTools } from "./actions";
import { buttonSize, movedRatio, railGeometry } from "./position";

// Only the main transcript owns the rail. Its bounds already exclude banners, prompts and composer.
export function PrimaryTranscript(props: {
  children: JSX.Element;
  split: () => boolean;
  inset?: () => Pick<ViewStyle, "paddingRight" | "paddingLeft">;
  onContentInsets: (insets: { left: number; right: number }) => void;
}) {
  if (windowShellId() !== "nsh-desktop" || !hasProductPolicy()) return props.children;
  const bounds = signal({ width: 0, height: 0 });
  const inset = computed(() => {
    const style = props.split() ? undefined : props.inset?.();
    return {
      paddingRight: typeof style?.paddingRight === "number" ? style.paddingRight : 0,
      paddingLeft: typeof style?.paddingLeft === "number" ? style.paddingLeft : 0,
    };
  });
  const width = () => bounds().width - inset().paddingRight - inset().paddingLeft;
  // The split divider extends 18 px into the primary pane; the jump rail is on the left.
  const right = () => props.split() ? 20 : 10;
  const gutter = () => right() + 40 + space.xs;
  const saved = () => sessionToolbarRatio() ?? 0.5;
  const drag = signal<number | null>(null);
  const fullHeight = signal(8 + 19 + toolbarTools.length * (buttonSize + 1));
  const geometry = computed(() => railGeometry(bounds().height, fullHeight(), drag() ?? saved()));
  const visible = computed(() => activeScene() === "sessions" && !!activeSessionKey() && !compactLayout() &&
    !auxPaneMaximized() && width() >= 280 && geometry().visible);
  // Use the saved width, not the live resize preview, so the drag axis stays fixed.
  const contentInsets = computed(() => visible() ? {
    left: inset().paddingLeft + Math.min(gutter(), Math.max(0, (width() - contentWidth()) / 2)),
    right: inset().paddingRight + gutter(),
  } : { left: 0, right: 0 });
  effect(() => props.onContentInsets(contentInsets()));
  const compact = computed(() => geometry().compact);
  const popup = signal(false);
  let trigger: ViewRef | undefined;
  const close = () => popup.set(false);
  const dismiss = () => { close(); trigger?.focus(); };
  const cancel = () => drag.set(null);
  effect(() => {
    activeSessionKey();
    visible();
    compact();
    lifecycle();
    close();
    cancel();
  });
  effect(() => popup() ? registerEscapeDismiss(dismiss) : undefined);
  const move = (dy: number) => movedRatio(saved(), dy, geometry().travel);
  const handle = PanResponder.create({
    onMoveShouldSetPanResponder: (_, g) => g.numberActiveTouches === 1 && Math.abs(g.dy) > space.xs,
    onPanResponderGrant: () => { close(); drag.set(saved()); },
    onPanResponderMove: (_, g) => { if (drag() !== null) drag.set(move(g.dy)); },
    onPanResponderRelease: (_, g) => {
      if (drag() !== null) sessionToolbarRatio.set(move(g.dy));
      cancel();
    },
    onPanResponderTerminate: cancel,
  });
  const buttons = () => <Each of={toolbarTools} key={tool => tool.id}>{tool =>
    <IconButton testID={`jbots-toolbar-${tool().id}`} icon={tool().icon} shape="square" boxSize={buttonSize} iconSize={17}
      accessibilityLabel={tool().label()} tooltip={tool().disabled() ?? tool().label()} disabled={!!tool().disabled()}
      active={tool().active()} style={{ marginBottom: 1, borderRadius: radii.sm }}
      onPress={() => {
        close();
        tool().run();
      }} />
  }</Each>;

  return <View onLayout={event => bounds.set(event.bounds.size)} style={{ flex: 1, minHeight: 0, position: "relative" }}>
    <View style={{ flex: 1, minHeight: 0,
      paddingRight: contentInsets().right, paddingLeft: contentInsets().left }}>
      {props.children}
    </View>
    <If when={visible()}>
      <View testID="jbots-toolbar" onLayout={event => {
        if (!geometry().compact && event.bounds.size.height > 0) fullHeight.set(event.bounds.size.height);
      }} style={{ position: "absolute", top: geometry().top, right: right() + inset().paddingRight,
        width: 40, padding: 3, borderWidth: 1, borderRadius: 13, borderColor: palette().borderSubtle,
        backgroundColor: palette().panelRaised }}>
        <If when={geometry().compact} else={<>
          <View {...handle.panHandlers} testID="jbots-toolbar-grip" focusable onBlur={cancel}
            tooltip={tr("jbots.toolbar.handle")} accessibilityLabel={tr("jbots.toolbar.handle")}
            captureKeys={["ArrowUp", "ArrowDown"]} onKeyDown={event => {
              if (event.key === "ArrowUp" || event.key === "ArrowDown") {
                close();
                sessionToolbarRatio.set(move(event.key === "ArrowUp" ? -24 : 24));
              }
            }} focusVisibleStyle={focusRingStyle()}
            style={{ height: 19, cursor: "grab", alignItems: "center", justifyContent: "center", gap: 2 }}>
            <Each of={[0, 1]} key={n => n}>{() => <View style={{ flexDirection: "row", gap: 2 }}>
              <Each of={[0, 1, 2]} key={n => n}>{() => <View style={{ width: 2, height: 2, borderRadius: 1, backgroundColor: palette().textMuted }} />}</Each>
            </View>}</Each>
          </View>
          {buttons()}
        </>}>
          <IconButton icon="more" testID="jbots-toolbar-compact" buttonRef={node => { trigger = node; }}
            accessibilityLabel={tr("jbots.toolbar.compactMenu")} tooltip={tr("jbots.toolbar.compactMenu")}
            boxSize={buttonSize} active={popup()} expanded={popup()} onPress={() => popup() ? dismiss() : popup.set(true)} />
        </If>
      </View>
      <If when={popup()}>
        <Overlay anchor={trigger} placement="left" margin={space.sm} offset={space.sm} onPressOutside={close} onCancel={dismiss}>
          <View testID="jbots-toolbar-popup" style={{ ...menuSurfaceStyle(), width: 44, padding: space.xs }}>
            <Scroll style={{ maxHeight: Math.min(360, Math.max(100, bounds().height - space.xl)) }}>
              {buttons()}
            </Scroll>
          </View>
        </Overlay>
      </If>
    </If>
  </View>;
}
