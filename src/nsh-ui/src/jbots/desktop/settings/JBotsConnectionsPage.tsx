import { View } from "nsh";
import { accountDisplay } from "../../../accountDisplay";
import { openRenameDevice } from "../../../deviceActions";
import { jbotsLocalDevice, jbotsLocalName } from "../../shared/devices/jbotsLocalName";
import { tr } from "../../../i18n";
import { canJoinAccount } from "../../../homeStore";
import { compactLayout, layout, palette } from "../../../theme";
import { openAccountAuthModal } from "../../../ui/AccountAuthModal";
import { Button, ConfigRow, ConfigSection, IconButton } from "../../../ui/primitives";
import { AccountDevicesPage } from "../../../scenes/AccountDevicesPage";

export function DesktopConnectionsPage() {
  const signedIn = () => accountDisplay().signedIn;
  const localVersionDetail = () => {
    const version = jbotsLocalDevice()?.version;
    return version ? tr("settings.devicesPage.version", { version }) : undefined;
  };
  const renameLocalDevice = () => {
    const device = jbotsLocalDevice();
    if (signedIn() && device?.deviceId) openRenameDevice(device.deviceId, jbotsLocalName(), true);
  };
  return (
    <View accessibilityLabel="jbots-connections" style={{ gap: layout.sectionGap }}>
      <ConfigSection title={tr("devices.thisDevice")} flush>
        <ConfigRow label={jbotsLocalName()} divider={false} accessibilityLabel="jbots-local-device"
          description={localVersionDetail()}
          labelTrailing={signedIn() && jbotsLocalDevice()?.deviceId ? (
            <IconButton
              icon="edit"
              size="sm"
              iconColor={palette().textSecondary}
              tooltip={tr("device.menuRename")}
              testID="jbots-local-device-rename"
              accessibilityLabel={tr("settings.devicesPage.rename", { name: jbotsLocalName() })}
              style={compactLayout() ? { width: layout.touchTarget, height: layout.touchTarget } : undefined}
              onPress={renameLocalDevice}
            />
          ) : undefined}
        />
        <ConfigRow label={tr("settings.connections.group")} topDivider divider={false}
          description={signedIn() ? accountDisplay().identity?.displayName || tr("home.signedIn")
            : tr(canJoinAccount() ? "signin.joinBody" : "signin.joinDesktopOnly")}>
          <If when={canJoinAccount()}>
            <Button size="sm" variant={signedIn() ? "secondary" : "primary"}
              label={signedIn() ? tr("settings.account.manage") : tr("nav.signIn")}
              accessibilityLabel="jbots-group-action" onPress={() => openAccountAuthModal()} />
          </If>
        </ConfigRow>
      </ConfigSection>
      <AccountDevicesPage showChatApps={false} />
    </View>
  );
}
