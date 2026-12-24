import { controllerPort } from "../../../controller/controllerPort";
import { FLEET_ENTRY_LOST, fleetErrorKind } from "../../../fleetTypes";
import { currentLocale, localizeHostError, tr, type MessageKey } from "../../../i18n";

/** Keep translated guidance, but not a raw transport diagnostic in a phone dialog. */
export function phoneUiError(raw: string, fallback: MessageKey = "phone.ui.operationFailed", source: "service" | "ssh" = "service"): string {
  const message = localizeHostError(raw, source);
  if (!controllerPort()?.bindNas || !raw.trim()) return message;
  if (fleetErrorKind(raw) === FLEET_ENTRY_LOST) return tr("controller.nasOutcomeUnknown");
  // Some recognized errors append the original diagnostic after the translated summary.
  if (message !== raw.trim()) {
    const suffix = tr("error.withDetail", { summary: "", detail: raw.trim() });
    const summary = message.endsWith(suffix) ? message.slice(0, -suffix.length).trim() : message;
    return summary || tr(fallback);
  }
  return currentLocale() === "en-US" || /[\u3400-\u9fff]/.test(message) ? message : tr(fallback);
}
