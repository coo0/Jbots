// The shared sheet with its real springs: the app wrapper settles sheets at once in headless tests.

import { mount, signal, Text, View } from "nsh";
import { createSheetMotion } from "../../../../design-system/packages/nsh-ui/src/sheetMotion";

const HEIGHT = 400;

export default function SheetDragApp() {
  const open = signal(true);
  const guarded = signal(false);
  const sheet = createSheetMotion({
    open,
    edge: () => "bottom",
    extent: () => HEIGHT,
    compact: () => true,
    canDismiss: () => !guarded(),
    onDismiss: () => open.set(false),
  });
  return (
    <View style={{ flex: 1 }}>
      <View testID="reopen" role="button" onPress={() => open.set(true)} style={{ height: 44 }}><Text>open</Text></View>
      <View testID="guard" role="button" onPress={() => guarded.set(true)} style={{ height: 44 }}><Text>guard</Text></View>
      <View testID="state"><Text>{`open=${open()} present=${sheet.present()}`}</Text></View>
      <If when={sheet.present()}>
        <View {...sheet.panHandlers} testID="sheet"
          style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: HEIGHT, transform: sheet.surfaceTransform() }}>
          <Text>sheet</Text>
        </View>
      </If>
    </View>
  );
}

mount(() => <SheetDragApp />);
