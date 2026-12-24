import { backendConnection, installBackendConnection, installWindowShell } from "../../../../src/bridge";
import { createNshDesktopShell } from "../../../../src/nshDesktopShell";

// Keep the simulated fleet responses while exercising the local desktop entry gates.
installBackendConnection({ ...backendConnection(), kind: "native" });
installWindowShell(createNshDesktopShell({ displayName: "JBots", productLinks: "{}" }));
