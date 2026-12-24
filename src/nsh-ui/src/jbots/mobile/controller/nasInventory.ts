import { batch, signal, type Signal } from "nsh";
import { controllerPort, type ControllerAccount, type NasInventory } from "../../../controller/controllerPort";

export function createNasInventory(controllerAccount: Signal<ControllerAccount | null>, nasTransitionPending: () => boolean) {
  // Inventory is never used to populate controllerTargets or fleet routes.
  const nasInventory = signal<NasInventory | null>(null);
  const nasInventoryFailed = signal(false);
  let inventoryRead: Promise<void> | null = null;
  function refreshNasInventory(): Promise<void> {
    const account = controllerAccount();
    const read = controllerPort()?.nasInventory;
    if (!account || !read) return Promise.resolve();
    if (inventoryRead) return inventoryRead;
    const pending = read().then(result => {
      if (inventoryRead !== pending || controllerAccount() !== account) return;
      const self = result.account;
      if (account.deviceId !== self.deviceId || account.accountId !== self.accountId || account.nasOrigin !== self.nasOrigin) {
        throw new Error("Changed binding");
      }
      batch(() => {
        nasInventory.set(result);
        nasInventoryFailed.set(false);
        if (self.deviceName !== account.deviceName || self.deviceAlias !== account.deviceAlias) controllerAccount.set(self);
      });
    }).catch(() => {
      if (inventoryRead === pending && controllerAccount() === account) nasInventoryFailed.set(true);
    }).finally(() => { if (inventoryRead === pending) inventoryRead = null; });
    inventoryRead = pending;
    return pending;
  }

  async function renameNasDevice(name: string): Promise<void> {
    const current = controllerAccount();
    const rename = controllerPort()?.renameNas;
    if (!current || !rename || nasTransitionPending()) throw new Error("Unavailable binding");
    inventoryRead = null;
    const result = await rename(name);
    if (controllerAccount() !== current || current.deviceId !== result.deviceId ||
        current.accountId !== result.accountId || current.nasOrigin !== result.nasOrigin || !result.deviceName) {
      throw new Error("Changed binding");
    }
    inventoryRead = null;
    controllerAccount.set({ ...current, deviceName: result.deviceName, deviceAlias: result.deviceAlias });
  }

  function resetNasInventory(): void {
    inventoryRead = null;
    nasInventory.set(null);
    nasInventoryFailed.set(false);
  }

  return { nasInventory, nasInventoryFailed, refreshNasInventory, renameNasDevice, resetNasInventory };
}
