import { windowSize } from "nsh";
import { windowShellId } from "../../bridge";
import { nasInventory } from "../../controller/controllerStore";

export function desktopOrTablet(): boolean {
  if (windowShellId() !== "mobile") return windowShellId() === "nsh-desktop";
  const inventory = nasInventory();
  const kind = inventory?.devices.find(row => row.deviceId === inventory.account.deviceId)?.formFactor;
  if (kind) return kind === "tablet";
  // The inventory may not yet be loaded. A landscape phone is still a phone.
  const { width, height } = windowSize();
  return Math.min(width, height) >= 600;
}
