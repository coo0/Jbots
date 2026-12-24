// The controller shell (visual spec §4.13): what a browser on the OpenBitFun
// domain (or the phone app) shows before it drives a device. Sign in with the
// email code or GitHub (the shared sign-in column), then "Opening OpenBitFun…", then the
// UI itself — no device list, no device bar. Only when nothing can open does a
// quiet list of the account's devices show, under the reason and Try again.
// It draws the port's answers only: which devices exist, whether each can be
// connected and why not are the server's.

import { Scroll, cleanup, effect, lifecycle, keyboardFrame, platform, safeArea, signal, Text, untracked, View, type JSX } from "nsh";
import { connectionState } from "../bridge";
import { fleetDevices } from "../fleetStore";
import { formatRelativeTime } from "../format";
import { refreshDeviceLocale, tr } from "../i18n";
import { meshPathLabel } from "../meshPath";
import { compactLayout, controlHeight, layout, motionTiming, palette, radii, space, textStyle, touchSlop, usesPhoneLayout } from "../theme";
import { Icon } from "../ui/icons";
import { BrandSpinner, pressTransition, tactileActiveStyle, desktopWheelLineHeight } from "../ui/motion";
import { Button, DeviceGlyph, EmptyStateCard, focusRingStyle, IconButton, TextField } from "../ui/primitives";
import { RemoteDisclaimerModal } from "../ui/RemoteDisclaimerModal";
import { SignInView } from "../ui/SignInView";
import { controllerPort, type ControllerDevice } from "./controllerPort";
import { pushToast } from "../ui/overlays";
import { NasDirectory } from "../ui/phone/NasDirectory";
import { NasBrand, nasFailureText } from "./nasPresentation";
import {
  bindControllerNas,
  checkControllerUiUpdate,
  connectControllerDevice,
  controllerAccount,
  controllerBusy,
  controllerChallenge,
  controllerConnecting,
  controllerDevices, controllerTargets, syncNasDirectory,
  controllerFailure,
  controllerGitHub,
  controllerGitHubExpired,
  controllerGitHubNotice,
  copyControllerGitHubUrl,
  leaveControllerDevice,
  nasRecoveryFailure,
  nasTransitionPending,
  recoverControllerNasIdentity,
  openControllerGitHubPage,
  pollControllerGitHub,
  startControllerGitHub,
  controllerPhase,
  refreshControllerDevices,
  requestControllerCode,
  restartControllerSignIn,
  scheduleControllerUiUpdateCheck,
  signOutController,
  startController,
  verifyControllerCode,
  type ControllerFailure,
} from "./controllerStore";

const email = signal("");
const code = signal("");
/** When another code may be requested, from the challenge the server answered. */
const resendAt = signal<number | null>(null);
const phone = signal(false);

/** The sign-in column starts at this share of the height (visual spec §4.1). */
const SIGN_IN_TOP_SHARE = 22;
/** "Opening OpenBitFun…" sits at this share of the height (visual spec §4.13). */
const OPENING_TOP_SHARE = 40;
/** On a phone the column starts this far down instead (96). */
const PHONE_SIGN_IN_TOP = space.x6l + space.x3l;
const OPENING_SPINNER = space.xxl;

function failureText(failure: ControllerFailure): string {
  switch (failure.code) {
    case "invalid_email":
      return tr("signin.errEmail");
    case "invalid_code":
      return tr("signin.errCode");
    case "rate_limited":
      return failure.retryAfterSeconds
        ? tr("signin.errRate", { seconds: String(failure.retryAfterSeconds) })
        : tr("controller.error.rateLimited");
    case "signed_out":
      return tr("controller.error.signedOut");
    case "network":
      return tr("signin.errNetwork");
    case "device_ui_unavailable":
      return failure.detail === "all" ? tr("controller.error.devicesUiUnavailable") : tr("controller.error.deviceUiUnavailable");
    case "page_outdated":
      return tr("launcher.pageOutdated");
    case "ui_verification_failed":
      return tr("launcher.verifyFailed");
    case "ui_load_failed":
      return tr("controller.error.uiLoad", { file: failure.detail ?? "" });
    default:
      // The server's own sentence (unreachable, unsupported, unavailable).
      return failure.message;
  }
}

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

function NasSignInOrRecovery() {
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

function SignInStep() {
  if (controllerPort()?.bindNas) return <NasSignInOrRecovery />;
  const linkCopied = signal(false);
  let timer: ReturnType<typeof setInterval> | undefined;
  let copiedTimer: ReturnType<typeof setTimeout> | undefined;
  const stop = () => clearInterval(timer);
  const clearCopied = () => {
    clearTimeout(copiedTimer);
    copiedTimer = undefined;
  };
  const handleCopyLink = () => {
    void copyControllerGitHubUrl().then(copied => {
      if (!copied) return;
      linkCopied.set(true);
      clearCopied();
      copiedTimer = setTimeout(() => {
        copiedTimer = undefined;
        linkCopied.set(false);
      }, 1800);
    });
  };
  effect(() => {
    stop();
    const flow = controllerGitHub();
    if (!flow) {
      clearCopied();
      linkCopied.set(false);
    }
    if (flow && !controllerGitHubExpired() && !controllerFailure()) {
      timer = setInterval(() => void pollControllerGitHub(), flow.pollIntervalSeconds * 1000);
    }
  });
  cleanup(() => {
    stop();
    clearCopied();
  });
  return (
    <SignInView
      idPrefix="controller"
      step={controllerPhase() === "github" ? "browser" : controllerPhase() === "code" ? "code" : "email"}
      onGitHub={controllerPort()?.github ? startControllerGitHub : undefined}
      browserExpired={controllerGitHubExpired()}
      browserNote={controllerGitHubNotice()}
      linkCopied={linkCopied()}
      onCopyLink={controllerGitHub()?.authorizationUrl ? handleCopyLink : undefined}
      onOpenPage={openControllerGitHubPage}
      onCheck={pollControllerGitHub}
      onRestart={startControllerGitHub}
      onCancel={restartControllerSignIn}
      busy={controllerBusy()}
      error={controllerFailure() ? failureText(controllerFailure()!) : ""}
      emailCode
      email={email()}
      emailAutoFocus={platform.idiom !== "phone"}
      onEmailChange={value => {
        email.set(value);
        // A new attempt: the previous refusal no longer describes what is typed.
        if (controllerFailure()) controllerFailure.set(null);
      }}
      onContinue={() => {
        if (email().trim()) void requestControllerCode(email());
      }}
      codeEmail={controllerChallenge()?.email ?? email()}
      codeLength={controllerChallenge()?.codeLength ?? undefined}
      code={code()}
      onCodeChange={value => {
        code.set(value);
        if (controllerFailure()) controllerFailure.set(null);
      }}
      onSignIn={() => {
        if (code().trim()) void verifyControllerCode(code());
      }}
      resendAt={resendAt()}
      onResend={() => {
        code.set("");
        void requestControllerCode(controllerChallenge()?.email ?? email());
      }}
      onOtherEmail={() => {
        code.set("");
        restartControllerSignIn();
      }}
    />
  );
}

export function deviceStatus(device: ControllerDevice): { text: string; warn: boolean } {
  const reason = device.unavailable;
  if (controllerPort()?.bindNas) {
    if (!reason && device.connectable) {
      const route = meshPathLabel({ reachable: true, route: device.route ?? undefined });
      return { text: route || tr("devices.online"), warn: false };
    }
    if (!reason) return { text: tr("controller.nasNoRoute"), warn: true };
    if (reason.code === "network_down") return { text: tr("controller.nasNetworkDown"), warn: true };
    if (reason.code === "no_route") return { text: tr("controller.nasNoRoute"), warn: true };
  }
  if (!reason) return { text: "", warn: false };
  if (reason.code === "offline" || !device.online) {
    const ago = formatRelativeTime(device.lastSeenAt ?? 0);
    return { text: ago ? tr("launcher.offline", { ago }) : tr("state.offline"), warn: false };
  }
  if (reason.code === "update_required" || reason.code === "unsupported") {
    return { text: tr("launcher.needsUpdate"), warn: true };
  }
  if (controllerPort()?.bindNas) return { text: tr("controller.nasNoRoute"), warn: true };
  // The server's sentence for any other reason.
  return { text: reason.message, warn: false };
}

/** A quiet device row, 44 high: glyph · name · its exception in words. */
function DeviceRow(props: { device: () => ControllerDevice }) {
  const device = () => props.device();
  const usable = () => device().connectable && controllerConnecting() === null &&
    (!controllerPort()?.bindNas || (!controllerBusy() && !device().unavailable));
  return (
    <View
      role="button"
      accessibilityLabel={`controller-connect-${device().deviceId}`}
      accessibilityState={{ disabled: !usable() }}
      onPress={usable() ? () => {
        const selected = device();
        void connectControllerDevice(selected).then(result => {
          if (controllerPort()?.bindNas && result === "connected") pushToast(tr("controller.nasConnected", { name: selected.name }), "success");
        });
      } : undefined}
      style={{
        minHeight: layout.touchTarget,
        paddingHorizontal: space.sm,
        flexDirection: "row",
        alignItems: "center",
        gap: space.md,
        borderRadius: radii.md,
        cursor: usable() ? "pointer" : "default",
        userSelect: "none",
        ...pressTransition(motionTiming.hover),
      }}
      hoverStyle={usable() ? { backgroundColor: palette().panelHover } : undefined}
      activeStyle={usable() ? tactileActiveStyle(0.985) : undefined}
      focusVisibleStyle={usable() ? focusRingStyle() : undefined}
    >
      <DeviceGlyph kind={device().kind ?? "laptop"} size={16} />
      <Text
        style={{
          ...textStyle("body"),
          flex: 1,
          minWidth: 0,
          numberOfLines: 1,
          textOverflow: "ellipsis",
        }}
      >
        {device().name}
      </Text>
      <If when={deviceStatus(device()).text}>
        {text => (
          <Text
            style={{
              ...textStyle("caption", {
                color: deviceStatus(device()).warn ? palette().warning : palette().textMuted,
                tabular: true,
              }),
              flexShrink: 1,
              numberOfLines: 1,
              textOverflow: "ellipsis",
            }}
          >
            {text()}
          </Text>
        )}
      </If>
      <If when={controllerConnecting() === device().deviceId}>
        <BrandSpinner variant="matrix" size={space.md} />
      </If>
      <If when={device().connectable && controllerConnecting() !== device().deviceId}>
        <Icon name="chevron-right" size={space.md} color={palette().textMuted} />
      </If>
    </View>
  );
}

/** Nothing could open: the reason, Try again, and the account's devices below. */
function NoneStep() {
  const all = signal(false);
  return (
    <View accessibilityLabel="controller-devices" style={{ width: "100%", maxWidth: layout.signInWidth, gap: space.xxl }}>
      {controllerPort()?.bindNas ? (
        <View style={{ gap: space.md }}>
          <NasBrand />
          <View style={{ padding: space.md, gap: space.xs, borderRadius: radii.md, borderWidth: 1, borderColor: palette().border }}>
            <If when={controllerAccount()?.nasOrigin}>
              {origin => (
                <View style={{ gap: space.xs }}>
                  <Text style={textStyle("caption")}>{tr("signin.joinServerAddress")}</Text>
                  <Text accessibilityLabel="controller-nas-origin" style={textStyle("body")}>{origin()}</Text>
                </View>
              )}
            </If>
            <If when={controllerAccount()?.deviceName}>
              {name => (
                <View style={{ gap: space.xs }}>
                  <Text style={textStyle("caption")}>{tr("devices.thisMachine")}</Text>
                  <Text accessibilityLabel="controller-nas-device-name" style={textStyle("body")}>{name()}</Text>
                </View>
              )}
            </If>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: space.sm }}>
            <Text style={textStyle("sectionTitle")}>{tr("controller.nasGroup")}</Text>
            <Button label={tr("common.refresh")} accessibilityLabel="controller-nas-refresh" variant="secondary"
              loading={controllerBusy()} disabled={nasTransitionPending()} onPress={() => void refreshControllerDevices()} />
          </View>
          <If when={controllerFailure()}>
            {reason => <Text style={textStyle("body", { color: palette().danger })}>
              {reason().code === "signed_out" ? tr("controller.nasExpired") : nasFailureText(reason())}
            </Text>}
          </If>
          <If when={controllerDevices() === null && !controllerFailure()}><Text>{tr("common.loading")}</Text></If>
          <Button label={tr("controller.nasAll")} variant="secondary" onPress={() => all.set(!all())} />
          <If when={all()}>{() => <NasDirectory />}</If>
          <If when={controllerDevices() !== null && controllerTargets().length === 0 && !controllerFailure()}>
            <Text style={textStyle("body")}>{tr("controller.nasEmpty")}</Text>
          </If>
        </View>
      ) : (
        <EmptyStateCard
          icon="monitor"
          title={tr("launcher.noneTitle")}
          subtitle={controllerFailure() ? failureText(controllerFailure()!) : tr("launcher.noneBody")}
          actionLabel={tr("launcher.tryAgain")}
          onAction={() => {
            if (!controllerBusy()) void startController();
          }}
          style={{ paddingVertical: 0, paddingHorizontal: 0 }}
        />
      )}
      <If when={controllerTargets().length > 0}>
        <View style={{ gap: space.xs }}>
          <Each of={controllerTargets()} key={device => device.deviceId}>
            {device => <DeviceRow device={device} />}
          </Each>
        </View>
      </If>
    </View>
  );
}

function OpeningStep(props: { label: string; accessibilityLabel: string }) {
  return (
    <View accessibilityLabel={props.accessibilityLabel} style={{ alignItems: "center", gap: space.md }}>
      <If when={!!controllerPort()?.bindNas}>{() => <NasBrand />}</If>
      <BrandSpinner variant="matrix" size={OPENING_SPINNER} />
      <Text style={textStyle("label", { color: palette().textSecondary })}>{props.label}</Text>
    </View>
  );
}

/** Footer of every launcher step: lock + "End-to-end encrypted" · "Sign out". */
function Footer() {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "center",
        gap: space.sm,
        paddingTop: space.lg,
        paddingBottom: space.x3l,
      }}
    >
      <Icon name="lock" size={space.md} color={palette().textMuted} />
      <Text style={textStyle("caption")}>{tr("launcher.encrypted")}</Text>
      <If when={controllerAccount() ? "1" : ""}>
        <Text style={textStyle("caption")}>·</Text>
        <View
          role="button"
          hitSlop={touchSlop(controlHeight.xs)}
          accessibilityLabel="controller-sign-out"
          accessibilityState={{ disabled: nasTransitionPending() }}
          onPress={nasTransitionPending() ? undefined : () => void signOutController()}
          style={{
            minHeight: controlHeight.xs,
            paddingHorizontal: space.xs,
            borderRadius: radii.xs,
            justifyContent: "center",
            cursor: "pointer",
            userSelect: "none",
            ...pressTransition(motionTiming.hover),
          }}
          hoverStyle={{ backgroundColor: palette().panelHover }}
          activeStyle={tactileActiveStyle(0.97)}
          focusVisibleStyle={focusRingStyle()}
        >
          <Text style={textStyle("caption", { color: palette().textSecondary })} hoverStyle={{ color: palette().text }}>
            {tr("launcher.signOut")}
          </Text>
        </View>
      </If>
    </View>
  );
}

function Launcher() {
  const nas = !!controllerPort()?.bindNas;
  const signingIn = () => controllerPhase() === "email" || controllerPhase() === "code" || controllerPhase() === "github";
  const topShare = () => (signingIn() || controllerPhase() === "devices" ? SIGN_IN_TOP_SHARE : OPENING_TOP_SHARE);
  return (
    <Scroll
      wheelLineHeight={desktopWheelLineHeight()}
      smoothWheel
      onLayout={event => {
        const { width, height } = event.bounds.size;
        if (width > 0) {
          const compact = usesPhoneLayout(width, height);
          phone.set(compact);
          compactLayout.set(compact);
        }
      }}
      style={{
        flex: 1,
        minHeight: 0,
        backgroundColor: palette().canvas,
        paddingTop: safeArea().top,
        // HarmonyOS extends the launcher behind the navigation area, so its scroll content owns the inset instead.
        paddingBottom: platform.name === "harmonyos" ? 0 : Math.max(safeArea().bottom, nas || phone() ? keyboardFrame().height : 0),
        paddingLeft: safeArea().left,
        paddingRight: safeArea().right,
      }}
      contentStyle={{
        // Scroll through the navigation area, with enough travel to expose the footer.
        paddingBottom: platform.name === "harmonyos" ? Math.max(safeArea().bottom, phone() ? keyboardFrame().height : 0) : 0,
        flexGrow: 1,
        flexDirection: "column",
        alignItems: "stretch",
        paddingHorizontal: phone() ? space.xxl : layout.pageGutter,
      }}
    >
      <If
        when={(nas || phone()) && signingIn()}
        else={<View style={{ flexGrow: topShare(), flexShrink: 1, minHeight: space.x3l }} />}
      >
        <View style={{ height: keyboardFrame().height > 0 ? space.md : nas ? space.x3l : PHONE_SIGN_IN_TOP, flexShrink: 1 }} />
      </If>
      <View style={{ alignItems: "center", width: "100%" }}>
        <If when={controllerPhase() === "starting"}>
          {() => <OpeningStep label={tr("launcher.checking")} accessibilityLabel="controller-starting" />}
        </If>
        <If when={controllerPhase() === "opening"}>
          {() => <OpeningStep label={tr("launcher.opening")} accessibilityLabel="controller-opening" />}
        </If>
        <If when={signingIn()}>{() => <SignInStep />}</If>
        <If when={controllerPhase() === "devices"}>{() => <NoneStep />}</If>
      </View>
      <View style={{ flexGrow: 100 - topShare(), flexShrink: 1, minHeight: space.x3l }} />
      <Footer />
    </Scroll>
  );
}

/**
 * The controller entry: the launcher steps until a device is connected, then
 * `children` (the UI) filling the page.
 */
export function ControllerShell(props: { children: () => JSX.Element }) {
  if (controllerPort()?.bindNas) effect(refreshDeviceLocale);
  void startController();
  if (controllerPort()?.bindNas) {
    effect(() => {
      const phase = controllerPhase();
      if (lifecycle() !== "active" || (phase !== "devices" && phase !== "connected")) return;
      const state = connectionState();
      untracked(() => {
        if (phase === "connected" || controllerDevices()) void syncNasDirectory();
      });
      const timer = setInterval(() => void syncNasDirectory(), state === "reconnecting" ? 3000 : 15000);
      return () => clearInterval(timer);
    });
  }
  effect(() => {
    const challenge = controllerChallenge();
    untracked(() => resendAt.set(challenge ? Date.now() + challenge.retryAfterSeconds * 1000 : null));
  });
  let wasDisconnected = false;
  effect(() => {
    const phase = controllerPhase();
    const state = connectionState();
    if (phase !== "connected") {
      wasDisconnected = false;
      return;
    }
    if (state === "reconnecting" || state === "failed") {
      wasDisconnected = true;
      return;
    }
    if (state === "connected" && wasDisconnected) {
      wasDisconnected = false;
      untracked(() => void checkControllerUiUpdate());
    }
  });
  // Re-check for a newer fleet UI bundle only when an online device joins or changes version,
  // not on routine session/workspace digest ticks.
  let lastOnlineVersions = "";
  effect(() => {
    if (controllerPhase() !== "connected") {
      lastOnlineVersions = "";
      return;
    }
    const signature = fleetDevices()
      .filter(device => device.state === "online")
      .map(device => `${device.deviceId}@${device.version ?? ""}`)
      .sort()
      .join(",");
    if (!signature) return;
    if (!lastOnlineVersions) {
      lastOnlineVersions = signature;
      return;
    }
    if (signature !== lastOnlineVersions) {
      lastOnlineVersions = signature;
      untracked(() => scheduleControllerUiUpdateCheck());
    }
  });
  return (
    <View
      style={{
        flex: 1,
        minHeight: 0,
        backgroundColor: palette().canvas,
      }}
    >
      <If when={controllerPhase() === "connected"}>
        {() => (
          <View accessibilityLabel="controller-studio" style={{ flex: 1, minHeight: 0 }}>
            {props.children()}
            <If when={!!controllerPort()?.bindNas && (connectionState() === "failed" || connectionState() === "reconnecting")}>
              {() => (
                <View style={{
                  gap: space.sm,
                  paddingLeft: safeArea().left + space.md,
                  paddingRight: safeArea().right + space.md,
                  paddingBottom: Math.max(safeArea().bottom, keyboardFrame().height),
                }}>
                  <Text style={textStyle("body", { color: palette().warning })}>
                    {connectionState() === "reconnecting" ? tr("shell.backend.reconnecting") : tr("controller.nasDisconnected")}
                  </Text>
                  <Button label={tr("controller.nasSwitch")} accessibilityLabel="controller-nas-switch"
                    variant="secondary" onPress={() => void leaveControllerDevice()} />
                </View>
              )}
            </If>
          </View>
        )}
      </If>
      <If when={controllerPhase() !== "connected"}>
        {() => (
          <>
            <Launcher />
            <If when={!controllerPort()?.bindNas}>{() => <RemoteDisclaimerModal />}</If>
          </>
        )}
      </If>
    </View>
  );
}
