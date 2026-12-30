// State and backend actions for the Personal Assistants nursery & Persona Studio.
//
// Assistant workspaces and their persona documents (`IDENTITY.md`, `SOUL.md`,
// `USER.md`) belong to whichever host this surface is currently driving (this
// machine or the active Peer). All file paths join with POSIX separators so
// remote and peer Linux/macOS targets never receive backslashes.

import { batch, computed, signal } from "nsh";
import { backendConnection, entryDeviceId, fleetActive, fleetDeviceContext, invokeCommand, invokeRawCommand, type InvokeCommandOptions } from "./bridge";
import { fleetWorkspaceByKey, refreshFleetNavigator } from "./fleetStore";
import { newSessionHere } from "./deviceTree";
import { contentHash } from "./fileStore";
import { tr } from "./i18n";
import { isCommandUnavailable } from "./hostCommands";

/** The `IDENTITY.md` frontmatter fields the page edits; the host rewrites the document. */
export type IdentityField = "name" | "avatar" | "emoji";
import { formatTimestamp } from "./format";
import { listSessions, setActiveWorkspace, type SessionSummary, type WorkspaceRecord } from "./api";
import {
  activeScene,
  activeWorkspaceId,
  closeWorkspace,
  forgetWorkspaceView,
  insertWorkspaceRecord,
  deviceContext,
  libraryTab,
  loadWorkspaces,
  navigateScene,
  selectSession,
  selectWorkspace,
  startQuickPromptInSession,
  workspaces,
} from "./state";

export const PERSONA_FILES = ["IDENTITY.md", "SOUL.md", "USER.md"] as const;
export type PersonaFileName = (typeof PERSONA_FILES)[number];

export interface AssistantIdentityView {
  name: string;
  creature: string;
  vibe: string;
  avatar: string;
  emoji: string;
}

export interface AssistantWorkspaceView {
  id: string;
  name: string;
  rootPath: string;
  assistantId: string;
  workspaceKind: string;
  description: string;
  lastAccessedText: string;
  identity: AssistantIdentityView;
}

export const assistants = signal<AssistantWorkspaceView[]>([]);
export const assistantCatalogDevice = signal<string | null>(null);
export const primaryAssistantId = signal<string | null>(null);
export const selectedAssistantId = signal<string | null>(null);
export const assistantsLoading = signal(false);
export const assistantsBusy = signal(false);
export const assistantsError = signal("");
export const assistantsNotice = signal("");
export const confirmingAssistantAction = signal<{ id: string; kind: "reset" | "delete" } | null>(
  null,
);

export const activePersonaFile = signal<PersonaFileName>("IDENTITY.md");
export const personaDraft = signal("");
export const personaOriginal = signal("");
export const personaLoading = signal(false);
export const personaSaving = signal(false);
export const personaPreview = signal(false);
export const personaError = signal("");
export const personaNotice = signal("");
const pendingPersonaReset = signal<{ device: string; id: string; rootPath: string } | null>(null);
export const personaReloadToken = signal(0);
export const assistantQuickPrompt = signal("");
export const assistantQuickSending = signal(false);
export const newAssistantModalOpen = signal(false);
export const newAssistantNameInput = signal("");

export const selectedAssistant = computed<AssistantWorkspaceView | null>(
  () => assistants().find(item => item.id === selectedAssistantId()) ?? null,
);

export const selectedAssistantRoot = computed<string>(
  () => selectedAssistant()?.rootPath ?? "",
);

export const personaDirty = computed(() => personaDraft() !== personaOriginal());

let assistantsScopeSynced = false;
let listTicket = 0;
// The catalog can still refresh after navigation, but it no longer gets to
// decide which assistant opens. Even opening the preselected row counts.
let assistantNavigation = 0;
let fileReadTicket = 0;
let chatTicket = 0;

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function readString(record: Record<string, unknown>, keys: string[]): string {
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return "";
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function parseTimestampMs(raw: unknown): number | undefined {
  if (typeof raw === "number" && Number.isFinite(raw) && raw > 0) {
    return raw > 1e12 ? raw : raw * 1000;
  }
  if (typeof raw === "string" && raw.trim()) {
    const numeric = Number(raw);
    if (Number.isFinite(numeric) && numeric > 0) {
      return numeric > 1e12 ? numeric : numeric * 1000;
    }
    const parsed = Date.parse(raw);
    if (Number.isFinite(parsed)) return parsed;
  }
  return undefined;
}

function isMissingFileError(error: unknown): boolean {
  const message = errorMessage(error);
  return /does not exist|no such file|not found|no fixture content|enoent/i.test(message);
}

/** Joins an assistant workspace root and persona filename with POSIX slashes only. */
export function joinPersonaFilePath(rootPath: string, fileName: PersonaFileName): string {
  const normalized = rootPath.replace(/\\/g, "/");
  if (normalized === "/") return `/${fileName}`;
  const trimmed = normalized.replace(/\/+$/, "");
  return trimmed ? `${trimmed}/${fileName}` : fileName;
}

function mapAssistant(raw: unknown, index: number): AssistantWorkspaceView {
  const rec = asRecord(raw);
  const identityRaw = asRecord(rec.identity);
  const id = readString(rec, ["id", "workspaceId", "workspace_id"]) || `assistant-${index + 1}`;
  const identityName = readString(identityRaw, ["name"]);
  const assistantId = readString(rec, ["assistantId", "assistant_id"]);
  const name = readString(rec, ["name"]) || identityName || assistantId || id;
  const rootPath = readString(rec, ["rootPath", "root_path"]);
  const workspaceKind = readString(rec, ["workspaceKind", "workspace_kind"]) || "assistant";
  const lastAccessedMs = parseTimestampMs(rec.lastAccessed ?? rec.last_accessed);

  return {
    id,
    name,
    rootPath,
    assistantId,
    workspaceKind,
    description: readString(rec, ["description"]) || readString(identityRaw, ["vibe", "creature"]),
    lastAccessedText: lastAccessedMs ? formatTimestamp(lastAccessedMs) : "",
    identity: {
      name: identityName || name,
      creature: readString(identityRaw, ["creature"]),
      vibe: readString(identityRaw, ["vibe"]),
      avatar: readString(identityRaw, ["avatar"]),
      emoji: readString(identityRaw, ["emoji"]),
    },
  };
}

function ensureAssistantInWorkspaces(assistant: AssistantWorkspaceView): void {
  if (!workspaces().some(item => item.id === assistant.id)) {
    workspaces.update(current =>
      insertWorkspaceRecord(current, {
        id: assistant.id,
        name: assistant.name,
        rootPath: assistant.rootPath,
        workspaceKind: assistant.workspaceKind || "assistant",
        identity: { avatar: assistant.identity.avatar },
      }),
    );
  }
}

/** Only a creation requests a detail page. Background refreshes keep the current selection. */
export async function loadAssistants(createdId?: string): Promise<void> {
  const ticket = ++listTicket;
  const device = deviceContext();
  batch(() => {
    assistantsLoading.set(true);
    assistantsError.set("");
    // Rows belong to a device. Never offer the previous device's actions
    // while waiting for the next catalog, even if the IDs happen to match.
    if (assistantCatalogDevice() !== device) {
      openAssistantGallery();
      assistants.set([]);
      primaryAssistantId.set(null);
      applyAssistantSelection(null);
      assistantCatalogDevice.set(null);
      assistantsNotice.set("");
    } else if (createdId) {
      cancelAssistantSetup();
    }
  });
  const navigation = assistantNavigation;

  try {
    const [listRes, primaryRes] = await Promise.allSettled([
      invokeRawCommand<Array<Record<string, unknown>>>("get_assistant_workspaces", {}),
      invokeCommand<Record<string, unknown> | null>("get_primary_assistant_workspace", {}),
    ]);

    if (ticket !== listTicket || device !== deviceContext()) return;

    if (listRes.status === "rejected") {
      if (navigation !== assistantNavigation) return;
      assistants.set([]);
      primaryAssistantId.set(null);
      applyAssistantSelection(null);
      assistantsError.set(errorMessage(listRes.reason));
      return;
    }

    const mapped = (Array.isArray(listRes.value) ? listRes.value : []).map((item, index) =>
      mapAssistant(item, index),
    );
    const currentSelected = selectedAssistantId();
    const currentStillListed = currentSelected && mapped.some(item => item.id === currentSelected);
    if (navigation !== assistantNavigation && currentSelected && !currentStillListed) return;

    let primaryId: string | null = null;
    if (primaryRes.status === "fulfilled" && primaryRes.value) {
      const candidate = readString(asRecord(primaryRes.value), [
        "id",
        "workspaceId",
        "workspace_id",
      ]);
      if (candidate) primaryId = candidate;
    }
    if (!primaryId) {
      const flagged = (Array.isArray(listRes.value) ? listRes.value : []).find(item => {
        const rec = asRecord(item);
        return rec.isPrimary === true || rec.is_primary === true;
      });
      if (flagged) {
        primaryId = readString(asRecord(flagged), ["id", "workspaceId", "workspace_id"]) || null;
      }
    }
    const openCreated = navigation === assistantNavigation && createdId &&
      mapped.some(item => item.id === createdId) ? createdId : null;
    batch(() => {
      assistants.set(mapped);
      primaryAssistantId.set(primaryId);
      assistantCatalogDevice.set(device);
      if (openCreated) {
        openAssistantConfig(openCreated);
      } else if (!currentStillListed) {
        const primaryListed = primaryId && mapped.some(item => item.id === primaryId);
        applyAssistantSelection(primaryListed ? primaryId : mapped[0]?.id ?? null);
      }
    });
  } finally {
    if (ticket === listTicket) {
      assistantsLoading.set(false);
    }
  }
}

/** Reads the assistants once, or again when `force` (a new device context). */
export function syncAssistantsScope(force = false): void {
  if (!force && assistantsScopeSynced && assistants().length > 0) return;
  assistantsScopeSynced = true;
  void loadAssistants();
}

function clearAssistantConfirmations(): void {
  confirmingAssistantAction.set(null);
  pendingPersonaReset.set(null);
}

export function cancelAssistantSetup(): void {
  assistantNavigation++;
  clearAssistantConfirmations();
}

function applyAssistantSelection(workspaceId: string | null): void {
  if (selectedAssistantId() === workspaceId) return;
  clearAssistantConfirmations();
  selectedAssistantId.set(workspaceId);
  personaError.set("");
  personaNotice.set("");
}

export function selectAssistant(workspaceId: string): void {
  cancelAssistantSetup();
  applyAssistantSelection(workspaceId);
}

export function requestPersonaReset(assistant: AssistantWorkspaceView): void {
  const device = deviceContext();
  if (assistantCatalogDevice() !== device || selectedAssistantId() !== assistant.id) return;
  pendingPersonaReset.set({ device, id: assistant.id, rootPath: assistant.rootPath });
}

export function cancelPersonaReset(): void {
  pendingPersonaReset.set(null);
}

export const confirmingPersonaReset = computed(() => {
  const pending = pendingPersonaReset();
  return pending !== null && pending.device === deviceContext() && pending.device === assistantCatalogDevice() &&
    pending.id === selectedAssistantId() && pending.rootPath === selectedAssistantRoot();
});

export function selectPersonaFile(fileName: PersonaFileName): void {
  if (activePersonaFile() === fileName) return;
  activePersonaFile.set(fileName);
  cancelPersonaReset();
  personaError.set("");
  personaNotice.set("");
}

// Retain only unsaved documents. Keep the revision they were edited against
// so returning to a draft cannot silently overwrite a concurrent disk edit.
interface PersonaDraft {
  text: string;
  original: string;
  hash: string | null;
  exists: boolean;
}
const personaDrafts = new Map<string, PersonaDraft>();
const personaKey = (device: string, id: string, file: PersonaFileName) => JSON.stringify([device, id, file]);
let loadedPersona = "";

export function discardPersonaDrafts(device: string, id: string): void {
  for (const file of PERSONA_FILES) personaDrafts.delete(personaKey(device, id, file));
}

export function setPersonaDraftText(text: string): void {
  if (personaLoading() || !loadedPersona) return;
  if (text === personaOriginal()) personaDrafts.delete(loadedPersona);
  else personaDrafts.set(loadedPersona, {
    text, original: personaOriginal(), hash: personaOriginalHash, exists: personaFileExistsOnDisk,
  });
  personaDraft.set(text);
  personaNotice.set("");
}

let personaOriginalHash: string | null = null;
let personaFileExistsOnDisk = false;

export async function loadPersonaFile(
  assistant: AssistantWorkspaceView,
  fileName: PersonaFileName,
): Promise<void> {
  const ticket = ++fileReadTicket;
  loadedPersona = personaKey(deviceContext(), assistant.id, fileName);
  const draft = personaDrafts.get(loadedPersona);
  personaLoading.set(true);
  personaError.set("");
  personaNotice.set("");
  personaOriginalHash = null;
  personaFileExistsOnDisk = false;

  if (draft) {
    personaOriginalHash = draft.hash;
    personaFileExistsOnDisk = draft.exists;
    personaOriginal.set(draft.original);
    personaDraft.set(draft.text);
    personaLoading.set(false);
    return;
  }
  if (!assistant.rootPath) {
    personaDraft.set("");
    personaOriginal.set("");
    personaLoading.set(false);
    personaError.set(tr("assistants.store.noRootPath"));
    return;
  }

  const filePath = joinPersonaFilePath(assistant.rootPath, fileName);
  try {
    const content = await invokeCommand<string>("read_file_content", {
      workspaceId: assistant.id,
      workspacePath: assistant.rootPath,
      filePath,
    });
    if (ticket !== fileReadTicket) return;
    const text = typeof content === "string" ? content : "";
    const hash = await contentHash(text);
    if (ticket !== fileReadTicket) return;
    personaOriginalHash = hash;
    personaFileExistsOnDisk = true;
    personaDraft.set(text);
    personaOriginal.set(text);
  } catch (error) {
    if (ticket !== fileReadTicket) return;
    if (isMissingFileError(error)) {
      personaOriginalHash = null;
      personaFileExistsOnDisk = false;
      personaDraft.set("");
      personaOriginal.set("");
      personaNotice.set(tr("assistants.store.fileMissing", { file: fileName }));
    } else {
      personaOriginalHash = null;
      personaFileExistsOnDisk = false;
      personaDraft.set("");
      personaOriginal.set("");
      personaError.set(errorMessage(error));
    }
  } finally {
    if (ticket === fileReadTicket) {
      personaLoading.set(false);
    }
  }
}

function syncWorkspaceSidebar(): void {
  if (fleetActive()) {
    void refreshFleetNavigator();
  } else {
    void loadWorkspaces();
  }
}

export async function savePersonaFile(): Promise<void> {
  const assistant = selectedAssistant();
  if (!assistant || personaSaving() || personaLoading()) return;
  const device = deviceContext();
  const fileName = activePersonaFile();
  const key = personaKey(device, assistant.id, fileName);
  if (loadedPersona !== key) return;
  const content = personaDraft();
  const filePath = joinPersonaFilePath(assistant.rootPath, fileName);

  personaSaving.set(true);
  personaError.set("");
  personaNotice.set("");
  try {
    const expectedHash = personaFileExistsOnDisk
      ? (personaOriginalHash ?? (await contentHash(personaOriginal())))
      : null;
    await invokeCommand<unknown>("write_file_content", {
      workspaceId: assistant.id,
      workspacePath: assistant.rootPath,
      filePath,
      content,
      ...(expectedHash !== null ? { expectedHash } : {}),
    }, device ? { target: device } : undefined);
    const hash = await contentHash(content);
    const pendingText = loadedPersona === key ? personaDraft() : personaDrafts.get(key)?.text;
    if (pendingText === undefined || pendingText === content) personaDrafts.delete(key);
    else personaDrafts.set(key, { text: pendingText, original: content, hash, exists: true });
    if (device !== deviceContext()) return;
    if (loadedPersona === key) {
      personaOriginal.set(content);
      personaFileExistsOnDisk = true;
      personaOriginalHash = hash;
    }
    if (fileName === "IDENTITY.md") {
      void loadAssistants();
      syncWorkspaceSidebar();
    }
  } catch (error) {
    if (loadedPersona === key) personaError.set(errorMessage(error));
  } finally {
    personaSaving.set(false);
  }
}

export function openNewAssistantModal(): void {
  newAssistantNameInput.set("");
  assistantsError.set("");
  newAssistantModalOpen.set(true);
}

export function closeNewAssistantModal(): void {
  if (assistantsBusy()) return;
  newAssistantModalOpen.set(false);
}

export async function createAssistant(customName = newAssistantNameInput()): Promise<void> {
  if (assistantsBusy()) return;
  const device = deviceContext();
  const navigation = assistantNavigation;
  assistantsBusy.set(true);
  assistantsError.set("");
  assistantsNotice.set("");
  try {
    const trimmedName = customName.replace(/\s+/g, " ").trim();
    // The host writes the name into the new assistant's IDENTITY.md.
    const created = asRecord(
      await invokeCommand<Record<string, unknown>>(
        "create_assistant_workspace",
        trimmedName ? { name: trimmedName } : {},
      ),
    );
    if (device !== deviceContext()) return;
    const createdId = readString(created, ["id", "workspaceId", "workspace_id"]) || undefined;
    const createdName = readString(asRecord(created.identity), ["name"]);
    // An older host ignores `name` and keeps the seeded default: say so instead of
    // rewriting its IDENTITY.md from here.
    const nameIgnored = Boolean(trimmedName && createdId && createdName !== trimmedName);
    newAssistantModalOpen.set(false);
    newAssistantNameInput.set("");
    await loadAssistants(navigation === assistantNavigation ? createdId : undefined);
    if (device !== deviceContext()) return;
    syncWorkspaceSidebar();
    assistantsNotice.set(
      nameIgnored ? tr("assistants.store.nameNeedsHostUpdate") : tr("assistants.store.created"),
    );
  } catch (error) {
    assistantsError.set(errorMessage(error));
  } finally {
    assistantsBusy.set(false);
  }
}

export async function setPrimaryAssistant(workspaceId: string): Promise<void> {
  if (assistantsBusy()) return;
  assistantsBusy.set(true);
  assistantsError.set("");
  assistantsNotice.set("");
  try {
    await invokeCommand<Record<string, unknown>>("set_primary_assistant_workspace", {
      workspaceId,
    });
    primaryAssistantId.set(workspaceId);
    await loadAssistants();
    if (fleetActive()) void refreshFleetNavigator();
    else void loadWorkspaces();
    assistantsNotice.set(tr("assistants.store.primaryUpdated"));
  } catch (error) {
    assistantsError.set(errorMessage(error));
  } finally {
    assistantsBusy.set(false);
  }
}

export function requestAssistantConfirm(id: string, kind: "reset" | "delete"): void {
  confirmingAssistantAction.set({ id, kind });
}

export function cancelAssistantConfirm(): void {
  confirmingAssistantAction.set(null);
}

export async function executeAssistantConfirm(): Promise<void> {
  const pending = confirmingAssistantAction();
  const device = deviceContext();
  if (!pending || assistantsBusy()) return;
  assistantsBusy.set(true);
  assistantsError.set("");
  assistantsNotice.set("");
  try {
    if (pending.kind === "reset") {
      await invokeCommand<Record<string, unknown>>("reset_assistant_workspace", {
        workspaceId: pending.id,
      });
      discardPersonaDrafts(device, pending.id);
      if (device !== deviceContext()) return;
      confirmingAssistantAction.set(null);
      await loadAssistants();
      syncWorkspaceSidebar();
      const current = selectedAssistant();
      if (current && current.id === pending.id) {
        await loadPersonaFile(current, activePersonaFile());
      }
      if (device === deviceContext()) assistantsNotice.set(tr("assistants.store.workspaceReset"));
    } else {
      await invokeCommand<unknown>("delete_assistant_workspace", {
        workspaceId: pending.id,
      });
      discardPersonaDrafts(device, pending.id);
      forgetWorkspaceView(device, pending.id);
      if (device !== deviceContext()) return;
      confirmingAssistantAction.set(null);
      await loadAssistants();
      await loadWorkspaces();
      if (device === deviceContext()) assistantsNotice.set(tr("assistants.store.deleted"));
    }
  } catch (error) {
    assistantsError.set(errorMessage(error));
  } finally {
    assistantsBusy.set(false);
  }
}

export async function resetSelectedPersonaFiles(): Promise<void> {
  const assistant = selectedAssistant();
  const pending = pendingPersonaReset();
  if (!pending || !assistant || !confirmingPersonaReset() || personaSaving()) return;
  const { device, id, rootPath } = pending;
  const navigation = assistantNavigation;
  const stillHere = () => navigation === assistantNavigation && deviceContext() === device &&
    selectedAssistantId() === id && selectedAssistantRoot() === rootPath;
  personaSaving.set(true);
  personaError.set("");
  personaNotice.set("");
  try {
    await invokeCommand<unknown>("reset_workspace_persona_files", {
      workspaceId: id,
      workspacePath: rootPath,
    }, device ? { target: device } : undefined);
    discardPersonaDrafts(device, id);
    if (pendingPersonaReset() === pending) cancelPersonaReset();
    if (!stillHere()) return;
    await loadPersonaFile(assistant, activePersonaFile());
    if (!stillHere()) return;
    personaNotice.set(tr("assistants.store.personaReset"));
    void loadAssistants();
    syncWorkspaceSidebar();
  } catch (error) {
    if (stillHere()) personaError.set(errorMessage(error));
  } finally {
    personaSaving.set(false);
  }
}

export function chatWithAssistant(assistant: AssistantWorkspaceView): void {
  const ticket = ++chatTicket;
  const owner = fleetDeviceContext();
  if (assistantCatalogDevice() && assistantCatalogDevice() !== owner) return;
  ensureAssistantInWorkspaces(assistant);
  const openFleet = () => {
    const deviceId = deviceContext();
    const row = fleetWorkspaceByKey({ deviceId, workspaceId: assistant.id });
    if (!row || row.sessionTotal === 0) {
      void newSessionHere(assistant.id, deviceId, { reuseBlank: true });
      return;
    }
    selectWorkspace(assistant.id, { deviceId });
    navigateScene("sessions");
  };
  if (fleetActive()) {
    openFleet();
    return;
  }
  const connection = backendConnection();
  const scene = activeScene();
  const tab = libraryTab();
  const view = assistantView();
  const selection = selectedAssistantId();
  void (async () => {
    let hasSessions = true;
    try {
      const page = await listSessions(assistant.id, 1);
      hasSessions = (page?.sessions?.length ?? 0) > 0;
    } catch {
      // Preserve the plain workspace switch when the session list cannot be read.
      hasSessions = true;
    }
    // A delayed catalogue reply must not reopen a closed assistant, undo
    // navigation, or apply a local lookup to a newly selected fleet peer.
    if (ticket !== chatTicket || backendConnection() !== connection ||
      activeScene() !== scene || libraryTab() !== tab ||
      assistantView() !== view || selectedAssistantId() !== selection) return;
    // A host can finish its fleet handshake during this read. If its identity
    // was unknown at the start, the lookup is valid only on the entry itself.
    if (fleetDeviceContext() !== (owner ?? entryDeviceId())) return;
    if (fleetActive()) {
      openFleet();
      return;
    }
    if (hasSessions) {
      selectWorkspace(assistant.id);
      navigateScene("sessions");
    } else {
      void newSessionHere(assistant.id, deviceContext(), { reuseBlank: true });
    }
  })();
}

export async function sendQuickPromptToAssistant(): Promise<void> {
  const assistant = selectedAssistant();
  const prompt = assistantQuickPrompt().trim();
  if (!assistant || !prompt || assistantQuickSending()) return;
  assistantQuickSending.set(true);
  personaError.set("");
  try {
    ensureAssistantInWorkspaces(assistant);
    // The quick prompt selects or creates its own thread.
    selectWorkspace(assistant.id, { loadSessions: false });
    assistantQuickPrompt.set("");
    await startQuickPromptInSession(prompt, "Claw");
  } catch (error) {
    personaError.set(errorMessage(error));
  } finally {
    assistantQuickSending.set(false);
  }
}

/** Assistant workspaces the host currently has open (the desktop's Open / Close). */
export const assistantWorkspaceBusy = signal<string | null>(null);

export function isAssistantWorkspaceOpen(id: string): boolean {
  return workspaces().some(item => item.id === id);
}

/** Opens the assistant's workspace on the host and makes it the active one. */
export async function openAssistantWorkspace(assistant: AssistantWorkspaceView): Promise<void> {
  if (assistantWorkspaceBusy()) return;
  assistantWorkspaceBusy.set(assistant.id);
  assistantsError.set("");
  try {
    await setActiveWorkspace(assistant.id);
    await loadWorkspaces();
    ensureAssistantInWorkspaces(assistant);
    selectWorkspace(assistant.id, { syncHost: false });
  } catch (error) {
    assistantsError.set(tr("assistants.openFailed", { error: errorMessage(error) }));
  } finally {
    assistantWorkspaceBusy.set(null);
  }
}

/** Closes the assistant's workspace on the host; the assistant itself stays. */
export async function closeAssistantWorkspace(assistant: AssistantWorkspaceView): Promise<void> {
  if (assistantWorkspaceBusy()) return;
  assistantWorkspaceBusy.set(assistant.id);
  assistantsError.set("");
  try {
    await closeWorkspace(assistant.id);
  } catch (error) {
    assistantsError.set(tr("assistants.closeFailed", { error: errorMessage(error) }));
  } finally {
    assistantWorkspaceBusy.set(null);
  }
}

// ---------------------------------------------------------------------------
// Gallery and configuration page (the desktop's NurseryGallery and
// AssistantConfigPage): the scene opens on the gallery, a card opens one
// assistant's page, and the page edits the avatar and name in IDENTITY.md,
// opens the three persona documents and lists the assistant's sessions.
// ---------------------------------------------------------------------------

export type AssistantView = "gallery" | "config";
export const assistantView = signal<AssistantView>("gallery");

/** The emoji avatars the desktop's picker offers, in its order. */
export const ASSISTANT_EMOJI_PRESETS = [
  "🧭",
  "💼",
  "🧠",
  "🛠️",
  "🔎",
  "✍️",
  "📚",
  "🎨",
  "📊",
  "🧪",
  "🚀",
  "🤖",
  "🧑‍💻",
  "🗂️",
  "💡",
  "🛡️",
] as const;

export type IdentitySaveStatus = "idle" | "saving" | "saved" | "error";
export const identitySaveStatus = signal<IdentitySaveStatus>("idle");
export const identitySaveError = signal("");
export const editingAssistantName = signal(false);
export const assistantNameDraft = signal("");
export const avatarPickerOpen = signal(false);
export const avatarCustomInput = signal("");
/** The persona document open in the editor dialog, or `null` while it is closed. */
export const personaEditorFile = signal<PersonaFileName | null>(null);

export type AssistantSessionsState = "idle" | "loading" | "ready" | "error";
export const assistantSessions = signal<SessionSummary[]>([]);
export const assistantSessionsState = signal<AssistantSessionsState>("idle");
export const assistantSessionsError = signal("");
let sessionsTicket = 0;
let identityWriteQueue: Promise<void> = Promise.resolve();
export const assistantAvatarWritten = signal<{ deviceId: string } | null>(null);

async function writeAssistantIdentity(
  workspaceId: string,
  patch: Partial<Record<IdentityField, string>>,
  route?: InvokeCommandOptions,
): Promise<{ content?: string; workspace?: WorkspaceRecord }> {
  const result = await invokeCommand<{ content?: string; workspace?: WorkspaceRecord }>(
    "set_assistant_identity", { workspaceId, ...patch }, route,
  );
  if (patch.avatar !== undefined) assistantAvatarWritten.set({ deviceId: route?.target ?? "" });
  syncWorkspaceSidebar();
  return result;
}

export async function saveAssistantWorkspaceAvatar(
  workspaceId: string,
  avatar: string,
  route?: InvokeCommandOptions,
): Promise<void> {
  const device = route?.target ?? deviceContext();
  const result = await writeAssistantIdentity(workspaceId, { avatar }, route);
  if (device !== assistantCatalogDevice()) return;
  const saved = result?.workspace?.identity?.avatar ?? avatar;
  assistants.update(list => list.map(item => item.id === workspaceId
    ? { ...item, identity: { ...item.identity, avatar: saved } }
    : item));
}

/** Opens one assistant's configuration page. */
export function openAssistantConfig(workspaceId: string): void {
  selectAssistant(workspaceId);
  editingAssistantName.set(false);
  avatarPickerOpen.set(false);
  personaEditorFile.set(null);
  identitySaveStatus.set("idle");
  identitySaveError.set("");
  assistantView.set("config");
}

/** Returns to the gallery; the selection stays so the page reopens where it was. */
export function openAssistantGallery(): void {
  cancelAssistantSetup();
  chatTicket++;
  editingAssistantName.set(false);
  avatarPickerOpen.set(false);
  personaEditorFile.set(null);
  assistantView.set("gallery");
}

/** The assistants in gallery order: the primary first, the rest as the host listed them. */
export function galleryAssistants(): AssistantWorkspaceView[] {
  const primary = primaryAssistantId();
  const list = assistants();
  return [...list.filter(item => item.id === primary), ...list.filter(item => item.id !== primary)];
}

/**
 * Writes identity fields into the assistant's IDENTITY.md: the stored document
 * is read again right before the write and only the given fields change, so an
 * edit made elsewhere since the page opened survives. Writes run one after
 * another in the order they were asked for.
 */
export function saveIdentityFields(
  assistant: AssistantWorkspaceView,
  patch: Partial<Record<IdentityField, string>>,
): Promise<void> {
  // The page shows the new value at once; the host's list catches up on reload.
  assistants.update(list =>
    list.map(item =>
      item.id === assistant.id
        ? {
            ...item,
            name: patch.name !== undefined && patch.name.trim() ? patch.name.trim() : item.name,
            identity: {
              ...item.identity,
              ...(patch.name !== undefined ? { name: patch.name.trim() || item.identity.name } : {}),
              ...(patch.avatar !== undefined ? { avatar: patch.avatar } : {}),
              ...(patch.emoji !== undefined ? { emoji: patch.emoji } : {}),
            },
          }
        : item,
    ),
  );
  const device = assistantCatalogDevice() ?? deviceContext();
  const run = identityWriteQueue.then(async () => {
    identitySaveStatus.set("saving");
    identitySaveError.set("");
    try {
      // The host rewrites only these fields of IDENTITY.md, keeping the rest and
      // the body, and tells every client through `workspace-identity-changed`.
      const result = await writeAssistantIdentity(assistant.id, patch, device ? { target: device } : undefined);
      const next = typeof result?.content === "string" ? result.content : null;
      const hash = next !== null ? await contentHash(next) : null;
      if (device !== deviceContext()) return;
      identitySaveStatus.set("saved");
      // The persona editor shows IDENTITY.md too; keep it in step when it is clean.
      if (
        next !== null &&
        activePersonaFile() === "IDENTITY.md" &&
        !personaDirty() &&
        selectedAssistantId() === assistant.id
      ) {
        personaOriginalHash = hash;
        personaFileExistsOnDisk = true;
        personaDraft.set(next);
        personaOriginal.set(next);
      }
    } catch (error) {
      identitySaveStatus.set("error");
      identitySaveError.set(
        isCommandUnavailable(error, "set_assistant_identity")
          ? tr("assistants.store.identityNeedsHostUpdate")
          : errorMessage(error),
      );
      void loadAssistants();
    }
  });
  identityWriteQueue = run.catch(() => undefined);
  return run;
}

export function beginAssistantNameEdit(): void {
  const assistant = selectedAssistant();
  if (!assistant) return;
  assistantNameDraft.set(assistant.identity.name || assistant.name);
  editingAssistantName.set(true);
}

export function cancelAssistantNameEdit(): void {
  editingAssistantName.set(false);
}

/** Saves the typed name (Return or leaving the field); an unchanged name writes nothing. */
export async function commitAssistantNameEdit(): Promise<void> {
  if (!editingAssistantName()) return;
  editingAssistantName.set(false);
  const assistant = selectedAssistant();
  if (!assistant) return;
  const next = assistantNameDraft().replace(/\s+/g, " ").trim();
  if (next === (assistant.identity.name || assistant.name)) return;
  await saveIdentityFields(assistant, { name: next });
}

export function toggleAvatarPicker(): void {
  const assistant = selectedAssistant();
  avatarCustomInput.set(firstGrapheme(assistant?.identity.emoji ?? ""));
  avatarPickerOpen.update(open => !open);
}

/** The official artwork: sets `avatar` to the preset id and keeps the emoji. */
export async function chooseAvatarPreset(presetId: string): Promise<void> {
  const assistant = selectedAssistant();
  if (!assistant) return;
  avatarPickerOpen.set(false);
  await saveIdentityFields(assistant, { avatar: presetId });
}

/** An emoji avatar: clears the preset so the emoji is what shows. */
export async function chooseAvatarEmoji(emoji: string): Promise<void> {
  const assistant = selectedAssistant();
  const value = firstGrapheme(emoji);
  if (!assistant || !value) return;
  avatarPickerOpen.set(false);
  avatarCustomInput.set(value);
  await saveIdentityFields(assistant, { avatar: "", emoji: value });
}

export function submitCustomAvatar(): Promise<void> {
  return chooseAvatarEmoji(avatarCustomInput());
}

function firstGrapheme(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return "";
  const Segmenter = (Intl as unknown as {
    Segmenter?: new (
      locale?: string,
      options?: { granularity: "grapheme" },
    ) => { segment: (text: string) => Iterable<{ segment: string }> };
  }).Segmenter;
  if (Segmenter) {
    const first = new Segmenter(undefined, { granularity: "grapheme" }).segment(trimmed)[Symbol.iterator]().next();
    return first.done ? "" : first.value.segment;
  }
  return Array.from(trimmed)[0] ?? "";
}

/** Opens one persona document in the editor dialog. */
export function openPersonaEditor(fileName: PersonaFileName): void {
  selectPersonaFile(fileName);
  personaPreview.set(false);
  personaEditorFile.set(fileName);
  personaReloadToken.update(value => value + 1);
}

export function closePersonaEditor(): void {
  personaEditorFile.set(null);
  cancelPersonaReset();
}

/** Reads the assistant workspace's own sessions, newest first, as the desktop's page lists them. */
export async function loadAssistantSessions(assistant: AssistantWorkspaceView): Promise<void> {
  const ticket = ++sessionsTicket;
  const device = deviceContext();
  assistantSessionsState.set("loading");
  assistantSessions.set([]);
  assistantSessionsError.set("");
  try {
    const page = await listSessions(assistant.id, 30);
    if (ticket !== sessionsTicket || device !== deviceContext()) return;
    assistantSessions.set(page.sessions ?? []);
    assistantSessionsState.set("ready");
  } catch (error) {
    if (ticket !== sessionsTicket || device !== deviceContext()) return;
    assistantSessions.set([]);
    assistantSessionsError.set(errorMessage(error));
    assistantSessionsState.set("error");
  }
}

/** Opens one of the assistant's sessions in the Sessions scene. */
export async function openAssistantSession(assistant: AssistantWorkspaceView, sessionId: string): Promise<void> {
  ensureAssistantInWorkspaces(assistant);
  navigateScene("sessions");
  selectSession(sessionId, deviceContext(), assistant.id);
}
