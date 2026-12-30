import "./installObpSocket";
import { installWindowShell } from "../../src/bridge";
import { createBrowserShell } from "../../src/browserShell";
import { installProductLinks } from "../../src/productLinks";

// Use the mobile shell and the remote-only OBP socket, not the desktop FFI.
installWindowShell({ ...createBrowserShell(), id: "mobile" });
installProductLinks("{}");
void import("../../App");
