import { Text, View } from "nsh";
import { tr } from "../../../i18n";
import { space, textStyle } from "../../../theme";
import { OpenBitFunLogoMark } from "../../../ui/studio";
import type { ControllerFailure } from "../../../controller/controllerStore";

export function NasBrand() {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: space.md }}>
      <OpenBitFunLogoMark size={48} tile />
      <Text style={textStyle("pageTitle")}>JBots</Text>
    </View>
  );
}

/** Do not display arbitrary response bodies or native diagnostics in the sign-in UI. */
export function nasFailureText(reason: ControllerFailure): string {
  switch (reason.detail) {
    case "nas_control_disabled": return tr("controller.nasDenied");
    case "nas_target": return tr("controller.nasTargetUnavailable");
    case "invalid_nas_address": return tr("controller.nasAddressError");
    case "invalid_nas_password": return tr("signin.joinPasswordLength");
    case "nas_handshake_failed": return tr("controller.nasHandshakeError");
    case "nas_unavailable":
    case "nas_handshake_timeout": return tr("controller.nasReachError");
    case "nas_certificate": return tr("controller.nasCertError");
    case "nas_conflict": return tr("controller.nasConflict");
    case "nas_vm": return tr("controller.nasStorageVm");
    case "nas_read": return tr("controller.nasStorageRead");
    case "nas_format": return tr("controller.nasStorageFormat");
    case "nas_open": return tr("controller.nasStorageOpen");
    case "nas_missing_key": return tr("controller.nasMissingKey");
    case "nas_bad_tag": return tr("controller.nasBadTag");
    case "nas_invalidated": return tr("controller.nasInvalidated");
    case "nas_key_read": return tr("controller.nasKeyRead");
    case "nas_decrypt_init": return tr("controller.nasDecryptInit");
    case "nas_decrypt_final": return tr("controller.nasDecryptFinal");
    case "nas_key": return tr("controller.nasStorageKey");
    case "nas_seal": return tr("controller.nasStorageSeal");
    case "nas_verify": return tr("controller.nasStorageVerify");
    case "nas_write": return tr("controller.nasStorageWrite");
    case "nas_archive": return tr("controller.nasStorageArchive");
    case "nas_replace": return tr("controller.nasStorageReplace");
    case "nas_reload": return tr("controller.nasStorageReload");
    case "nas_denied": return tr("controller.nasStorageDenied");
    case "nas_full": return tr("controller.nasStorageFull");
    case "nas_storage": return tr("controller.nasStorageError");
    case "nas_cleanup": return tr("controller.nasCleanupError");
    case "nas_revocation": return tr("controller.error.nasRevocationUnconfirmed");
  }
  switch (reason.code) {
    case "rate_limited": return tr("controller.error.rateLimited");
    case "signed_out": return tr("controller.nasExpired");
    case "network": return tr("controller.nasReachError");
    case "unreachable": return tr("controller.nasComputerError");
    case "unsupported": return tr("launcher.needsUpdate");
    default: return tr("controller.nasRequestError");
  }
}
