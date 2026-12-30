import { mount, View } from "nsh";
import systemTokens from "../design-tokens/dist/tokens.json";
import theme from "../theme-openbitfun/dist/theme-data.json";
import * as ui from "./src/index";

const appearance = {
  tokens: { ...systemTokens, ...theme.light },
  fontFamily: systemTokens["font.family.sans"],
  monospace: systemTokens["font.family.mono"],
};
const options = [{ value: "one", label: "One" }, { value: "two", label: "Two" }];
const noop = () => {};

mount(() => <ui.UiTheme.Provider value={appearance}>
  <View style={{ alignItems: "flex-start", gap: 8 }}>
    <ui.Button label="Save" variant="primary" onPress={noop} />
    <ui.Button label="Small" size="xs" touch onPress={noop} />
    <ui.Button label="Explicit" pill onPress={noop} />
    <ui.TouchButton label="Touch" onPress={noop} />
    <ui.IconButton label="Circle" name="plus" shape="circle" onPress={noop} />
    <ui.Capsule label="Split" layout="split" onPress={noop} action={{ label: "Action", onPress: noop }} />
    <ui.SearchInput testID="search" searchLabel="Search" searchPlaceholder="Search" clearLabel="Clear" value="" onChange={noop} />
    <ui.NavigationItem label="Find" variant="search" onPress={noop} />
    <ui.TabGroup label="Modes" variant="compact" items={options} value="one" onChange={noop} />
    <ui.SegmentedControl label="Scope" options={[{ value: "all", label: "All" }]} />
    <ui.PillTabs items={[{ id: "files", label: "Files" }]} activeId="files" onSelect={noop} />
    <ui.StatusPill accessibilityLabel="Status" label="Ready" />
    <ui.StatusPill compact accessibilityLabel="Compact" label="New" />
    <ui.StatusPill shape="pill" accessibilityLabel="Legacy" label="Custom" />
    <ui.NumberBadge label="Count" value={123} />
    <ui.StatusDot size={12} accessibilityLabel="Online" />
    <ui.Avatar label="Profile" name="User" size={40} />
  </View>
</ui.UiTheme.Provider>);
