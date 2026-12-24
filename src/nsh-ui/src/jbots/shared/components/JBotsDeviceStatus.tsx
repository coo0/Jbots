import { Canvas, Path2D, View, computed } from "nsh";
import { palette } from "../../../theme";
import { DeviceGlyph, resolveTooltip } from "../../../ui/primitives";

export function JBotsDeviceGlyph(props: { mobile: boolean; formFactor?: string | null }) {
  const draw = computed(() => {
    const outline = new Path2D("M4 4h16q2 0 2 2v12q0 2-2 2H4q-2 0-2-2V6q0-2 2-2ZM11 17h2");
    const color = palette().textSecondary;
    return (cx: import("nsh").CanvasRenderingContext2D) => {
      cx.strokeStyle = color;
      cx.lineWidth = 1.8;
      cx.lineCap = "round";
      cx.stroke(outline);
    };
  });
  return <If when={props.mobile && props.formFactor === "tablet"}
    else={<DeviceGlyph kind={props.mobile ? "mobile" : "desktop"} size={20} />}>
    <Canvas testID="jbots-tablet" style={{ width: 24, height: 24, pointerEvents: "none" }} draw={draw()} />
  </If>;
}

/** The shield records permission, not reachability. Only computers have one. */
export function JBotsDeviceStatus(props: {
  online?: boolean | null; allowed?: boolean | null; mobile: boolean; label: string;
}) {
  const draw = computed(() => {
    const { online, allowed, mobile } = props;
    const p = palette();
    const shield = new Path2D("M12 2L21 6V11Q21 18 12 22Q3 18 3 11V6Z");
    const symbol = new Path2D(allowed === true ? "M8 11l3 3 5-6" : allowed === false
      ? "M9 8l6 6M15 8l-6 6" : "M10 9a2 2 0 1 1 2 2v1m0 3h.01");
    return (cx: import("nsh").CanvasRenderingContext2D) => {
      cx.save();
      cx.lineWidth = 1.8;
      cx.lineCap = "round";
      cx.lineJoin = "round";
      if (!mobile) {
        cx.strokeStyle = !online || allowed == null ? p.textMuted : allowed ? p.success : p.warning;
        cx.stroke(shield);
        cx.stroke(symbol);
      }
      const x = mobile ? 12 : 19.5;
      const y = mobile ? 12 : 19.5;
      cx.beginPath();
      cx.arc(x, y, mobile ? 4.5 : 3.5, 0, Math.PI * 2);
      cx.fillStyle = online ? p.success : p.textMuted;
      cx.strokeStyle = p.surfaceSubtle;
      cx.lineWidth = 3;
      cx.stroke();
      if (online == null) {
        cx.lineWidth = 1.5;
        cx.strokeStyle = p.textMuted;
        cx.stroke();
      } else {
        cx.fill();
        if (!online) {
          cx.beginPath();
          cx.moveTo(x - 1.7, y);
          cx.lineTo(x + 1.7, y);
          cx.lineWidth = 1.5;
          cx.stroke();
        }
      }
      cx.restore();
    };
  });
  return <View accessibilityLabel={props.label} tooltip={resolveTooltip(props.label)}>
    <Canvas style={{ width: 24, height: 24, pointerEvents: "none" }} draw={draw()} />
  </View>;
}
