// The viewer owns remote input. On iOS a native field owns local IME focus:
// focusing a WebView textarea from a posted message need not raise the keyboard.
import { cleanup, keyboardFrame, platform, safeArea, signal, Text, View, windowSize, type ViewRef } from "nsh";
import { Input } from "nsh/base";
import { tr } from "../i18n";
import type { ViewerCommand } from "../remoteDesktopStore";
import { palette, radii, space, textStyle, uiFontWeight } from "../theme";
import { Icon } from "./icons";

export const installKeyboardDock = `(() => {
  const keys = document.getElementById('keys');
  const sink = document.getElementById('key-sink');
  if (!keys?.querySelector('#key-strip') || !sink ||
      !document.getElementById('keyboard-launcher') || !window.nsh?.postMessage) return;
  if (!sink.dataset.nativeIme) {
    sink.dataset.nativeIme = '1';
    // Remember a position in the full viewer, including any user zoom.
    document.getElementById('screens')?.addEventListener('pointerup', event => {
      const cursor = document.getElementById('tp-cursor');
      const trackpad = cursor && !cursor.classList.contains('hidden');
      // A direct touch in the margins never reaches the remote desktop.
      // Trackpad gestures can start there and still move the remote pointer.
      if (!trackpad) {
        const rect = document.getElementById('screen')?.getBoundingClientRect();
        if (!rect || event.clientX < rect.left || event.clientX > rect.right ||
            event.clientY < rect.top || event.clientY > rect.bottom) return;
      }
      const y = trackpad ? cursor.getBoundingClientRect().top : event.clientY;
      window.nsh.postMessage(JSON.stringify({ type: 'keyboardAnchor', port: location.port,
        y: Math.min(1, Math.max(0, y / window.innerHeight)) }));
    });
    window.addEventListener('message', event => {
      if (event.source === null
          ? event.isTrusted || event.origin !== ''
          : event.source !== window || event.origin !== location.origin) return;
      if (typeof event.data !== 'string') return;
      let message;
      try { message = JSON.parse(event.data); } catch { return; }
      if (message?.type !== 'keyboardText' || typeof message.text !== 'string') return;
      sink.value = message.text;
      sink.dispatchEvent(new Event('input', { bubbles: true }));
    });
  }
  keys.style.setProperty('display', 'none', 'important');
  document.getElementById('keyboard-launcher').style.setProperty('display', 'none', 'important');
  window.nsh.postMessage(JSON.stringify({ type: 'keyboardDock', port: location.port }));
})()`;

export type KeyboardMode = "ime" | "computer";
type Send = (message: ViewerCommand) => void;
const modifiers = ["ControlLeft", "ShiftLeft", "AltLeft", "MetaLeft"] as const;
type Modifier = typeof modifiers[number];
const labels: Record<string, string> = {
  ControlLeft: "Ctrl", ShiftLeft: "Shift", AltLeft: "Alt", MetaLeft: "Win",
  Escape: "Esc", Backspace: "⌫", Delete: "Del", PageUp: "PgUp", PageDown: "PgDn",
  ArrowLeft: "←", ArrowUp: "↑", ArrowDown: "↓", ArrowRight: "→",
};
const punctuation: Record<string, string> = {
  Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\",
  Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/", Backquote: "`",
};
const shifted: Record<string, string> = {
  Digit1: "!", Digit2: "@", Digit3: "#", Digit4: "$", Digit5: "%", Digit6: "^", Digit7: "&", Digit8: "*", Digit9: "(", Digit0: ")",
  Minus: "_", Equal: "+", BracketLeft: "{", BracketRight: "}", Backslash: "|",
  Semicolon: ":", Quote: '"', Comma: "<", Period: ">", Slash: "?", Backquote: "~",
};
const keyNames: Record<string, string> = {
  ControlLeft: "Control", ShiftLeft: "Shift", AltLeft: "Alt", MetaLeft: "Meta", Space: " ",
};
const legend = (code: string) => labels[code] ?? punctuation[code] ?? code.replace(/^(Key|Digit)/, "");
function keyValue(code: string, shift: boolean): string {
  if (shift && shifted[code]) return shifted[code];
  if (code.startsWith("Key")) return shift ? legend(code) : legend(code).toLowerCase();
  if (code.startsWith("Digit")) return legend(code);
  return keyNames[code] ?? punctuation[code] ?? code;
}
const letters = (line: string) => [...line].map(letter => "Key" + letter);
const typing = [
  [..."1234567890"].map(digit => "Digit" + digit),
  letters("QWERTYUIOP"),
  [...letters("ASDFGHJKL"), "Backspace"],
  [...letters("ZXCVBNM"), "Space", "Enter"],
];
const navigation = [
  ["Escape", "F1", "F2", "F3", "F4", "F5", "F6"],
  ["Tab", "F7", "F8", "F9", "F10", "F11", "F12"],
  ["Backquote", "Minus", "Equal", "BracketLeft", "BracketRight", "Backslash", "Semicolon", "Quote", "Comma", "Period", "Slash"],
  ["Home", "End", "PageUp", "PageDown", "ArrowLeft", "ArrowUp", "ArrowDown", "ArrowRight", "Delete"],
];

// A selected modifier is local until a key is tapped. Even in combination
// mode each tap is a complete chord, so no remote key stays down between taps.
export function sendKeyboardChord(send: Send, selected: readonly Modifier[], code: string) {
  const held = new Set<string>();
  function key(keyCode: string, down: boolean) {
    if (down) held.add(keyCode);
    else held.delete(keyCode);
    send({
      type: "hardwareKey", down, code: keyCode, repeat: false,
      key: keyValue(keyCode, held.has("ShiftLeft")),
      ctrlKey: held.has("ControlLeft"), shiftKey: held.has("ShiftLeft"),
      altKey: held.has("AltLeft"), metaKey: held.has("MetaLeft"),
    });
  }
  for (const mod of selected) key(mod, true);
  key(code, true);
  key(code, false);
  for (let i = selected.length - 1; i >= 0; --i) key(selected[i]!, false);
}

// Keep one invisible character so deleting at the start also produces an edit.
// iOS reports marked text in onChange too, then the final edit before composition ends.
function PhoneInput(props: { send: Send; inputRef: (node: ViewRef) => void }) {
  const anchor = "\u200b";
  const value = signal(anchor);
  const composing = signal(false);
  let reset: ReturnType<typeof setTimeout> | undefined;
  let sent = anchor;
  cleanup(() => clearTimeout(reset));
  function commit() {
    const current = value();
    if (composing() || current === sent) return;
    if (current === "" || sent.startsWith(current)) sendKeyboardChord(props.send, [], "Backspace");
    else {
      const text = current.startsWith(sent) ? current.slice(sent.length) : current.replace(anchor, "");
      if (text) props.send({ type: "keyboardText", text });
    }
    sent = current;
    // Let NSH commit the edit first. Resetting in the same render leaves the
    // old text in the native field, so subsequent edits can repeat it.
    clearTimeout(reset);
    reset = setTimeout(() => {
      if (composing()) return;
      sent = anchor;
      value.set(anchor);
    }, 0);
  }
  // Keep a focusable native editor without taking space from the desktop.
  return (
    <Input testID="rd-ime-input" accessibilityLabel={tr("remoteDesktop.ime")} ref={props.inputRef}
      value={value()} autoFocus autoCapitalize="none" autoCorrect={false} autoComplete="off"
      submitBehavior="submit" onSubmit={() => { if (!composing()) sendKeyboardChord(props.send, [], "Enter"); }}
      onCompositionChange={e => { composing.set(e.composing); if (!e.composing) commit(); }}
      onChange={e => { value.set(e.value); commit(); }}
      style={{ position: "absolute", width: 1, height: 1, opacity: 0, pointerEvents: "none" }} />
  );
}

export function RemoteDesktopKeyboard(props: {
  mode: KeyboardMode;
  mac: boolean;
  switchMode: (mode: KeyboardMode) => void;
  close: () => void;
  pan: (dy: number) => void;
  send: Send;
}) {
  let input: ViewRef | undefined;
  const functionPage = signal(false);
  let swipeLeft = false;
  let dragY = 0;
  const combo = signal(false);
  const selected = signal<Modifier[]>([]);
  const landscape = () => windowSize().width > windowSize().height;
  const rowHeight = () => landscape() ? Math.max(27, Math.min(42, Math.floor((windowSize().height - safeArea().bottom) * 0.106))) : 46;
  const modeTab = (mode: KeyboardMode) => (
    <View role="tab" testID={"rd-tab-" + mode} focusable={false}
      accessibilityState={{ selected: props.mode === mode }}
      onPress={() => {
        if (props.mode === "ime" && mode === "ime" && platform.os === "ios") {
          input?.focus();
          return;
        }
        if (props.mode === mode && (mode === "computer" || keyboardFrame().height > 0)) return;
        selected.set([]);
        functionPage.set(false);
        combo.set(false);
        props.switchMode(mode);
      }}
      style={{ flex: 1, height: "100%", alignItems: "center", justifyContent: "center" }}>
      <Text style={{ ...textStyle("label", { color: props.mode === mode ? palette().accent : palette().textSecondary }),
        fontWeight: uiFontWeight("600") }}>
        {tr(mode === "ime" ? "remoteDesktop.ime" : "remoteDesktop.computerKeyboard")}
      </Text>
      <If when={props.mode === mode}>
        <View style={{ position: "absolute", bottom: 0, width: 36, height: 3, borderRadius: radii.pill, backgroundColor: palette().accent }} />
      </If>
    </View>
  );
  function cap(code: string, label: () => string, tap: () => void, active?: () => boolean, weight = 1) {
    return (
      <View testID={"rd-keycap-" + code} role="button" accessibilityLabel={code === "Backspace" || code.startsWith("Arrow") ? code : label()}
        accessibilityState={active ? { pressed: active() } : undefined}
        focusable={false} onPress={tap}
        style={{ flex: weight, minWidth: 0, alignItems: "center", justifyContent: "center",
          borderRadius: radii.sm, backgroundColor: active?.() ? palette().actionSolid : palette().surfaceElevated }}
        activeStyle={{ backgroundColor: palette().accentSoft }}>
        <Text style={{ ...textStyle("label", { color: active?.() ? palette().actionSolidFg : palette().text }),
          fontSize: label().length > 3 ? 12 : 15, numberOfLines: 1, fontWeight: uiFontWeight("500") }}>
          {label()}
        </Text>
      </View>
    );
  }
  const rows = (layout: string[][]) => layout.map(row => (
    <View style={{ flexDirection: "row", height: rowHeight(), gap: space.xs }}>
      {row.map(code => cap(code, () => selected().includes("ShiftLeft") ? shifted[code] ?? legend(code) : legend(code), () => {
        sendKeyboardChord(props.send, selected(), code);
        if (!combo()) selected.set([]);
      }, undefined, code === "Space" || code === "Enter" ? 1.6 : 1))}
    </View>
  ));
  return (
    <View testID="rd-keyboard-dock" style={{ flexShrink: 0, backgroundColor: palette().surfaceTertiary,
      paddingLeft: Math.max(safeArea().left, space.xs), paddingRight: Math.max(safeArea().right, space.xs),
      borderTopWidth: 1, borderTopColor: palette().borderSubtle }}>
      <If when={platform.os === "ios" && props.mode === "ime"}>
        <PhoneInput inputRef={node => { input = node; }} send={props.send} />
      </If>
      <View testID="rd-keyboard-handle"
        onMoveShouldSetResponderCapture={(_, g) => Math.abs(g.dy) > 5 && Math.abs(g.dy) > Math.abs(g.dx)}
        onResponderGrant={e => { dragY = e.pageY; }}
        onResponderMove={e => { props.pan(e.pageY - dragY); dragY = e.pageY; }}
        style={{ flexDirection: "row", alignItems: "center", height: landscape() ? 38 : 44 }}>
        <View style={{ width: 48, height: "100%" }}>
          <If when={props.mode === "computer"}>
            <View testID="rd-keyboard-page" role="button" focusable={false} onPress={() => functionPage.update(v => !v)}
              style={{ flex: 1, justifyContent: "center", alignItems: "center" }}>
              <Text style={textStyle("label", { color: palette().accent })}>{functionPage() ? "ABC" : "Fn"}</Text>
            </View>
          </If>
        </View>
        {modeTab("ime")}
        {modeTab("computer")}
        <View testID="rd-keyboard-close" role="button" accessibilityLabel={tr("common.close")} focusable={false}
          onPress={props.close} style={{ width: 48, height: "100%", alignItems: "center", justifyContent: "center" }}>
          <Icon name="close" size={19} color={palette().text} />
        </View>
      </View>
      <If when={props.mode === "computer"}>
        <View testID="rd-keyboard-grid" style={{ gap: space.xs, paddingVertical: space.xs }}
          onMoveShouldSetResponderCapture={(_, gesture) => {
            if (Math.abs(gesture.dx) < 24 || Math.abs(gesture.dx) < 2 * Math.abs(gesture.dy)) return false;
            swipeLeft = gesture.dx < 0;
            return true;
          }}
          onResponderRelease={() => functionPage.set(swipeLeft)}>
          <View style={{ flexDirection: "row", height: rowHeight(), gap: space.xs }}>
            {cap("combo", () => tr("remoteDesktop.combo"), () => combo.update(v => !v), combo, 1.4)}
            {modifiers.map(mod => cap(mod,
              () => props.mac && mod === "MetaLeft" ? "⌘" : props.mac && mod === "AltLeft" ? "⌥" : legend(mod),
              () => selected.update(keys => keys.includes(mod) ? keys.filter(k => k !== mod) : [...keys, mod]),
              () => selected().includes(mod)))}
          </View>
          <If when={functionPage()} else={rows(typing)}>{rows(navigation)}</If>
          <View style={{ flexDirection: "row", justifyContent: "center", gap: space.xs }}>
            {[false, true].map(page => <View style={{ width: functionPage() === page ? 16 : 7, height: 3,
              borderRadius: radii.pill, backgroundColor: functionPage() === page ? palette().accent : palette().border }} />)}
          </View>
        </View>
      </If>
    </View>
  );
}
