// Shared device-scope & host-locality helpers.
//
// Determines whether a command or workspace runs on this client machine vs
// on a remote fleet peer or through a browser/phone controller.

import { entryDeviceId, fleetActive, windowShellId } from "../bridge";
import { controllerPort } from "../controller/controllerPort";
import { fleetDeviceById } from "../fleetStore";
import { tr } from "../i18n";
import { deviceContext } from "../state";

/**
 * True when this client is a native desktop shell talking to its own in-process
 * backend (not a browser/phone controller and not scoped to a remote peer).
 */
export function isDeviceOnThisMachine(targetDeviceId?: string | null): boolean {
  if (controllerPort() !== null) return false;
  const shellId = windowShellId();
  if (shellId !== "nsh-desktop" && shellId !== "host-page") return false;
  if (!fleetActive()) return true;
  const effective = targetDeviceId !== undefined ? (targetDeviceId ?? "") : deviceContext();
  if (!effective) return true;
  const entry = entryDeviceId();
  if (entry && effective === entry) return true;
  if (fleetDeviceById(effective)?.isClientDevice === true) return true;
  return !entry;
}

/** True when the target device (default: current `deviceContext()`) is remote to this client. */
export function isRemotePeerContext(targetDeviceId?: string | null): boolean {
  return !isDeviceOnThisMachine(targetDeviceId);
}

/** True when desktop-only native window/explorer shells are available on this client. */
export function isDesktopLocalShell(): boolean {
  if (controllerPort() !== null) return false;
  const shellId = windowShellId();
  return shellId === "nsh-desktop" || shellId === "host-page";
}

/**
 * Whether to call a device "this device". The host flags its own row
 * (`isClientDevice`) for every viewer, but only its native desktop window runs
 * on that machine: in a browser or on a phone the row is just another device.
 */
export function isViewerMachine(isClientDevice: boolean): boolean {
  return isClientDevice && isDesktopLocalShell();
}

/** Stands in for the name of the connected host while none is known. */
export function unnamedHostLabel(): string {
  return tr(isDesktopLocalShell() ? "device.thisDevice" : "device.connectedDevice");
}

/** {@link unnamedHostLabel} inside a sentence. */
export function unnamedHostInline(): string {
  return tr(isDesktopLocalShell() ? "cards.thisDevice" : "device.connectedDeviceInline");
}

/** Name the runtime whose directories are being shown to another client. */
export function deviceSubtitle(deviceId: string): string | undefined {
  if (isDeviceOnThisMachine(deviceId)) return undefined;
  const device = fleetActive() ? fleetDeviceById(deviceId)?.name : undefined;
  return tr("ssh.deviceWorkspaceSubtitle", { device: device || tr("device.connectedDeviceInline") });
}

/** Stable device-scope prefix for per-device store caches and watch keys. */
export function currentDeviceScopeKey(): string {
  return deviceContext() || "local";
}
