import { common, Want } from '@kit.AbilityKit';
import { productViewManager } from '@kit.AppGalleryKit';
import { deviceInfo } from '@kit.BasicServicesKit';

interface ShortcutRequest {
  action: string;
  ids: string[];
  label: string;
  icon: string;
}

export interface ShortcutRunner {
  launchShortcut(id: string): void;
}

export function shortcutLaunch(want: Want | undefined, runner: ShortcutRunner): void {
  const id = want?.parameters?.['openbitfun.miniapp'];
  if (typeof id === 'string') {
    runner.launchShortcut(id);
  }
}

// Use the system list for both status and removal. Removing a shortcut from the
// launcher outside OpenBitFun must also clear its installed state in the UI.
export async function shortcutRequest(context: common.UIAbilityContext, json: string): Promise<string> {
  if (deviceInfo.sdkApiVersion < 24 || !canIUse('SystemCapability.AppGalleryService.Distribution.Recommendations')) {
    throw new Error('MiniApp desktop shortcuts require HarmonyOS API 24 and AppGallery shortcut support');
  }
  const request = JSON.parse(json) as ShortcutRequest;
  const shortcuts = await productViewManager.getPinShortcutInfos();
  const active = request.ids.filter((id: string) =>
    shortcuts.some((item: productViewManager.PinShortcutInfo) => item.shortcutId === id));
  if (request.action === 'install' && active.length === 0) {
    const id = request.ids[0];
    const want: Want = {
      bundleName: context.abilityInfo.bundleName,
      abilityName: context.abilityInfo.name,
      parameters: { 'openbitfun.miniapp': id }
    };
    const check = await productViewManager.checkPinShortcutPermitted(context, id, want, request.label, request.icon, '');
    if (check.code !== 0 || !check.tid) {
      throw new Error('MiniApp shortcut verification failed: ' + check.code);
    }
    await productViewManager.requestNewPinShortcut(context, check.tid);
    active.push(id);
  } else if (request.action === 'remove') {
    for (const id of active) {
      await productViewManager.removePinShortcut(context, id);
    }
  }
  return JSON.stringify(active);
}
