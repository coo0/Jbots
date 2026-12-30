// File drags out of the native desktop (`native/src/runner/file_drag.rs`, the
// native component `openbitfun.file-drag`). macOS only: the permission guide
// beside System Settings is its one user.

import { nativeComponent, platform } from "nsh";
import { installFileDragHost, type FileDragProps } from "../../../nsh-ui/src/fileDragHost";

const NativeFileDrag = nativeComponent<
  Pick<FileDragProps, "path" | "iconSize" | "iconInset">,
  { dragEnd: { accepted?: boolean } }
>("openbitfun.file-drag", { props: ["path", "iconSize", "iconInset"], events: ["dragEnd"] });

if (platform.os === "macos") {
  installFileDragHost({ FileDrag: props => <NativeFileDrag {...props} /> });
}
