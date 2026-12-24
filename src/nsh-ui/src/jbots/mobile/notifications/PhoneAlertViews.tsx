import { safeArea, Text, View } from "nsh";
import { tr, type MessageKey } from "../../../i18n";
import { elevationShadow, layout, palette, radii, space, textStyle } from "../../../theme";
import { Icon } from "../../../ui/icons";
import { Button, ConfigRow, ConfigSection, focusRingStyle, IconButton, ToggleSwitch } from "../../../ui/primitives";
import {
  dismissPhoneBanner, phoneAlertPermission, phoneAlertSettings, phoneBanner,
  requestPhoneAlertPermission, setPhoneAlertSetting,
} from "./phoneAlerts";

type AlertSetting = keyof ReturnType<typeof phoneAlertSettings>;

const settingLabels = {
  enabled: "phone.alert.settings.enabled",
  sound: "phone.alert.settings.sound",
  vibration: "phone.alert.settings.vibration",
  private: "phone.alert.settings.private",
  completed: "phone.alert.settings.completed",
  failed: "phone.alert.settings.failed",
  permission: "phone.alert.settings.permission",
  question: "phone.alert.settings.question",
  connection: "phone.alert.settings.connection",
} as const satisfies Record<AlertSetting, MessageKey>;
const alertSettings = Object.keys(settingLabels) as AlertSetting[];

function permissionLabel(): MessageKey {
  switch (phoneAlertPermission()) {
    case "default": return "phone.alert.permissionStatus.default";
    case "granted": return "phone.alert.permissionStatus.granted";
    case "denied": return "phone.alert.permissionStatus.denied";
    default: return "phone.alert.permissionStatus.unavailable";
  }
}

export function PhoneAlertSettings() {
  return (
    <ConfigSection title={tr("phone.alert.settings.title")} flush>
      <ConfigRow label={tr("phone.alert.permissionStatus.title")} description={tr(permissionLabel())} divider={false}>
        <If when={phoneAlertPermission() === "default"}>
          <Button label={tr("phone.alert.permissionStatus.request")} size="sm" variant="secondary"
            onPress={requestPhoneAlertPermission} />
        </If>
      </ConfigRow>
      <Each of={alertSettings} key={key => key}>
        {key => (
          <ConfigRow label={tr(settingLabels[key()])} topDivider divider={false}>
            <ToggleSwitch value={phoneAlertSettings()[key()]} accessibilityLabel={tr(settingLabels[key()])}
              onChange={value => setPhoneAlertSetting(key(), value)} />
          </ConfigRow>
        )}
      </Each>
    </ConfigSection>
  );
}

/** Mount at the JBots phone shell root, outside any already inset container. */
export function PhoneAlertBanner() {
  return (
    <If when={phoneBanner()}>
      {banner => (
        <View style={{
          position: "absolute", zIndex: 10,
          top: safeArea().top + space.sm,
          left: safeArea().left + layout.phoneGutter,
          right: safeArea().right + layout.phoneGutter,
          flexDirection: "row", alignItems: "center",
          paddingRight: space.xs,
          backgroundColor: palette().panelRaised,
          borderWidth: 1, borderColor: palette().border, borderRadius: radii.lg,
          boxShadow: elevationShadow(2),
        }}>
          <View role="button" accessibilityLabel={banner().title} accessibilityDescription={banner().body}
            onPress={() => banner().open()} focusVisibleStyle={focusRingStyle()}
            style={{
              flex: 1, minWidth: 0, minHeight: layout.touchTarget, cursor: "pointer",
              flexDirection: "row", alignItems: "center", gap: space.sm,
              paddingHorizontal: space.md, paddingVertical: space.sm, borderRadius: radii.lg,
            }}>
            <Icon name={banner().urgent ? "alert-circle" : "info"} size={space.md} color={palette().textSecondary} />
            <View style={{ flex: 1, minWidth: 0, gap: space.hair }}>
              <Text style={{ ...textStyle("label"), numberOfLines: 2, textOverflow: "ellipsis" }}>{banner().title}</Text>
              <Text style={{ ...textStyle("caption"), color: palette().textSecondary,
                numberOfLines: 2, textOverflow: "ellipsis" }}>{banner().body}</Text>
            </View>
          </View>
          <IconButton icon="close" accessibilityLabel={tr("phone.alert.dismiss")}
            boxSize={layout.touchTarget} onPress={dismissPhoneBanner} />
        </View>
      )}
    </If>
  );
}
