// Phone settings own the controller binding, never the connected runtime's inbound access.
import { signal, Text, View } from "nsh";
import { connectionState, entryDeviceId } from "../../../bridge";
import {
  controllerAccount, controllerDevice, controllerDevices, leaveControllerDevice,
  nasTransitionPending, renameNasDevice, signOutController,
} from "../../../controller/controllerStore";
import { tr } from "../../../i18n";
import { meshPathLabel } from "../../../meshPath";
import { controllerPort } from "../../../controller/controllerPort";
import { layout, space, textStyle } from "../../../theme";
import { Button, ConfigRow, ConfigSection, IconButton, TextField } from "../../../ui/primitives";
import { NasDirectory } from "./NasDirectory";
import { PhoneAlertSettings } from "../notifications/PhoneAlertViews";

export function NasConnectionsPage() {
  const editing = signal(false);
  const draft = signal("");
  const saving = signal(false);
  const failure = signal("");
  const submit = async (name: string) => {
    if (saving() || !editing()) return;
    saving.set(true);
    failure.set("");
    try {
      await renameNasDevice(name);
      editing.set(false);
    } catch (error) {
      const detail = (error as { detail?: string })?.detail;
      failure.set(tr(detail === "nas_alias_invalid" ? "controller.nasAliasInvalid"
        : detail === "nas_alias_store" ? "controller.nasAliasStore" : "controller.nasRequestError"));
    } finally {
      saving.set(false);
    }
  };
  const confirming = signal(false);
  // After Fleet failover the initial choice need not be the current entry.
  const entry = () => {
    const id = entryDeviceId();
    if (!id || controllerDevice()?.deviceId === id) return controllerDevice();
    return controllerDevices()?.find(device => device.deviceId === id);
  };
  const status = () => {
    switch (connectionState()) {
      case "connecting": return tr("common.connecting");
      case "reconnecting": return tr("shell.backend.reconnecting");
      case "failed": return tr("common.disconnected");
      case "connected": return [tr("common.connected"), entry()?.name,
        meshPathLabel({ reachable: true, route: entry()?.route ?? undefined })].filter(Boolean).join(" · ");
    }
  };
  return (
    <View accessibilityLabel="nas-phone-connections" style={{ gap: layout.sectionGap }}>
      <ConfigSection title={tr("devices.thisDevice")} flush>
        <ConfigRow label={controllerAccount()?.deviceName || tr("common.unknown")} divider={false}
          accessibilityLabel="nas-phone-name" labelTrailing={controllerPort()?.renameNas && !editing() ? (
            <IconButton icon="edit" size="sm" tooltip={tr("device.menuRename")} testID="nas-phone-rename"
              accessibilityLabel={tr("settings.devicesPage.rename", { name: controllerAccount()?.deviceName ?? "" })}
              style={{ width: layout.touchTarget, height: layout.touchTarget }}
              onPress={() => {
                draft.set(controllerAccount()?.deviceAlias ?? "");
                failure.set("");
                editing.set(true);
              }} />
          ) : undefined} />
        <If when={editing()}>
          <View style={{ padding: space.md, gap: space.sm }}>
            <Text style={textStyle("body")}>{tr("devices.renameDeviceSubtitle")}</Text>
            <TextField value={draft()} onChange={value => draft.set(value)} autoFocus
              accessibilityLabel="nas-alias-field" onSubmit={() => void submit(draft())} />
            <If when={!!failure()}><Text accessibilityLabel="nas-alias-error" style={textStyle("body")}>{failure()}</Text></If>
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.sm }}>
              <Button size="sm" label={tr("common.save")} disabled={saving()} accessibilityLabel="nas-alias-save"
                onPress={() => void submit(draft())} />
              <Button size="sm" variant="secondary" label={tr("common.resetDefaults")} disabled={saving()}
                accessibilityLabel="nas-alias-reset" onPress={() => void submit("")} />
              <Button size="sm" variant="ghost" label={tr("common.cancel")} disabled={saving()}
                accessibilityLabel="nas-alias-cancel" onPress={() => editing.set(false)} />
            </View>
          </View>
        </If>
        <ConfigRow label={tr("settings.connections.group")} topDivider divider={false}
          description={controllerAccount()?.identity?.displayName || tr("home.signedIn")} />
        <ConfigRow label={tr("signin.joinServerAddress")} topDivider divider={false}
          accessibilityLabel="nas-phone-server" description={controllerAccount()?.nasOrigin || tr("common.unknown")} />
      </ConfigSection>
      <ConfigSection title={tr("controller.nasGroup")} flush>
        <ConfigRow label={tr("common.status")} description={status()} divider={false}
          accessibilityLabel="nas-phone-status" />
      </ConfigSection>
      <NasDirectory />
      <PhoneAlertSettings />
      <View style={{ gap: space.sm }}>
        <Button label={tr("controller.nasSwitch")} variant="secondary" fullWidth
          accessibilityLabel="nas-phone-switch" disabled={nasTransitionPending()}
          onPress={() => void leaveControllerDevice()} />
        <If when={confirming()} else={
          <Button label={tr("launcher.signOut")} variant="ghost" fullWidth
            accessibilityLabel="nas-phone-sign-out" disabled={nasTransitionPending()}
            onPress={() => confirming.set(true)} />
        }>
          <Button label={tr("launcher.signOut")} variant="danger" fullWidth disabled={nasTransitionPending()}
            accessibilityLabel="nas-phone-sign-out-confirm" onPress={() => void signOutController()} />
          <Button label={tr("common.cancel")} variant="ghost" fullWidth disabled={nasTransitionPending()}
            accessibilityLabel="nas-phone-sign-out-cancel" onPress={() => confirming.set(false)} />
        </If>
      </View>
    </View>
  );
}
