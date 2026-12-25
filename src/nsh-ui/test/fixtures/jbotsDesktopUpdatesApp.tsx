import "./installWire";
import { mount, View } from "nsh";
import { startJbotsForegroundChecks } from "../../src/jbots/shared/product/localUpdates";
import { installProductLinks } from "../../src/productLinks";
import { AboutDialog, openAboutDialog } from "../../src/ui/AboutDialog";
import { Button } from "../../src/ui/primitives";

installProductLinks("{}");
mount(() => {
  startJbotsForegroundChecks();
  return <View style={{ flex: 1 }}>
    <Button label="About" testID="open-about" onPress={openAboutDialog} />
    <AboutDialog />
  </View>;
});
