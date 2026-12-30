import "./fixtures/installWire";
import { mount, View } from "nsh";
import { ProviderUsageAction, UsageEditorModal } from "../src/jbots/desktop/usage/editor";
import { watchUsage } from "../src/jbots/shared/usage/store";
import { installProductLinks } from "../src/productLinks";
import { resetNavigation } from "../src/state";

installProductLinks("{}");
resetNavigation("settings");
mount(() => {
  watchUsage();
  return <View style={{ flex: 1, flexDirection: "row" }}>
    <ProviderUsageAction sourceId="account-1" name="Example provider" host="usage.example" />
    <UsageEditorModal />
  </View>;
});
