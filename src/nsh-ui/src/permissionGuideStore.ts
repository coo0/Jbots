// The macOS permission guide: which grants are missing, and following them
// while the user adds the file in System Settings.
//
// The backend (`permission_guide`) owns what is missing, which file macOS wants
// and opening the right list. This store asks again while the guide is open.

import { signal } from "nsh";
import { backendConnection, invokePermissionGuide, localDesktopSettingsAvailable } from "./bridge";
import { fileDragHost } from "./fileDragHost";
import { errorMessageOf } from "./shared/errorUtils";

export type PermissionGuideScope = "remote_desktop" | "accessibility" | "screen_recording";
export type PermissionGuideList = "accessibility" | "screen_recording";

export interface PermissionGuideStep {
  list: PermissionGuideList | string;
  filePath: string;
  fileName: string;
  granted: boolean;
  restartRequired?: boolean;
}

/** Points from the top left of the main display. */
export interface ScreenRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface PermissionGuideStatus {
  steps: PermissionGuideStep[];
  /** Index of the first missing grant, `null` once everything is granted. */
  current: number | null;
  settingsWindow: ScreenRect | null;
}

export interface PermissionGuideWindowHost {
  /** Opens the window or brings it back to the front. */
  show(): void;
  close(): void;
}

interface Guide {
  scope: PermissionGuideScope;
  status: PermissionGuideStatus;
}

/** How long the finished guide stays before it closes. */
const DONE_MS = 1600;
/** Each read starts a short process, so the next one waits for the answer. */
const POLL_MS = 2000;
/** Until System Settings is on the screen, to place the guide beside it soon. */
const POLL_FOR_WINDOW_MS = 600;

/** The open guide. */
export const permissionGuide = signal<Guide | null>(null);
export const permissionGuideError = signal("");
/** What remote desktop needs on this Mac, from the last read of any caller. */
export const remoteDesktopPermissions = signal<PermissionGuideStatus | null>(null);

let windowHost: PermissionGuideWindowHost | null = null;
let run = 0;
let timer: ReturnType<typeof setTimeout> | null = null;
let recheck: (() => void) | null = null;

export function installPermissionGuideWindowHost(next: PermissionGuideWindowHost | null): void {
  windowHost = next;
}

/** Only the native macOS app has the file to drag and System Settings beside it. */
export function permissionGuideAvailable(): boolean {
  return fileDragHost() !== null && localDesktopSettingsAvailable();
}

export function missingPermissions(status: PermissionGuideStatus | null): PermissionGuideStep[] {
  return status?.steps.filter(step => !step.granted) ?? [];
}

export function permissionRestartRequired(status: PermissionGuideStatus): boolean {
  return status.current === null && status.steps.some(step => step.restartRequired === true);
}

async function read(
  connection: ReturnType<typeof backendConnection>,
  scope: PermissionGuideScope,
  openSettings: boolean,
): Promise<PermissionGuideStatus> {
  const status = await invokePermissionGuide<PermissionGuideStatus>(connection, { scope, openSettings });
  if (!Array.isArray(status?.steps)) throw new Error("permission_guide_unsupported");
  const next = { ...status, current: status.current ?? null, settingsWindow: status.settingsWindow ?? null };
  if (scope === "remote_desktop" && connection === backendConnection()) remoteDesktopPermissions.set(next);
  return next;
}

/** Reads the grants without opening anything. */
export function checkPermissions(scope: PermissionGuideScope): Promise<PermissionGuideStatus> {
  return read(backendConnection(), scope, false);
}

/**
 * Opens System Settings at the first missing grant with the guide beside it.
 * Resolves with the first answer; no window opens when nothing is left to do.
 */
export async function startPermissionGuide(
  scope: PermissionGuideScope,
  onStatus?: (status: PermissionGuideStatus) => void,
): Promise<PermissionGuideStatus> {
  if (!permissionGuideAvailable()) throw new Error("permission_guide_unsupported");
  const connection = backendConnection();
  closePermissionGuide();
  const ticket = run;
  const first = await read(connection, scope, true);
  if (ticket !== run) return first;
  onStatus?.(first);
  if (first.current === null && !permissionRestartRequired(first)) return first;

  const current = () => ticket === run;
  const show = (status: PermissionGuideStatus) => permissionGuide.set({ scope, status });
  const schedule = (status: PermissionGuideStatus) => {
    if (status.current === null) {
      // A restart is the user's decision, so the guide waits for it.
      if (!permissionRestartRequired(status)) timer = setTimeout(closePermissionGuide, DONE_MS);
      return;
    }
    timer = setTimeout(() => void poll(), status.settingsWindow ? POLL_MS : POLL_FOR_WINDOW_MS);
  };
  const poll = async () => {
    timer = null;
    const before = permissionGuide()?.status;
    if (!current() || !before) return;
    if (!localDesktopSettingsAvailable() || connection !== backendConnection()) {
      closePermissionGuide();
      return;
    }
    try {
      let next = await read(connection, scope, false);
      if (!current()) return;
      if (next.current !== null && next.current !== before.current) {
        next = await read(connection, scope, true);
        if (!current()) return;
      }
      permissionGuideError.set("");
      show(next);
      onStatus?.(next);
      schedule(next);
    } catch (error) {
      if (!current()) return;
      const message = errorMessageOf(error);
      if (message.includes("remote_control_disabled")) {
        closePermissionGuide();
        return;
      }
      permissionGuideError.set(message);
      schedule(before);
    }
  };
  recheck = () => {
    if (!current() || timer === null || permissionGuide()?.status.current == null) return;
    clearTimeout(timer);
    void poll();
  };
  show(first);
  windowHost?.show();
  schedule(first);
  return first;
}

/** Asks again now, for a file that was just dropped. */
export function recheckPermissions(): void {
  recheck?.();
}

/** Brings the list of the missing grant back after the user closed it. */
export async function reopenPermissionSettings(): Promise<void> {
  const guide = permissionGuide();
  if (!guide) return;
  const ticket = run;
  try {
    const status = await read(backendConnection(), guide.scope, true);
    if (ticket === run && permissionGuide()) permissionGuide.set({ scope: guide.scope, status });
  } catch (error) {
    if (ticket === run) permissionGuideError.set(errorMessageOf(error));
  }
}

export function closePermissionGuide(): void {
  run++;
  recheck = null;
  if (timer !== null) clearTimeout(timer);
  timer = null;
  const open = permissionGuide() !== null;
  permissionGuide.set(null);
  permissionGuideError.set("");
  if (open) windowHost?.close();
}
