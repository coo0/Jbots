import { cleanup, effect, signal, View } from "nsh";
import {
  accountJoinBusy, accountJoinError, accountJoinFlow, cancelAccountJoin, canJoinAccount,
  pollGitHubSignIn, savedJoinAddress, startAccountJoin, validBindingPassword,
} from "../../../homeStore";
import { tr } from "../../../i18n";
import { space } from "../../../theme";
import { FloatingNotice } from "../../../ui/overlays";
import { Button, TextField } from "../../../ui/primitives";

export function AccountJoin(props: { onCancel: () => void }) {
  const serverAddress = signal("");
  let edited = false;
  void savedJoinAddress().then(address => {
    if (!edited && address) serverAddress.set(address);
  });
  const accessKey = signal("");
  const pending = () => accountJoinFlow()?.status === "pending";
  const retry = () => Boolean(accountJoinError()) || accountJoinFlow()?.status === "expired";
  const canSubmit = () => !accountJoinBusy() && !pending() && Boolean(serverAddress().trim())
    && validBindingPassword(accessKey());
  const submit = () => {
    if (!canJoinAccount() || !canSubmit()) return;
    const key = accessKey();
    accessKey.set("");
    void startAccountJoin(serverAddress(), key);
  };

  let timer: ReturnType<typeof setInterval> | undefined;
  let expiryTimer: ReturnType<typeof setTimeout> | undefined;
  const stop = () => {
    if (timer !== undefined) clearInterval(timer);
    if (expiryTimer !== undefined) clearTimeout(expiryTimer);
  };
  effect(() => {
    const flow = accountJoinFlow();
    stop();
    if (flow?.status !== "pending") return;
    const check = () => void pollGitHubSignIn({ silent: true });
    const maxDelay = 2_147_483_647;
    timer = setInterval(check, Math.min(flow.pollIntervalSeconds * 1000, maxDelay));
    const untilExpiry = flow.expiresAt * 1000 - Date.now();
    if (untilExpiry <= maxDelay) expiryTimer = setTimeout(check, Math.max(0, untilExpiry));
  });
  cleanup(() => {
    stop();
    accessKey.set("");
    cancelAccountJoin();
  });

  return (
    <View style={{ gap: space.md }}>
      <FloatingNotice tone="danger" accessibilityLabel="account-join-error" message={accountJoinError()} />
      <If when={!pending()}>
        <TextField
          label={tr("signin.joinServerAddress")}
          accessibilityLabel="account-join-server-address"
          placeholder="192.168.1.10:35730"
          value={serverAddress()}
          disabled={accountJoinBusy()}
          onChange={value => { edited = true; serverAddress.set(value); }}
          onSubmit={submit}
        />
        <TextField
          label={tr("signin.joinBindingPassword")}
          accessibilityLabel="account-join-access-key"
          hint={tr("signin.joinPasswordLength")}
          masked
          value={accessKey()}
          disabled={accountJoinBusy()}
          onChange={value => accessKey.set(value)}
          onSubmit={submit}
        />
        <Button
          label={tr(retry() ? "common.retry" : "signin.joinConnect")}
          variant="primary"
          size="sm"
          fullWidth
          loading={accountJoinBusy()}
          disabled={!canSubmit()}
          accessibilityLabel="account-join-connect"
          onPress={submit}
        />
      </If>
      <View style={{ flexDirection: "row", justifyContent: "center" }}>
        <Button
          label={tr("common.cancel")}
          variant="ghost"
          size="sm"
          accessibilityLabel="account-join-cancel"
          onPress={props.onCancel}
        />
      </View>
    </View>
  );
}
