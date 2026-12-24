import { controllerPort } from "../../../controller/controllerPort";
import { DesktopConnectionsPage } from "../../desktop/settings/JBotsConnectionsPage";
import { NasConnectionsPage } from "../../mobile/settings/NasConnectionsPage";

export function JBotsConnectionsPage() {
  return controllerPort()?.bindNas ? <NasConnectionsPage /> : <DesktopConnectionsPage />;
}
