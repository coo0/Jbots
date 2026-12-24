import { cleanup, signal, Text, View } from "nsh";
import {
  bindControllerNas, controllerBusy, controllerFailure, nasRecoveryFailure,
  nasTransitionPending, recoverControllerNasIdentity, type ControllerFailure,
} from "../../../controller/controllerStore";
import { tr } from "../../../i18n";
import { layout, palette, space, textStyle } from "../../../theme";
import { Button, IconButton, TextField } from "../../../ui/primitives";
import { NasBrand, nasFailureText } from "../controller/nasPresentation";

function NasSignInStep() {
  const address = signal("");
  const password = signal("");
  const visible = signal(false);
  const validLength = () => {
    const length = [...password()].length;
    return length >= 6 && length <= 256;
  };
  const canSubmit = () => !controllerBusy() && Boolean(address().trim()) && validLength();
  const clearSecret = () => {
    visible.set(false);
    password.set("");
  };
  cleanup(clearSecret);
  const submit = () => {
    if (!canSubmit()) return;
    const secret = password();
    clearSecret();
    void bindControllerNas(address(), secret);
  };
  return (
    <View style={{ width: "100%", maxWidth: layout.signInWidth, gap: space.md }}>
      <NasBrand />
      <Text style={textStyle("sectionTitle")}>{tr("signin.joinTitle")}</Text>
      <TextField
        label={tr("signin.joinServerAddress")}
        accessibilityLabel="controller-nas-address"
        placeholder="192.168.1.10:35730"
        hint={tr("controller.nasAddressHint")}
        value={address()}
        disabled={controllerBusy()}
        onChange={value => {
          address.set(value);
          controllerFailure.set(null);
        }}
        onSubmit={submit}
      />
      <TextField
        label={tr("signin.joinBindingPassword")}
        accessibilityLabel="controller-nas-password"
        hint={tr("signin.joinPasswordLength")}
        error={password() && !validLength() ? tr("signin.joinPasswordLength") : undefined}
        value={password()}
        masked={!visible()}
        disabled={controllerBusy()}
        trailing={
          <IconButton
            icon={visible() ? "eye-off" : "eye"}
            size="xs"
            tooltip={visible() ? tr("ssh.hidePassword") : tr("ssh.showPassword")}
            accessibilityLabel="controller-nas-toggle-password"
            disabled={controllerBusy()}
            onPress={() => visible.update(value => !value)}
          />
        }
        onChange={value => {
          password.set(value);
          controllerFailure.set(null);
        }}
        onSubmit={submit}
      />
      <If when={controllerFailure()}>
        {reason => (
          <Text accessibilityLabel="controller-nas-error" style={textStyle("body", { color: palette().danger })}>
            {nasFailureText(reason())}
          </Text>
        )}
      </If>
      <Button
        label={controllerBusy() ? tr("common.connecting") : tr("signin.joinConnect")}
        accessibilityLabel="controller-nas-connect"
        variant="primary"
        fullWidth
        loading={controllerBusy()}
        disabled={!canSubmit()}
        onPress={submit}
      />
    </View>
  );
}

export function NasSignInOrRecovery() {
  const reviewed = signal<ControllerFailure | null>(null);
  const confirm = () => {
    const reason = reviewed();
    if (!reason || reason !== nasRecoveryFailure() || nasTransitionPending()) return;
    reviewed.set(null);
    void recoverControllerNasIdentity(reason);
  };
  return (
    <If when={nasRecoveryFailure()} else={<NasSignInStep />}>
      {reason => (
        <View style={{ width: "100%", maxWidth: layout.signInWidth, gap: space.md }}>
          <NasBrand />
          <Text accessibilityLabel="controller-nas-error" style={textStyle("body", { color: palette().danger })}>
            {nasFailureText(reason())}
          </Text>
          <If when={reviewed() === reason()} else={
            <Button label={tr("controller.nasRecover")} variant="secondary" fullWidth
              accessibilityLabel="controller-nas-recover" disabled={nasTransitionPending()} loading={controllerBusy()}
              onPress={() => reviewed.set(reason())} />
          }>
            <Text style={textStyle("body")}>{tr("controller.nasRecoverWarning")}</Text>
            <Button label={tr("controller.nasRecoverConfirm")} variant="danger" fullWidth
              accessibilityLabel="controller-nas-recover-confirm" disabled={nasTransitionPending()} onPress={confirm} />
            <Button label={tr("common.cancel")} variant="ghost" fullWidth
              accessibilityLabel="controller-nas-recover-cancel" disabled={nasTransitionPending()} onPress={() => reviewed.set(null)} />
          </If>
        </View>
      )}
    </If>
  );
}
