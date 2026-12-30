import { display, isGenElement, toNumber, type GenElement } from "./openuiLang";

export interface SvgShape {
  component: string;
  props: GenElement["props"];
  children?: SvgShape[];
}

function viewBox(value: unknown): number[] | null {
  if (typeof value !== "string" && !(Array.isArray(value) && value.length === 4)) return null;
  const parts = display(value).trim().split(/[\s,]+/).map(Number);
  return parts.length === 4 && parts.every(Number.isFinite) && parts[2] > 0 && parts[3] > 0 ? parts : null;
}

function hasGeometry({ component, props: p }: GenElement): boolean {
  switch (component) {
    case "Rect": return toNumber(p.width) > 0 && toNumber(p.height) > 0;
    case "Circle": return toNumber(p.r) > 0;
    case "Ellipse": return toNumber(p.rx) > 0 && toNumber(p.ry) > 0;
    case "Line": return toNumber(p.x1) !== toNumber(p.x2) || toNumber(p.y1) !== toNumber(p.y2);
    case "Path": return !!display(p.d).trim();
    case "Polygon":
    case "Polyline": return !!display(p.points).trim();
    case "SvgText": return !!display(p.text).trim();
    default: return false;
  }
}

// Flatten @Each lists, but keep group transforms and opacity scoped to their descendants.
function shapesOf(value: unknown, out: SvgShape[] = []): SvgShape[] {
  if (Array.isArray(value)) {
    for (const item of value) shapesOf(item, out);
  } else if (isGenElement(value)) {
    if (value.component === "G") {
      const p = value.props;
      const reversed = typeof p.children === "string" && (Array.isArray(p.transform) || isGenElement(p.transform));
      const children = shapesOf(reversed ? p.transform : p.children);
      if (children.length) out.push({ component: "G", props: reversed ? { ...p, transform: p.children } : p, children });
    } else if (hasGeometry(value)) {
      out.push(value);
    }
  }
  return out;
}

/** Read saved viewBox-first calls without changing the program, its bindings or the canonical signature. */
export function svgDrawing(props: GenElement["props"]) {
  let { children, width, height } = props;
  let box = viewBox(props.viewBox);
  if (!box) {
    const first = viewBox(children);
    if (first) {
      box = first;
      // Svg(viewBox, shapes, width?, height?) or Svg(viewBox, width, height, shapes).
      if (Array.isArray(height) || isGenElement(height)) {
        [children, width, height] = [height, props.viewBox, width];
      } else {
        children = props.viewBox;
      }
    }
  }
  return { box: box ?? [0, 0, 100, 100], width, height, shapes: shapesOf(children) };
}
