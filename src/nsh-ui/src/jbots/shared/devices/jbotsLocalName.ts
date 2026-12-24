import { fleetDevices } from "../../../fleetStore";
import { tr } from "../../../i18n";

export function jbotsLocalDevice() {
  return fleetDevices().find(device => device.isClientDevice);
}

export function jbotsLocalName(): string {
  return jbotsLocalDevice()?.name.trim() || tr("common.local");
}
