export function movedRatio(start: number, dy: number, travel: number) {
  return travel > 0 ? Math.max(0, Math.min(1, start + dy / travel)) : start;
}

export const buttonSize = 32;
const compactHeight = buttonSize + 8;
export function railGeometry(height: number, fullHeight: number, ratio: number) {
  const available = height - 12;
  const compact = available < fullHeight;
  const travel = Math.max(0, available - (compact ? compactHeight : fullHeight));
  return { visible: available >= compactHeight, compact, travel, top: 6 + Math.round(travel * ratio) };
}
