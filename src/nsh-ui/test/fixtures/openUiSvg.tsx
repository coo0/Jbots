import { mount, signal, Text, View } from "nsh";
import { FigureFrame } from "../../src/visualize/FigureFrame";

const source = JSON.stringify({
  kind: "openui-lang",
  content: [
    'root = Col([Title("Architecture"), original, swapped, sized, broken])',
    'shapes = [Rect(0, 0, 200, 80, "accent"), SvgText("KDA", 100, 40)]',
    'original = Svg(shapes, "0 0 200 80", 300)',
    'swapped = Svg("0 0 200 80", shapes, 300)',
    'sized = Svg("0 0 200 80", 250, 100, [G("translate(0 0)", shapes)])',
    'broken = Svg([G([Text("not a shape")])], "0 0 200 80")',
  ].join("\n"),
});

mount(() => {
  const requested = signal(false);
  return (
    <View>
      <FigureFrame figureKey="svg" title="Architecture" source={source}
        onFollowUp={() => false} onRegenerate={() => requested.set(true)} />
      <If when={requested()}><Text>Regeneration requested</Text></If>
    </View>
  );
});
