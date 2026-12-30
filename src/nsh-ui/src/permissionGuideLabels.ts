// The names System Settings gives the lists the permission guide opens.

import { tr, type MessageKey } from "./i18n";

const LIST_LABELS: Record<string, MessageKey> = {
  accessibility: "computerUse.kind.accessibility",
  screen_recording: "computerUse.kind.screenRecording",
};

export function permissionListLabel(list: string): string {
  const key = LIST_LABELS[list];
  return key ? tr(key) : list;
}
