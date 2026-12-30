import type { MessageKey } from "../i18n";
import type { AuxPaneTab, SceneId } from "../state";
import type { IconName } from "./icons";

/** The conversation inspector shares its tabs with the session toolbar. */
export const AUX_TABS: ReadonlyArray<{ id: AuxPaneTab; labelKey: MessageKey; shortLabelKey?: MessageKey; icon: IconName; scene?: SceneId }> = [
  { id: "git", labelKey: "tools.changes", shortLabelKey: "tools.shortChanges", icon: "git-branch", scene: "git" },
  { id: "files", labelKey: "tools.files", icon: "folder", scene: "files" },
  { id: "terminal", labelKey: "tools.terminal", shortLabelKey: "tools.shortTerminal", icon: "terminal", scene: "terminal" },
  { id: "browser", labelKey: "tools.browser", shortLabelKey: "tools.shortBrowser", icon: "globe", scene: "browser" },
  { id: "whiteboard", labelKey: "tools.whiteboard", shortLabelKey: "tools.shortWhiteboard", icon: "shapes" },
  { id: "space", labelKey: "nav.spaces", icon: "layout-grid", scene: "spaces" },
];
