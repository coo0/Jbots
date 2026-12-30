import { computed, List, Text, untracked, View, type JSX, type ViewRef } from "nsh";
import { compactLayout, layout, palette, space, textStyle, uiFontWeight } from "../theme";
import { createGroupEntrance, pressTransition } from "./motion";
import { focusRingStyle, resolveTooltip } from "./primitives";
import { InsetDivider, InsetGroup } from "./studio";

const leadingSize = space.x3l;
const textInset = space.md + leadingSize + space.md;

/** A single inset group in the scene's scroll viewport, including for long catalogs. */
export function ResourceList<T>(props: {
  items: readonly T[];
  keyOf: (item: T) => string;
  accessibilityLabel?: string;
  /** The scene's own entrance, when the list leaves and comes back while the scene stays: it plays once. */
  enter?: ReturnType<typeof createGroupEntrance>;
  children: (item: () => T) => JSX.Element;
}) {
  const enter = untracked(() => props.enter) ?? createGroupEntrance();
  return (
    <InsetGroup accessibilityLabel={props.accessibilityLabel} style={{ width: "100%", minWidth: 0 }}>
      <List<T> viewport="parent" each={props.items} keyExtractor={props.keyOf}
        estimatedItemSize={layout.settingsRowMinHeight}>
        {(item, index) => {
          const motion = enter(untracked(index));
          return (
            <View style={[{ position: "relative", minWidth: 0 }, motion?.style]}>
              <If when={index() > 0}><InsetDivider inset={textInset} /></If>
              {props.children(item)}
            </View>
          );
        }}
      </List>
    </InsetGroup>
  );
}

/** Keep the catalog scannable. Details are available on hover or by opening
 * the item. Row actions have independent focus and press targets. */
export function ResourceRow(props: {
  title: string;
  label?: string;
  description?: string;
  detail?: string;
  leading: JSX.Element;
  metadata?: JSX.Element;
  inlineMetadata?: boolean;
  notice?: JSX.Element;
  trailing?: JSX.Element;
  actions?: JSX.Element;
  muted?: boolean;
  selected?: boolean;
  testID?: string;
  viewRef?: (node: ViewRef | null) => void;
  onOpen: () => void;
}) {
  const stack = () => compactLayout() && !props.inlineMetadata;
  const summary = computed(() => [props.description, props.detail].filter(Boolean).join("\n"));
  return (
    <View
      style={{
        flexDirection: "row", alignItems: "center", gap: space.sm, minWidth: 0,
        paddingRight: space.sm, backgroundColor: props.selected ? palette().panelHover : "transparent",
        ...pressTransition(),
      }}
      hoverStyle={compactLayout() ? undefined : { backgroundColor: palette().panelHover }}
    >
      <View
        ref={node => props.viewRef?.(node)}
        role="button"
        testID={props.testID}
        accessibilityLabel={props.label ?? props.title}
        accessibilityDescription={summary()}
        accessibilityState={{ selected: props.selected }}
        tooltip={resolveTooltip(summary(), props.title)}
        onPress={props.onOpen}
        style={{
          flex: 1, minWidth: 0, alignSelf: "stretch", minHeight: layout.settingsRowMinHeight,
          flexDirection: "row", alignItems: "center", gap: space.md, paddingLeft: space.md,
          paddingVertical: space.sm, cursor: "pointer", userSelect: "none",
        }}
        activeStyle={{ backgroundColor: palette().panelHover }}
        focusVisibleStyle={{ ...focusRingStyle(), outlineOffset: -space.hair }}
      >
        <View style={{ width: leadingSize, height: leadingSize, flexShrink: 0,
          alignItems: "center", justifyContent: "center" }}>
          {props.leading}
        </View>
        <View style={{ flex: 1, minWidth: 0, gap: space.hair }}>
          <View style={{ flexDirection: stack() ? "column" : "row", alignItems: stack() ? "stretch" : "center",
            minWidth: 0, gap: stack() ? space.hair : space.sm }}>
            <Text style={{ ...textStyle("body", { color: props.muted ? palette().textSecondary : palette().text }),
              fontWeight: uiFontWeight("500"), flexShrink: 1, minWidth: 0, numberOfLines: 1, textOverflow: "ellipsis" }}>
              {props.title}
            </Text>
            {props.metadata}
          </View>
          {props.notice}
        </View>
        {props.trailing}
      </View>
      {props.actions}
    </View>
  );
}
