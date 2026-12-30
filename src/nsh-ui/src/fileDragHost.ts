// A file the user drags out of the app, for hosts that can start such a drag.
//
// NSH takes dropped files but starts no file drag. The macOS runner has a native
// component for it, installed here by `src/apps/desktop-nsh/src/fileDrag.tsx`.

import { signal } from "nsh";
import type { JSX } from "nsh";

export interface FileDragProps {
  path: string;
  /** Side of the file's icon and its distance from the leading edge, in points. */
  iconSize: number;
  iconInset: number;
  accessibilityLabel?: string;
  testID?: string;
  style?: object;
  /** The drag ended; `accepted` when the place it was dropped on took the file. */
  onDragEnd?: (event: { accepted?: boolean }) => void;
}

export interface FileDragHost {
  /** Transparent apart from the icon; its whole area starts the drag. */
  FileDrag: (props: FileDragProps) => JSX.Element;
}

const host = signal<FileDragHost | null>(null);

export function installFileDragHost(next: FileDragHost | null): void {
  host.set(next);
}

export function fileDragHost(): FileDragHost | null {
  return host();
}
