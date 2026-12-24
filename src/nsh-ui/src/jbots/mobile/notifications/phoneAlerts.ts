import { effect, lifecycle, signal, Storage, untracked } from "nsh";
import { phoneAlertShell } from "../../../bridge";
import { controllerAccount } from "../../../controller/controllerStore";
import { tr } from "../../../i18n";
import { startPhoneAlertEvents, type PhoneAlertEvent } from "./phoneAlertEvents";
import { openPhoneAlert, startPhoneAlertRoutes } from "./phoneAlertRoute";

const preferencesKey = "jbots.phone.alerts.settings.v1";
const receiptsKey = "jbots.phone.alerts.receipts.v1";
const defaults = {
  enabled: true, sound: true, vibration: true, private: true,
  completed: true, failed: true, permission: true, question: true, connection: false,
};
type Settings = typeof defaults;
type Target = Pick<PhoneAlertEvent, "deviceId" | "workspaceId" | "sessionId">;
interface Receipt extends Target { id: string; key: string; at: number }
interface Banner { title: string; body: string; urgent: boolean; open(): void }
export const phoneBanner = signal<Banner | null>(null);
export const phoneAlertSettings = signal(defaults);
export const phoneAlertPermission = signal("unavailable");
let timer: ReturnType<typeof setTimeout> | undefined;
let owner = "";
let receipts: Receipt[] = [];

export function readAlertSettings(raw: unknown): Settings {
  const settings = { ...defaults };
  if (raw && typeof raw === "object") {
    for (const key of Object.keys(defaults) as (keyof Settings)[]) {
      const value = (raw as Partial<Settings>)[key];
      if (typeof value === "boolean") settings[key] = value;
    }
  }
  return settings;
}

export function alertPresentation(event: PhoneAlertEvent, settings: Settings) {
  const { kind, deviceId, sessionId, eventId } = event;
  const category = kind === "offline" || kind === "online" ? "connection" : kind;
  return {
    enabled: settings.enabled && settings[category],
    key: JSON.stringify([kind, deviceId, sessionId, eventId]),
    title: tr(`phone.alert.${kind}`),
    body: (!settings.private && event.label?.trim().slice(0, 100)) || tr("phone.alert.body"),
    urgent: kind === "permission" || kind === "question" || kind === "failed",
  };
}

export function dismissPhoneBanner(): void {
  if (timer !== undefined) clearTimeout(timer);
  timer = undefined;
  phoneBanner.set(null);
}

function binding(): string {
  const account = controllerAccount();
  return account ? JSON.stringify([account.nasOrigin, account.accountId, account.deviceId]) : "";
}

function unavailable(): void { phoneAlertPermission.set("unavailable"); }
function close(id: string): void { void phoneAlertShell()?.close(id).catch(unavailable); }
function saveReceipts(): Promise<void> {
  return Storage.setItem(receiptsKey, JSON.stringify({ owner, receipts }));
}
function clearVisible(): void {
  dismissPhoneBanner();
  for (const row of receipts) if (row.id) { close(row.id); row.id = ""; }
  void saveReceipts().catch(unavailable);
}

async function permission(ask: boolean): Promise<void> {
  try {
    phoneAlertPermission.set(await phoneAlertShell()?.permission(ask) ?? "unavailable");
  } catch { unavailable(); }
}
export function requestPhoneAlertPermission(): void { void permission(true); }
export function setPhoneAlertSetting(key: keyof Settings, value: boolean): void {
  const settings = { ...phoneAlertSettings(), [key]: value };
  phoneAlertSettings.set(settings);
  void Storage.setItem(preferencesKey, JSON.stringify(settings)).catch(unavailable);
  if (!settings.enabled || (key === "private" && value)) clearVisible();
  if (key === "enabled" && value) requestPhoneAlertPermission();
}

function consume(id: string): void {
  if (!id || !owner || owner !== binding()) return;
  const row = receipts.find(item => item.id === id);
  if (!row) return;
  row.id = "";
  void saveReceipts().catch(unavailable);
  close(id);
  dismissPhoneBanner();
  openPhoneAlert(row);
}

async function deliver(event: PhoneAlertEvent): Promise<void> {
  const shell = phoneAlertShell();
  if (!shell || !owner || owner !== binding()) return;
  const settings = phoneAlertSettings();
  const { enabled, key, urgent, title, body } = alertPresentation(event, settings);
  if (receipts.some(row => row.key === key)) return;
  const { deviceId, sessionId, workspaceId } = event;
  const id = enabled ? `jbots-${Date.now()}-${Math.random().toString(36).slice(2)}` : "";
  // No content, credentials or remote command in either the Intent or local receipts.
  const row = { id, key, at: Date.now(), deviceId, sessionId, workspaceId };
  receipts.unshift(row);
  for (const old of receipts.splice(96)) if (old.id) close(old.id);
  const persisted = saveReceipts().catch(unavailable);
  if (!enabled) return;
  const foreground = lifecycle() === "active";
  if (foreground) {
    dismissPhoneBanner();
    phoneBanner.set({ title, body, urgent, open: () => consume(id) });
    timer = setTimeout(dismissPhoneBanner, urgent ? 10000 : 5500);
    if (!settings.sound && !settings.vibration) return;
  }
  await persisted;
  if (!row.id || !receipts.includes(row) || owner !== binding() || phoneAlertPermission() !== "granted") return;
  if (!await shell.show(id, title, body, settings.sound, settings.vibration, foreground)) unavailable();
  if (!row.id || owner !== binding()) close(id);
}

export function startPhoneAlerts(): () => void {
  const shell = phoneAlertShell();
  if (!shell) return () => {};
  const stopRoutes = startPhoneAlertRoutes();
  let stopped = false;
  let pending = "";
  let ready = false;
  let asked = false;
  const stopPress = shell.onPress(id => {
    if (ready && binding()) consume(id);
    else pending = id;
  });
  function syncBinding(): void {
    const current = binding();
    if (owner && current !== owner) {
      clearVisible();
      receipts = [];
      pending = "";
      void Storage.removeItem(receiptsKey).catch(unavailable);
    }
    owner = current;
    if (!owner) return;
    if (pending) { consume(pending); pending = ""; }
    if (!asked && lifecycle() === "active" && phoneAlertSettings().enabled) {
      asked = true;
      requestPhoneAlertPermission();
    }
  }
  const init = Promise.all([Storage.getItem(preferencesKey), Storage.getItem(receiptsKey)]).then(([prefs, data]) => {
    if (stopped) return;
    if (prefs) phoneAlertSettings.set(readAlertSettings(JSON.parse(prefs)));
    if (data) {
      const saved = JSON.parse(data);
      if (typeof saved?.owner === "string" && Array.isArray(saved.receipts)) {
        // Do not discard a cold-start press before the native vault restores the binding.
        owner = saved.owner;
        receipts = saved.receipts.filter((row: Receipt) => typeof row?.id === "string" &&
          typeof row.deviceId === "string" && typeof row.key === "string").slice(0, 96);
      }
    }
  }).catch(unavailable).then(() => {
    if (stopped) return;
    ready = true;
    if (binding()) syncBinding();
  });
  effect(() => {
    const active = lifecycle() === "active";
    const current = binding();
    untracked(() => {
      if (active) void permission(false);
      if (ready && (current || owner)) syncBinding();
    });
  });
  const stopEvents = startPhoneAlertEvents(event => {
    const source = binding();
    if (source) void init.then(() => {
      if (!stopped && binding() === source) return deliver(event);
    }).catch(unavailable);
  });
  return () => {
    stopped = true;
    stopEvents();
    stopRoutes();
    stopPress();
    dismissPhoneBanner();
  };
}
