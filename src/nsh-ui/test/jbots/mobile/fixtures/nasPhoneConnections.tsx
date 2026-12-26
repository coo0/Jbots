import { mount, Scroll } from "nsh";
import { installBackendConnection } from "../../../../src/bridge";
import { controllerAccount, controllerPhase, createIdleConnection } from "../../../../src/controller/controllerStore";
import { JBotsConnectionsPage as NasConnectionsPage } from "../../../../src/jbots/shared/entry/JBotsConnectionsPage";
import { installControllerPort } from "../../../../src/controller/controllerPort";

const unexpected = async (): Promise<never> => { throw new Error("Unexpected controller call"); };
installControllerPort({
  nasInventory: async () => ({
    full: true, account: controllerAccount()!, devices: [
      { deviceId: "private-id", formFactor: "phone", name: controllerAccount()!.deviceName!, kind: "mobile", os: "Android", online: true, remoteControlAllowed: null },
      { deviceId: "pad", formFactor: "tablet", name: "Other tablet", version: "2.0.7", versionCode: "9007199254740993", kind: "mobile", os: "Android", online: null, remoteControlAllowed: null },
      { deviceId: "legacy", name: "Old Android", kind: "mobile", os: "Android", online: false, remoteControlAllowed: null },
      { deviceId: "desk", name: "Desk", kind: "desktop", os: "Linux", online: true, remoteControlAllowed: true },
      { deviceId: "blocked", name: "Blocked", kind: "desktop", os: "Windows", online: true, remoteControlAllowed: false },
      { deviceId: "off", name: "Offline host", kind: "desktop", os: "macOS", online: false, remoteControlAllowed: true },
      { deviceId: "off-blocked", name: "Offline blocked host", kind: "desktop", os: "macOS", online: false, remoteControlAllowed: false },
    ],
  }),
  renameNas: async name => {
    if (name === "fail") throw new Error("private reply");
    return { ...controllerAccount()!, deviceAlias: name || undefined, deviceName: name || "Test phone" };
  },
  kind: "native", bindNas: unexpected, restore: unexpected, requestCode: unexpected,
  verifyCode: unexpected, signOut: unexpected, listDevices: unexpected, connect: unexpected,
});

controllerAccount.set({ accountId: "private-group", identity: null, deviceId: "private-id",
  deviceName: "Test phone", nasOrigin: "https://nas.example:19730" });
controllerPhase.set("connected");
installBackendConnection({ ...createIdleConnection(), state: () => "connected" });
mount(() => <Scroll style={{ flex: 1 }}><NasConnectionsPage /></Scroll>);
