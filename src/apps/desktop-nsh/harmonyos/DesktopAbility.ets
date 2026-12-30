// Stage services for the in-process desktop runner. Only the native module
// can call these operations. Business commands still go through OBP.
import { abilityAccessCtrl, common, Configuration, ConfigurationConstant, Permissions, Want, wantConstant } from '@kit.AbilityKit';
import { display, window } from '@kit.ArkUI';
import { preferences } from '@kit.ArkData';
import { deviceInfo, pasteboard } from '@kit.BasicServicesKit';
import { util } from '@kit.ArkTS';
import { Environment, fileShare, fileUri, picker } from '@kit.CoreFileKit';
import { textRecognition } from '@kit.CoreVisionKit';
import { image } from '@kit.ImageKit';
import screenshot from '@ohos.screenshot';
import { NativeClipboard } from '@nsh/harmonyos';
import EntryAbility from './EntryAbility';
import { shortcutRequest, shortcutLaunch, ShortcutRunner } from './MiniAppShortcut';

interface DesktopNative extends ShortcutRunner {
  startDesktop(id: number, dark: boolean, directories: string, callback: (request: string) => Promise<string>): void;
  updateDesktopWindow(id: number, dark: boolean): void;
  stopDesktop(): Promise<void>;
}

interface Request {
  op: string;
  directory: boolean;
  multiple: boolean;
  save: boolean;
  defaultPath?: string;
  extensions: string[];
  id: number;
  image: string;
  text: string;
  app: string;
  path: string;
  url: string;
}

interface TextRegion {
  text: string;
  left: number;
  top: number;
  width: number;
  height: number;
}

const DIRECTORY_MODE = fileShare.OperationMode.READ_MODE | fileShare.OperationMode.WRITE_MODE;

// Only the picker can establish a grant. Keep its exact URI instead of
// reconstructing an authorization from a restored project path.
async function rememberFolders(context: common.UIAbilityContext, uris: string[]): Promise<void> {
  const store = await preferences.getPreferences(context, 'desktop-folders');
  const policies = uris.map((uri: string): fileShare.PolicyInfo => {
    return { uri: uri, operationMode: DIRECTORY_MODE };
  });
  await fileShare.persistPermission(policies);
  const saved = store.getSync('uris', [] as string[]) as string[];
  for (const uri of uris) {
    if (!saved.includes(uri)) {
      saved.push(uri);
    }
  }
  store.putSync('uris', saved);
  await store.flush();
}

async function restoreFolders(context: common.UIAbilityContext): Promise<void> {
  const store = await preferences.getPreferences(context, 'desktop-folders');
  const saved = store.getSync('uris', [] as string[]) as string[];
  // A revoked or offline folder must not prevent other projects from opening.
  await Promise.all(saved.map((uri: string): Promise<void> => {
    return fileShare.activatePermission([{ uri: uri, operationMode: DIRECTORY_MODE }])
      .catch((error: Error) => console.warn('Could not restore folder access: ' + error.message));
  }));
}

async function pick(context: common.UIAbilityContext, request: Request): Promise<string> {
  const panel = new picker.DocumentViewPicker(context);
  let uris: string[];
  if (request.save) {
    const options = new picker.DocumentSaveOptions();
    if (request.defaultPath) {
      options.newFileNames = [request.defaultPath.split('/').pop() ?? request.defaultPath];
      const separator = request.defaultPath.lastIndexOf('/');
      if (request.defaultPath.startsWith('/') && separator > 0) {
        options.defaultFilePathUri = fileUri.getUriFromPath(request.defaultPath.substring(0, separator));
      }
    }
    if (request.extensions.length > 0) {
      options.fileSuffixChoices = request.extensions.map((ext: string) => '.' + ext);
    }
    uris = await panel.save(options);
  } else {
    const options = new picker.DocumentSelectOptions();
    options.selectMode = request.directory ? picker.DocumentSelectMode.FOLDER : picker.DocumentSelectMode.FILE;
    if (!request.multiple) {
      options.maxSelectNumber = 1;
    } else if (request.directory && deviceInfo.sdkApiVersion >= 26) {
      options.allowsMulFolderSelection = true;
    }
    if (!request.directory && request.extensions.length > 0) {
      options.fileSuffixFilters = request.extensions.map((ext: string) => '.' + ext);
    }
    if (request.defaultPath?.startsWith('/')) {
      options.defaultFilePathUri = fileUri.getUriFromPath(request.defaultPath);
    }
    uris = await panel.select(options);
  }
  if (uris.length === 0) {
    return 'null';
  }
  if (request.directory && !request.save) {
    await rememberFolders(context, uris).catch((error: Error) => {
      console.warn('Could not persist folder access: ' + error.message);
      context.windowStage.getMainWindowSync().getUIContext().getPromptAction()
        .showToast({ message: $r('app.string.desktop_folder_temporary') });
    });
  }
  const paths = uris.map((uri: string): string => new fileUri.FileUri(uri).path);
  return JSON.stringify(request.multiple && !request.save ? paths : paths[0]);
}

async function recognize(data: string): Promise<string> {
  const bytes = new util.Base64Helper().decodeSync(data);
  const source = image.createImageSource(bytes.buffer);
  try {
    const pixels = await source.createPixelMap();
    try {
      const result = await textRecognition.recognizeText({ pixelMap: pixels });
      const lines: TextRegion[] = [];
      for (const block of result.blocks) {
        for (const line of block.lines) {
          const xs = line.cornerPoints.map((p: textRecognition.PixelPoint) => p.x);
          const ys = line.cornerPoints.map((p: textRecognition.PixelPoint) => p.y);
          const left = Math.min(...xs);
          const top = Math.min(...ys);
          lines.push({ text: line.value, left: left, top: top,
            width: Math.max(...xs) - left, height: Math.max(...ys) - top });
        }
      }
      return JSON.stringify(lines);
    } finally {
      await pixels.release();
    }
  } finally {
    await source.release();
  }
}

async function handle(context: common.UIAbilityContext, clipboard: () => NativeClipboard, json: string): Promise<string> {
  const request = JSON.parse(json) as Request;
  switch (request.op) {
    case 'miniappShortcut':
      return shortcutRequest(context, json);
    case 'picker':
      return pick(context, request);
    case 'downloads': {
      if (!canIUse('SystemCapability.FileManagement.File.Environment.FolderObtain')) {
        throw new Error('The HarmonyOS Downloads directory is unavailable on this device');
      }
      const permission: Permissions = 'ohos.permission.READ_WRITE_DOWNLOAD_DIRECTORY';
      const manager = abilityAccessCtrl.createAtManager();
      const granted = await manager.checkAccessToken(context.applicationInfo.accessTokenId, permission);
      if (granted !== abilityAccessCtrl.GrantStatus.PERMISSION_GRANTED) {
        const access = await manager.requestPermissionsFromUser(context, [permission]);
        if (access.authResults[0] !== abilityAccessCtrl.GrantStatus.PERMISSION_GRANTED) {
          throw new Error('HarmonyOS Downloads access was denied');
        }
      }
      return Environment.getUserDownloadDir();
    }
    case 'openApp': {
      const target = request.app.split('/');
      if (!target[0] || target.length > 2) {
        throw new Error('Use a HarmonyOS bundle name or bundle/ability');
      }
      if (target[1]) {
        await context.startAbility({ bundleName: target[0], abilityName: target[1] });
      } else {
        await context.startAbility({
          bundleName: target[0], action: 'ohos.want.action.home', entities: ['entity.system.home']
        });
      }
      return 'startAbility';
    }
    case 'openUrl':
      if (request.url.startsWith('http://') || request.url.startsWith('https://')) {
        await context.openLink(request.url);
        return 'openLink';
      }
      await context.startAbility({
        action: 'ohos.want.action.viewData', uri: request.url,
        flags: request.url.startsWith('file://') ? wantConstant.Flags.FLAG_AUTH_READ_URI_PERMISSION : 0
      });
      return 'startAbility';
    case 'openFile': {
      const uri = fileUri.getUriFromPath(request.path);
      if (request.directory) {
        await context.startAbility({
          action: 'ohos.want.action.viewData', uri: 'filemanager://openDirectory',
          parameters: { fileUri: uri }
        });
      } else {
        const want: Want = {
          action: 'ohos.want.action.viewData', uri: uri, flags: wantConstant.Flags.FLAG_AUTH_READ_URI_PERMISSION
        };
        if (request.app) {
          want.bundleName = request.app;
        }
        await context.startAbility(want);
      }
      return 'startAbility';
    }
    case 'authorizeScreen':
    case 'display': {
      if (request.op === 'authorizeScreen') {
        const permission: Permissions = 'ohos.permission.CUSTOM_SCREEN_CAPTURE';
        const access = await abilityAccessCtrl.createAtManager().requestPermissionsFromUser(context, [permission]);
        if (access.authResults[0] !== 0) {
          throw new Error('HarmonyOS screen capture permission was denied');
        }
      }
      const screen = display.getDefaultDisplaySync();
      return JSON.stringify({ id: screen.id, width: screen.width, height: screen.height });
    }
    case 'capture': {
      const pixels = await screenshot.capture({ displayId: request.id });
      const packer = image.createImagePacker();
      try {
        const buffer = await packer.packToData(pixels, { format: 'image/jpeg', quality: 95 });
        return new util.Base64Helper().encodeToStringSync(new Uint8Array(buffer));
      } finally {
        await pixels.release();
        await packer.release();
      }
    }
    case 'recognize':
      return recognize(request.image);
    case 'readText': {
      // The driver serializes reads and offers the system Paste button when
      // a cross-application read requires an explicit user gesture.
      const data = await clipboard().execute(0, 'clipboard-read', () => !context.isTerminating());
      if (data.denied) {
        throw new Error('Clipboard access was cancelled');
      }
      if (!data.has || data.text === undefined) {
        throw new Error('No plain text is available on the clipboard');
      }
      return data.text;
    }
    case 'pasteText': {
      const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, request.text);
      await pasteboard.getSystemPasteboard().setData(data);
      return 'null';
    }
    default:
      throw new Error('Unknown desktop platform request');
  }
}

export default class DesktopAbility extends EntryAbility {
  private runner?: DesktopNative;
  private clipboard?: NativeClipboard;
  private id: number = 0;
  private pendingShortcutWant?: Want;
  private folderAccess?: Promise<void>;

  onCreate(want: Want): void {
    super.onCreate(want);
    this.pendingShortcutWant = want;
    this.folderAccess = restoreFolders(this.context)
      .catch((error: Error) => console.warn('Could not load folder grants: ' + error.message));
  }

  onNewWant(want: Want): void {
    super.onNewWant(want);
    if (this.runner) {
      shortcutLaunch(want, this.runner);
    } else {
      this.pendingShortcutWant = want;
    }
  }

  async onWindowStageCreate(stage: window.WindowStage): Promise<void> {
    // Restoring the backend can immediately scan the last open workspace.
    await this.folderAccess;
    const context = this.context;
    const loaded: ESObject = loadNativeModule('libnsh_platform_harmonyos.so');
    const runner = (typeof loaded.startDesktop === 'function' ? loaded : loaded.default) as DesktopNative;
    this.runner = runner;
    const main = stage.getMainWindowSync();
    this.id = main.getWindowProperties().id;
    const clipboard = (): NativeClipboard => {
      // EntryAbility loads the UI after startDesktop. A paste prompt needs that UI.
      if (!this.clipboard) {
        this.clipboard = new NativeClipboard(main.getUIContext());
      }
      return this.clipboard;
    };
    runner.startDesktop(this.id, context.config.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK,
      JSON.stringify([context.filesDir, context.resourceDir, context.tempDir]),
      (json: string) => handle(context, clipboard, json));
    shortcutLaunch(this.pendingShortcutWant, runner);
    this.pendingShortcutWant = undefined;
    super.onWindowStageCreate(stage);
  }

  onConfigurationUpdate(configuration: Configuration): void {
    const mode = configuration.colorMode;
    this.runner?.updateDesktopWindow(this.id, mode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK);
  }

  async onDestroy(): Promise<void> {
    const runner = this.runner;
    this.runner = undefined;
    this.clipboard?.close();
    this.clipboard = undefined;
    await runner?.stopDesktop();
  }
}
