import "./installWire";
import { mount, View } from "nsh";
import { currentLocale } from "../../src/i18n";
import { startJbotsForegroundChecks } from "../../src/jbots/shared/product/localUpdates";
import { installProductLinks } from "../../src/productLinks";
import { AboutDialog, openAboutDialog } from "../../src/ui/AboutDialog";
import { Button } from "../../src/ui/primitives";

installProductLinks("{}");
mount(() => {
  startJbotsForegroundChecks();
  return <View style={{ flex: 1 }}>
    <Button label="About" testID="open-about" onPress={openAboutDialog} />
    <Button label="Use Chinese" onPress={() => currentLocale.set("zh-CN")} />
    <AboutDialog />
  </View>;
});
