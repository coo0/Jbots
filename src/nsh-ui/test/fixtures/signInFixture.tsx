// The desktop sign-in on one page, for `test/sign-in.test.tsx`: the first-run
// screen (`SignInScreen`) and the account dialog (`openAccountAuthModal`) over
// the host's account commands.
// The shell loads its stores before the primitives (which read `state.ts`); keep that order.
import "../../src/agentEvents";
import { mount, signal, Text, View } from "nsh";
import { backendConnection, installBackendConnection, installWindowShell } from "../../src/bridge";
import { fleetNavigator } from "../../src/fleetStore";
import { createNshDesktopShell } from "../../src/nshDesktopShell";
import { palette, space, textStyle } from "../../src/theme";
import { AccountAuthModal, openAccountAuthModal, SignInScreen } from "../../src/ui/AccountAuthModal";
import { RemoteDisclaimerModal } from "../../src/ui/RemoteDisclaimerModal";
import { ToastHost } from "../../src/ui/overlays";
import { Button } from "../../src/ui/primitives";

const finished = signal("");
const jbots = signal(false);

function Fixture() {
  return (
    <View style={{ flex: 1, backgroundColor: palette().canvas }}>
      <View style={{ flexDirection: "row", gap: space.sm, padding: space.sm }}>
        <Button label="Open account" onPress={() => openAccountAuthModal()} />
        <Button label="Open JBots account" onPress={() => {
          installWindowShell(createNshDesktopShell({ productLinks: "{}" }));
          // Play the local native command route without a preconfigured server.
          installBackendConnection({ ...backendConnection(), kind: "native" });
          fleetNavigator.set({
            revision: 1, full: true, removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 },
            devices: [{
              deviceId: "local", name: "Fixture Desktop", hostKind: "desktop", isClientDevice: true,
              state: "online", asOfMs: 0, fleetProtocol: null, hostCapabilities: [],
              actions: { createWorkspace: { allowed: true } }, workspaces: [], sessionsTruncated: false,
            }],
          });
          jbots.set(true);
          openAccountAuthModal();
        }} />
        <Button label="Open JBots over Link" onPress={() => {
          // A desktop shell alone must not authorize sending a key over a remote wire.
          installWindowShell(createNshDesktopShell({ productLinks: '{"account":true}' }));
          installBackendConnection({ ...backendConnection(), kind: "mesh" });
          jbots.set(true);
          openAccountAuthModal();
        }} />
        <Button label="Open disabled account" onPress={() => {
          installWindowShell(createNshDesktopShell({ productLinks: '{"account":false}' }));
          openAccountAuthModal();
        }} />
        <Text style={textStyle("caption")}>{finished()}</Text>
      </View>
      <If when={finished() ? "" : "1"}>
        <SignInScreen onLocalOnly={() => finished.set("local only")} onDone={() => finished.set("welcome done")} />
      </If>
      <If when={jbots()} else={<AccountAuthModal />}>
        {() => <AccountAuthModal />}
      </If>
      <RemoteDisclaimerModal />
      <ToastHost />
    </View>
  );
}

mount(Fixture);
