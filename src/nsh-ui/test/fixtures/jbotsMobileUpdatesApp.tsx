import { host, mount, View } from "nsh";
import { installBackendConnection, installWindowShell } from "../../src/bridge";
import { createBrowserShell } from "../../src/browserShell";
import { ControllerShell } from "../../src/controller/ControllerShell";
import { installControllerPort } from "../../src/controller/controllerPort";
import { createIdleConnection } from "../../src/controller/controllerStore";
import { startJbotsForegroundChecks, type JbotsUpdateReport } from "../../src/jbots/shared/product/localUpdates";
import { AboutDialog } from "../../src/ui/AboutDialog";

const disconnected = createIdleConnection();
installBackendConnection({ ...disconnected, invoke: (command, args) => host.call("openbitfun.testRemoteInvoke", { command, args }) });
installWindowShell({ ...createBrowserShell(), id: "mobile", appVersion: async () => "2.0.0",
  jbotsUpdates: {
    check: force => host.call<JbotsUpdateReport>("openbitfun.testMobileUpdate", { force }),
    prepare: (url, install) => host.call<JbotsUpdateReport>("openbitfun.testMobilePrepare", { url, install }),
    getAutoCheck: () => host.call<boolean>("openbitfun.testGetAutoCheck", {}),
    setAutoCheck: enabled => host.call<void>("openbitfun.testSetAutoCheck", { enabled }),
  },
});

async function unexpected(): Promise<never> { throw new Error("Not signed in"); }
installControllerPort({ kind: "native", restore: async () => null, bindNas: unexpected,
  requestCode: unexpected, verifyCode: unexpected, signOut: unexpected, listDevices: unexpected, connect: unexpected });

mount(() => {
  startJbotsForegroundChecks();
  return <View style={{ flex: 1 }}>
    <ControllerShell>{() => <View />}</ControllerShell>
    <AboutDialog />
  </View>;
});