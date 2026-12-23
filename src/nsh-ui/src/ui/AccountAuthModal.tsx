// The account dialog and the first-run sign-in screen of the native desktop
// (visual spec §4.1). Both draw the shared sign-in column (`SignInView`).
//
// The desktop host signs in inside the app: Continue sends the email code
// (`account_email_start`), the code step completes it (`account_email_verify`),
// the same steps the browser and the phone draw. "Sign in with GitHub" is the
// secondary option and the only one that opens the browser
// (`account_github_start` / `account_github_poll`). Who is signed in comes from
// the backend's identity projection (`accountDisplay`).
// `openAccountAuthModal(...)` opens the dialog from any surface;
// `onAccountAuthChanged` listeners refresh device lists on sign-in or sign-out.

import { Scroll, cleanup, effect, signal, Text, untracked, View, type Signal } from "nsh";
import { accountDisplay } from "../accountDisplay";
import { entryDeviceId } from "../bridge";
import { controllerPort } from "../controller/controllerPort";
import { signOutController } from "../controller/controllerStore";
import { fleetDeviceById, fleetDevices } from "../fleetStore";
import {
  accountEntryAvailable,
  accountJoinBusy,
  accountJoinError,
  accountJoinFlow,
  accountStatus,
  authError,
  authLoading,
  authNotice,
  canJoinAccount,
  cancelAccountJoin,
  cancelEmailSignIn,
  cancelGitHubSignIn,
  copyGitHubUserCode,
  copyGitHubVerificationUrl,
  emailChallenge,
  githubAuthFlow,
  loadAccountState,
  onAccountAuthChanged,
  openGitHubVerificationUrl,
  pollGitHubSignIn,
  requestEmailCode,
  signOutAccount,
  savedJoinAddress,
  startAccountJoin,
  startGitHubSignIn,
  usesAccountJoin,
  validBindingPassword,
  verifyEmailCode,
  type AccountAuthChangeListener,
} from "../homeStore";
import { tr } from "../i18n";
import { superAgentUi } from "../productGates";
import { ensureRemoteDisclaimer, remoteDisclaimerAgreed } from "../remoteDisclaimerStore";
import { compactLayout, layout, palette, space, textStyle } from "../theme";
import { deviceException } from "./fleet";
import { FloatingNotice, ModalDialog, pushToast } from "./overlays";
import { Button, TextField } from "./primitives";
import { desktopArtwork } from "../productArtwork";
import { BitMatrixMark, SignInView, signInStepBody, signInStepTitle, type SignInDevice, type SignInStep } from "./SignInView";
import { desktopWheelLineHeight } from "./motion";

export { onAccountAuthChanged, type AccountAuthChangeListener };

export interface OpenAccountAuthModalOptions {
  /** Called after sign-in completes and the account state is read again. */
  onSuccess?: () => void | Promise<void>;
  /**
   * Opened from a "Sign in" control. Kept for callers: the dialog opens on the
   * email field either way (nothing leaves the app until the user continues).
   */
  autoStart?: boolean;
}

/** Reactive open state for explicit `openAccountAuthModal()` triggers. */
export const accountAuthModalOpen: Signal<boolean> = signal(false);

const codeCopied = signal(false);
const linkCopied = signal(false);
/** What the user typed into the email and code fields. */
const typedEmail = signal("");
const typedCode = signal("");
let pendingOnSuccess: (() => void | Promise<void>) | null = null;
/** A sign-in was left running when the dialog closed; its completion still deserves the toast. */
let resumedSignInPending = false;
let autoPollTimer: ReturnType<typeof setInterval> | null = null;
let copiedResetTimer: ReturnType<typeof setTimeout> | null = null;
let linkCopiedResetTimer: ReturnType<typeof setTimeout> | null = null;
/** How long "Copied" stays on the copy button. */
const COPIED_HOLD_MS = 1800;

function stopAutoPoll(): void {
  if (autoPollTimer !== null) {
    clearInterval(autoPollTimer);
    autoPollTimer = null;
  }
}

function clearCopiedTimer(): void {
  if (copiedResetTimer !== null) {
    clearTimeout(copiedResetTimer);
    copiedResetTimer = null;
  }
  if (linkCopiedResetTimer !== null) {
    clearTimeout(linkCopiedResetTimer);
    linkCopiedResetTimer = null;
  }
}

/** The signed-in account's name, from the backend's identity projection. */
function accountHandle(): string {
  return accountDisplay().identity?.displayName ?? "";
}

function handleAuthSuccess(): void {
  const callback = pendingOnSuccess;
  pendingOnSuccess = null;
  stopAutoPoll();
  if (usesAccountJoin()) cancelAccountJoin();
  clearCopiedTimer();
  codeCopied.set(false);
  linkCopied.set(false);
  typedCode.set("");
  accountAuthModalOpen.set(false);

  const account = accountHandle();
  pushToast(account ? tr("auth.signedInToast", { user: account }) : tr("signin.signedIn"), "success");

  if (callback) {
    void Promise.resolve(callback()).catch(() => undefined);
  }
}

function handleCopyUserCode(): void {
  copyGitHubUserCode();
  codeCopied.set(true);
  if (copiedResetTimer !== null) {
    clearTimeout(copiedResetTimer);
    copiedResetTimer = null;
  }
  copiedResetTimer = setTimeout(() => {
    copiedResetTimer = null;
    codeCopied.set(false);
  }, COPIED_HOLD_MS);
}

function handleCopyVerificationUrl(): void {
  void copyGitHubVerificationUrl().then(copied => {
    if (!copied) return;
    linkCopied.set(true);
    if (linkCopiedResetTimer !== null) {
      clearTimeout(linkCopiedResetTimer);
      linkCopiedResetTimer = null;
    }
    linkCopiedResetTimer = setTimeout(() => {
      linkCopiedResetTimer = null;
      linkCopied.set(false);
    }, COPIED_HOLD_MS);
  });
}

/** Polls the host's browser sign-in at the interval it asked for while it is pending. */
function startAutoPoll(visible: () => boolean): void {
  effect(() => {
    const flow = githubAuthFlow();
    const shown = visible();
    untracked(() => {
      stopAutoPoll();
      if (shown && flow && flow.status === "pending") {
        const intervalMs = Math.max(flow.intervalSeconds || 5, 2) * 1000;
        let inFlight = false;
        autoPollTimer = setInterval(() => {
          const active = githubAuthFlow();
          if (!active || active.status !== "pending") {
            stopAutoPoll();
            return;
          }
          if (inFlight) return;
          inFlight = true;
          void pollGitHubSignIn({ silent: true }).finally(() => {
            inFlight = false;
          });
        }, intervalMs);
      }
    });
  });
  cleanup(() => {
    stopAutoPoll();
    clearCopiedTimer();
  });
}

function showAccountAuthModal(options?: OpenAccountAuthModalOptions): void {
  pendingOnSuccess = options?.onSuccess ?? null;
  if (!githubAuthFlow() && !emailChallenge()) {
    authError.set("");
    authNotice.set("");
  }
  codeCopied.set(false);
  linkCopied.set(false);
  accountAuthModalOpen.set(true);

  if (accountStatus() === null && !controllerPort()) {
    void loadAccountState();
  }
}

/**
 * Opens the account dialog from any scene or control; safe signed in or out.
 * Original sign-in requires the Remote Connect disclaimer; device-group join does not.
 */
export function openAccountAuthModal(options?: OpenAccountAuthModalOptions): void {
  if (!accountEntryAvailable()) return;
  if (usesAccountJoin() || accountDisplay().signedIn || emailChallenge() || githubAuthFlow() || remoteDisclaimerAgreed()) {
    showAccountAuthModal(options);
    return;
  }
  void ensureRemoteDisclaimer(() => {
    showAccountAuthModal(options);
  }).then(allowed => {
    if (allowed) showAccountAuthModal(options);
  });
}

/** Closes the dialog. Original sign-in can resume; device-group join stops locally. */
export function closeAccountAuthModal(): void {
  pendingOnSuccess = null;
  resumedSignInPending = !usesAccountJoin() && (Boolean(emailChallenge()) || Boolean(githubAuthFlow()));
  if (usesAccountJoin()) cancelAccountJoin();
  clearCopiedTimer();
  codeCopied.set(false);
  linkCopied.set(false);
  accountAuthModalOpen.set(false);
}

/** Whether a sign-in is under way that a stray click must not throw away. */
function signInInProgress(): boolean {
  return Boolean(emailChallenge()) || Boolean(githubAuthFlow()) || typedEmail().trim() !== "";
}

/** The sign-in step the host's state is at (signed in is not a sign-in step). */
function hostStep(): SignInStep {
  if (emailChallenge()) return "code";
  return githubAuthFlow() ? "browser" : "email";
}

/** The shared view, wired to the desktop host's account commands. */
function HostSignIn(props: { header: boolean; step: () => SignInStep; extra?: Partial<Parameters<typeof SignInView>[0]> }) {
  return (
    <SignInView
      idPrefix="account-auth"
      header={props.header}
      step={props.step()}
      busy={authLoading()}
      error={authError()}
      emailCode
      email={typedEmail()}
      onEmailChange={value => {
        typedEmail.set(value);
        if (authError()) authError.set("");
      }}
      onContinue={() => void requestEmailCode(typedEmail())}
      onGitHub={() => void startGitHubSignIn()}
      onLocalOnly={props.extra?.onLocalOnly}
      codeEmail={emailChallenge()?.email ?? typedEmail()}
      codeLength={emailChallenge()?.codeLength}
      code={typedCode()}
      onCodeChange={value => {
        typedCode.set(value);
        if (authError()) authError.set("");
      }}
      onSignIn={() => {
        void verifyEmailCode(typedCode()).then(done => {
          if (done) typedCode.set("");
        });
      }}
      resendAt={emailChallenge()?.resendAt ?? null}
      onResend={() => {
        typedCode.set("");
        void requestEmailCode(emailChallenge()?.email ?? typedEmail());
      }}
      onOtherEmail={() => {
        typedCode.set("");
        cancelEmailSignIn();
      }}
      browserCode={githubAuthFlow()?.userCode ?? ""}
      browserExpired={githubAuthFlow()?.status === "expired"}
      browserNote={authNotice()}
      codeCopied={codeCopied()}
      onCopyCode={handleCopyUserCode}
      linkCopied={linkCopied()}
      onCopyLink={githubAuthFlow()?.verificationUri ? handleCopyVerificationUrl : undefined}
      onOpenPage={() => void openGitHubVerificationUrl()}
      onCheck={() => void pollGitHubSignIn()}
      onRestart={() => void startGitHubSignIn()}
      onCancel={() => {
        stopAutoPoll();
        cancelGitHubSignIn();
      }}
      deviceName={props.extra?.deviceName}
      otherDevices={props.extra?.otherDevices}
      onCopyInstall={props.extra?.onCopyInstall}
      onOpenPhone={props.extra?.onOpenPhone}
      onStart={props.extra?.onStart}
      onChooseModel={props.extra?.onChooseModel}
      onLater={props.extra?.onLater}
    />
  );
}

function AccountJoin() {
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
          onPress={closeAccountAuthModal}
        />
      </View>
    </View>
  );
}

/** The signed-in account in the dialog: who, and nothing else. */
function SignedInAccount() {
  return (
    <View style={{ gap: space.xs }}>
      <Text style={textStyle("body", { color: palette().text })}>
        {accountHandle() ? tr("signin.signedInAs", { account: accountHandle() }) : tr("signin.signedIn")}
      </Text>
      <If when={authError()}>{err => <FloatingNotice tone="danger" message={err()} />}</If>
    </View>
  );
}

export async function signOutWithNotice() {
  const result = await signOutAccount();
  if (result === "local_only") pushToast(tr("auth.localSignOut"), "warning");
  else if (authError() && !accountAuthModalOpen()) pushToast(authError(), "error");
}

export function AccountAuthModal() {
  const unsubAuth = onAccountAuthChanged(signedIn => {
    if (signedIn && (accountAuthModalOpen() || pendingOnSuccess !== null || resumedSignInPending)) {
      resumedSignInPending = false;
      handleAuthSuccess();
    }
  });
  // The first-run screen runs the same sign-in without the dialog, so only an explicit open shows it.
  const modalVisible = (): boolean => accountAuthModalOpen();
  // Original sign-in can finish in the background; device-group join is scoped to its form.
  startAutoPoll(() => !usesAccountJoin());

  cleanup(() => {
    stopAutoPoll();
    if (usesAccountJoin()) cancelAccountJoin();
    clearCopiedTimer();
    unsubAuth();
  });

  const signedInView = () => !accountJoinFlow() && !githubAuthFlow() && !emailChallenge() && accountDisplay().signedIn;
  const joinSubtitle = () => tr(
    !canJoinAccount() ? "signin.joinDesktopOnly" :
      accountJoinFlow()?.status === "expired" ? "signin.joinExpired" :
        accountJoinBusy() || accountJoinFlow()?.status === "pending" ? "common.connecting" : "signin.joinBody",
  );

  return (
    <ModalDialog
      open={modalVisible()}
      size="sm"
      leading={desktopArtwork() && !signedInView() ? <BitMatrixMark size={32} /> : undefined}
      title={signedInView() ? tr("signin.accountTitle") : usesAccountJoin() ? tr("signin.joinTitle") : signInStepTitle({ step: hostStep() })}
      subtitle={signedInView() ? undefined : usesAccountJoin() ? joinSubtitle() : signInStepBody({ step: hostStep(), codeEmail: emailChallenge()?.email, browserExpired: githubAuthFlow()?.status === "expired" })}
      accessibilityLabel="account-auth-modal"
      keepOpenOnBackdrop={!signedInView() && (signInInProgress() || (usesAccountJoin() && (accountJoinBusy() || Boolean(accountJoinFlow()))))}
      keepsInputOnClose={!usesAccountJoin()}
      onClose={closeAccountAuthModal}
      footer={
        <If when={signedInView()}>
          <Button
            label={authLoading() ? tr("signin.checking") : tr("launcher.signOut")}
            variant="danger"
            size="sm"
            loading={authLoading()}
            disabled={authLoading()}
            accessibilityLabel="account-auth-sign-out"
            onPress={() => void (controllerPort() ? signOutController() : signOutWithNotice())}
          />
          <Button
            label={tr("common.done")}
            variant="primary"
            size="sm"
            accessibilityLabel="account-auth-done"
            onPress={closeAccountAuthModal}
          />
        </If>
      }
    >
      <If when={signedInView()} else={
        <If when={usesAccountJoin()} else={<HostSignIn header={false} step={hostStep} />}>
          <If when={modalVisible() && canJoinAccount()}><AccountJoin /></If>
        </If>
      }>
        <SignedInAccount />
      </If>
    </ModalDialog>
  );
}

export interface SignInScreenProps {
  /** "Use on this device only": the shell takes over without an account. */
  onLocalOnly?: () => void;
  /** The welcome steps are done (Start, or Later on the model step). */
  onDone: () => void;
  /** Whether this device has no model yet (a backend fact the caller reads); adds "Choose a model". */
  needsModel?: () => boolean;
  /** Opens the model settings from "Choose a model". */
  onChooseModel?: () => void;
  /** Copies the install command for another device, when the caller has one. */
  onCopyInstall?: () => void;
  /** Opens "Use on your phone", when the caller has it. */
  onOpenPhone?: () => void;
}

/** This device and the account's other runtime devices, as the fleet navigator lists them. */
function thisDeviceName(): string {
  return fleetDeviceById(entryDeviceId())?.name ?? "";
}

function otherDevices(): SignInDevice[] {
  const self = entryDeviceId();
  return fleetDevices()
    .filter(
      device =>
        device.deviceId !== self &&
        !device.isClientDevice &&
        (superAgentUi() || device.hostKind.toLowerCase() !== "cloud"),
    )
    .map(device => ({
      deviceId: device.deviceId,
      name: device.name,
      kind: device.hostKind,
      exception: deviceException(device.state),
    }));
}

/**
 * The native first run (visual spec §4.1): the canvas alone, the sign-in column
 * 360 wide starting at 22 % of the height, then "{device} is ready" and, when
 * the device has no model, "Choose a model". The caller decides when it shows.
 */
export function SignInScreen(props: SignInScreenProps) {
  const welcome = signal<"ready" | "model" | null>(null);
  const unsubAuth = onAccountAuthChanged(signedIn => {
    if (signedIn) welcome.set("ready");
  });
  startAutoPoll(() => welcome() === null);
  effect(() => {
    if (accountStatus() === null) void loadAccountState();
  });
  cleanup(() => {
    stopAutoPoll();
    unsubAuth();
  });

  const step = (): SignInStep => welcome() ?? hostStep();
  const finish = () => {
    welcome.set(null);
    props.onDone();
  };
  return (
    <Scroll
      wheelLineHeight={desktopWheelLineHeight()}
      smoothWheel
      accessibilityLabel="sign-in-screen"
      style={{
        flex: 1,
        minHeight: 0,
        backgroundColor: palette().canvas,
      }}
      contentStyle={{
        flexGrow: 1,
        flexDirection: "column",
        paddingHorizontal: compactLayout() ? layout.phoneGutter : layout.pageGutter,
      }}
    >
      <View style={{ flexGrow: SIGN_IN_TOP_SHARE, flexShrink: 1, minHeight: space.x3l }} />
      <HostSignIn
        header
        step={step}
        extra={{
          onLocalOnly: props.onLocalOnly,
          deviceName: thisDeviceName(),
          otherDevices: otherDevices(),
          onCopyInstall: props.onCopyInstall,
          onOpenPhone: props.onOpenPhone,
          onStart: () => (props.needsModel?.() ? welcome.set("model") : finish()),
          onChooseModel: () => {
            finish();
            props.onChooseModel?.();
          },
          onLater: finish,
        }}
      />
      <View style={{ flexGrow: 100 - SIGN_IN_TOP_SHARE, flexShrink: 1, minHeight: space.x3l }} />
    </Scroll>
  );
}

/** The sign-in column starts at this share of the height (visual spec §4.1). */
const SIGN_IN_TOP_SHARE = 22;
