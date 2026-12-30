import { Storage, effect, signal, windowSize } from "nsh";
import { windowShellId } from "../../../bridge";
import { nasInventory } from "../../../controller/controllerStore";
import { usageEnabled } from "../../shared/usage/store";

export const capsulePreferenceKeys = ["inlineUsageEnabled", "usageMotionEnabled", "providerUsageEnabled"] as const;
type Preference = typeof capsulePreferenceKeys[number];
const prefix = "openbitfun.nsh.jbots.usage-capsules.v1.";
const preferences = signal<Record<Preference, boolean>>({ inlineUsageEnabled: true, usageMotionEnabled: true, providerUsageEnabled: true });
const ready = signal(false);
export const capsuleSaveFailed = signal(false);
let loading: Promise<void> | undefined;
const writes: Partial<Record<Preference, Promise<void>>> = {};
const pendingWrites = new Set<Preference>();

export function desktopCapsulesAvailable(): boolean {
  if (!usageEnabled()) return false;
  if (windowShellId() !== "mobile") return windowShellId() === "nsh-desktop";
  const inventory = nasInventory();
  const kind = inventory?.devices.find(row => row.deviceId === inventory.account.deviceId)?.formFactor;
  if (kind) return kind === "tablet";
  // The inventory may not yet be loaded. A landscape phone is still a phone.
  const { width, height } = windowSize();
  return Math.min(width, height) >= 600;
}
export const capsulePreferencesReady = () => ready();
export const capsulePreference = (key: Preference) => preferences()[key];
export const inlineCapsules = () => desktopCapsulesAvailable() && ready() && capsulePreference("inlineUsageEnabled");

export function watchCapsulePreferences(): void {
  effect(() => {
    if (!desktopCapsulesAvailable()) return;
    loading ??= Promise.all(capsulePreferenceKeys.map(async key => [key, await Storage.getItem(prefix + key).catch(() => null)] as const))
      .then(entries => {
        preferences.update(current => {
          const next = { ...current };
          for (const [key, value] of entries) if (value === "true" || value === "false") next[key] = value === "true";
          return next;
        });
        ready.set(true);
      });
  });
}

export function setCapsulePreference(key: Preference, value: boolean): void {
  if (!ready()) return;
  preferences.update(current => ({ ...current, [key]: value }));
  writes[key] = (writes[key] ?? Promise.resolve()).then(async () => {
    try {
      await Storage.setItem(prefix + key, String(value));
      pendingWrites.delete(key);
    } catch {
      pendingWrites.add(key);
    }
    capsuleSaveFailed.set(pendingWrites.size > 0);
  });
}
