// HarmonyOS PC foreground input. The caller owns the control-session lease.
#include <multimedia/image_framework/image/pixelmap_native.h>
#include <multimodalinput/oh_input_manager.h>
#include <window_manager/oh_display_manager.h>
#include <string.h>

extern void obf_ohos_authorized(bool authorized);

// Use SDK-owned structures only in this translation unit. Both screenshot
// and injected mouse coordinates use physical pixels on the selected display.
typedef void (*DisplayVisitor)(void *, uint32_t, int32_t, int32_t, int32_t, int32_t, bool);

int obf_displays(void *context, DisplayVisitor visit) {
    NativeDisplayManager_DisplayInfo *primary = NULL;
    int result = OH_NativeDisplayManager_CreatePrimaryDisplay(&primary);
    if (result != DISPLAY_MANAGER_OK) return result;
    uint32_t primaryId = primary->id;
    OH_NativeDisplayManager_DestroyDisplay(primary);

    NativeDisplayManager_DisplaysInfo *screens = NULL;
    result = OH_NativeDisplayManager_CreateAllDisplays(&screens);
    if (result != DISPLAY_MANAGER_OK) return result;
    for (uint32_t i = 0; i < screens->displaysLength; ++i) {
        const NativeDisplayManager_DisplayInfo *screen = &screens->displaysInfo[i];
        if (!screen->isAlive || screen->width <= 0 || screen->height <= 0) continue;
        int32_t x = 0, y = 0;
        if (screen->id != primaryId &&
            OH_NativeDisplayManager_GetDisplayPosition(screen->id, &x, &y) != DISPLAY_MANAGER_OK) continue;
        visit(context, screen->id, x, y, screen->width, screen->height, screen->id == primaryId);
    }
    OH_NativeDisplayManager_DestroyAllDisplays(screens);
    return DISPLAY_MANAGER_OK;
}

bool obf_display_matches(uint32_t id, int32_t x, int32_t y, uint32_t width, uint32_t height) {
    NativeDisplayManager_DisplayInfo *screen = NULL;
    if (OH_NativeDisplayManager_CreateDisplayById(id, &screen) != DISPLAY_MANAGER_OK) return false;
    int32_t left, top;
    bool matches = screen->isAlive && (uint32_t)screen->width == width && (uint32_t)screen->height == height &&
        OH_NativeDisplayManager_GetDisplayPosition(id, &left, &top) == DISPLAY_MANAGER_OK &&
        left == x && top == y;
    OH_NativeDisplayManager_DestroyDisplay(screen);
    return matches;
}

static void on_authorization(Input_InjectionStatus status) {
    if (status != AUTHORIZING) obf_ohos_authorized(status == AUTHORIZED);
}

int obf_request_input(void) {
    Input_Result result = OH_Input_RequestInjection(on_authorization);
    if (result == INPUT_INJECTION_AUTHORIZED) {
        obf_ohos_authorized(true);
        return 0;
    }
    return result;
}

bool obf_input_allowed(void) {
    Input_InjectionStatus status;
    return OH_Input_QueryAuthorizedStatus(&status) == INPUT_SUCCESS && status == AUTHORIZED;
}

int obf_pointer_location(int *display, double *x, double *y) {
    return OH_Input_GetPointerLocation(display, x, y);
}

int obf_mouse_event(int display, int x, int y, int button, bool down, float dx, float dy) {
    struct Input_MouseEvent *event = OH_Input_CreateMouseEvent();
    if (!event) return -1;
    OH_Input_SetMouseEventDisplayId(event, display);
    OH_Input_SetMouseEventDisplayX(event, x);
    OH_Input_SetMouseEventDisplayY(event, y);
    OH_Input_SetMouseEventButton(event, button);
    int result = 0;
    if (dx != 0 || dy != 0) {
        for (int axis = 0; axis < 2 && result == 0; axis++) {
            float value = axis ? dx : dy;
            if (value == 0) continue;
            OH_Input_SetMouseEventAxisType(event, axis ? MOUSE_AXIS_SCROLL_HORIZONTAL : MOUSE_AXIS_SCROLL_VERTICAL);
            OH_Input_SetMouseEventAxisValue(event, value);
            const int actions[] = { MOUSE_ACTION_AXIS_BEGIN, MOUSE_ACTION_AXIS_UPDATE, MOUSE_ACTION_AXIS_END };
            for (int i = 0; i < 3 && result == 0; i++) {
                OH_Input_SetMouseEventAction(event, actions[i]);
                result = OH_Input_InjectMouseEvent(event);
            }
        }
    } else {
        int action = button == MOUSE_BUTTON_NONE ? MOUSE_ACTION_MOVE :
            (down ? MOUSE_ACTION_BUTTON_DOWN : MOUSE_ACTION_BUTTON_UP);
        OH_Input_SetMouseEventAction(event, action);
        result = OH_Input_InjectMouseEvent(event);
    }
    OH_Input_DestroyMouseEvent(&event);
    return result;
}

int obf_key_code(const char *name, bool *shift) {
    char plain[2] = {0};
    if (name[0] && !name[1]) {
        // Shifted punctuation is a physical US-layout key chord, not a
        // Unicode key code. Arbitrary text goes through the paste operation.
        const char *symbols = "~!@#$%^&*()_+{}|:\"<>?";
        const char *match = strchr(symbols, *name);
        if (match) {
            *shift = true;
            plain[0] = "`1234567890-=[]\\;',./"[match - symbols];
            name = plain;
        }
        if (*name >= 'a' && *name <= 'z') return KEYCODE_A + *name - 'a';
        if (*name >= '0' && *name <= '9') return KEYCODE_0 + *name - '0';
    }
    static const struct { const char *name; int code; } keys[] = {
        {"ctrl", KEYCODE_CTRL_LEFT}, {"control", KEYCODE_CTRL_LEFT}, {"shift", KEYCODE_SHIFT_LEFT},
        {"alt", KEYCODE_ALT_LEFT}, {"option", KEYCODE_ALT_LEFT}, {"meta", KEYCODE_META_LEFT},
        {"super", KEYCODE_META_LEFT}, {"cmd", KEYCODE_META_LEFT}, {"command", KEYCODE_META_LEFT},
        {"win", KEYCODE_META_LEFT}, {"insert", KEYCODE_INSERT}, {"ins", KEYCODE_INSERT},
        {"capslock", KEYCODE_CAPS_LOCK}, {"numlock", KEYCODE_NUM_LOCK}, {"scrolllock", KEYCODE_SCROLL_LOCK},
        {"printscreen", KEYCODE_SYSRQ}, {"pause", KEYCODE_BREAK}, {"menu", KEYCODE_MENU},
        {"kpenter", KEYCODE_NUMPAD_ENTER}, {"numpadenter", KEYCODE_NUMPAD_ENTER},
        {"[", KEYCODE_LEFT_BRACKET}, {"]", KEYCODE_RIGHT_BRACKET}, {";", KEYCODE_SEMICOLON},
        {"'", KEYCODE_APOSTROPHE}, {"del", KEYCODE_FORWARD_DEL},
        {"esc", KEYCODE_ESCAPE}, {"escape", KEYCODE_ESCAPE}, {"tab", KEYCODE_TAB},
        {"return", KEYCODE_ENTER}, {"enter", KEYCODE_ENTER}, {"backspace", KEYCODE_DEL},
        {"delete", KEYCODE_FORWARD_DEL}, {"space", KEYCODE_SPACE}, {" ", KEYCODE_SPACE},
        {"left", KEYCODE_DPAD_LEFT}, {"right", KEYCODE_DPAD_RIGHT}, {"up", KEYCODE_DPAD_UP},
        {"down", KEYCODE_DPAD_DOWN}, {"home", KEYCODE_MOVE_HOME}, {"end", KEYCODE_MOVE_END},
        {"pageup", KEYCODE_PAGE_UP}, {"pagedown", KEYCODE_PAGE_DOWN}, {".", KEYCODE_PERIOD},
        {",", KEYCODE_COMMA}, {"/", KEYCODE_SLASH}, {"-", KEYCODE_MINUS}, {"=", KEYCODE_EQUALS},
        {"`", KEYCODE_GRAVE}, {"\\", KEYCODE_BACKSLASH}
    };
    for (size_t i = 0; i < sizeof(keys) / sizeof(keys[0]); i++) {
        if (strcmp(keys[i].name, name) == 0) return keys[i].code;
    }
    if (name[0] == 'f' && name[1] >= '1' && name[1] <= '9') {
        if (!name[2]) return KEYCODE_F1 + name[1] - '1';
        if (name[2] >= '0' && name[2] <= '9' && !name[3]) {
            int n = 10 * (name[1] - '0') + name[2] - '0';
            if (n <= 12) return KEYCODE_F1 + n - 1;
            if (n <= 24) return KEYCODE_F13 + n - 13;
        }
    }
    return -1;
}

int obf_key_event(int key, bool down) {
    struct Input_KeyEvent *event = OH_Input_CreateKeyEvent();
    if (!event) return -1;
    OH_Input_SetKeyEventKeyCode(event, key);
    OH_Input_SetKeyEventAction(event, down ? KEY_ACTION_DOWN : KEY_ACTION_UP);
    int result = OH_Input_InjectKeyEvent(event);
    OH_Input_DestroyKeyEvent(&event);
    return result;
}
