#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <glib-object.h>
#include <glib.h>
#include <libsoup/soup.h>

#include <wpe/headless/wpe-headless.h>
#include <wpe/webkit.h>

#define UI_WEBVIEW_SCROLL_SOURCE_UNKNOWN 0
#define UI_WEBVIEW_SCROLL_SOURCE_WHEEL 1
#define UI_WEBVIEW_SCROLL_SOURCE_WHEEL_TILT 2
#define UI_WEBVIEW_SCROLL_SOURCE_FINGER 3
#define UI_WEBVIEW_SCROLL_SOURCE_CONTINUOUS 4
#define UI_WEBVIEW_SCROLL_PRECISION_UNKNOWN 0
#define UI_WEBVIEW_SCROLL_PRECISION_DISCRETE 1
#define UI_WEBVIEW_SCROLL_PRECISION_PRECISE 2

/* Engine wheel ticks are normalized to 40 logical pixels. */
#define UI_WEBVIEW_SCROLL_PIXELS_PER_LINE 40.0
/* WebEventFactoryWPE scales precise mouse-like input by this factor. */
#define UI_WEBVIEW_SCROLL_PRECISE_PIXEL_MULTIPLIER 2.5
/* Keep correlation through the editing command's IPC round trip. */
#define UI_WEBVIEW_CLIPBOARD_WRITE_TIMEOUT (2 * G_USEC_PER_SEC)
#define UI_WEBVIEW_REQUEST_JAVASCRIPT 1
#define UI_WEBVIEW_REQUEST_FILE_CHOOSER 2
#define UI_WEBVIEW_REQUEST_PERMISSION 3
#define UI_WEBVIEW_REQUEST_POINTER_LOCK 4
#define UI_WEBVIEW_REQUEST_CONTEXT_MENU 5
#define UI_WEBVIEW_REQUEST_DRAG 6
#define UI_WEBVIEW_CONTEXT_MENU_ITEM 0
#define UI_WEBVIEW_CONTEXT_MENU_SEPARATOR 1
#define UI_WEBVIEW_CONTEXT_MENU_SUBMENU 2
#define UI_WEBVIEW_MAX_CONTEXT_MENU_ITEMS 256
#define UI_WEBVIEW_POINTER_LOCK_WORLD "ui-webview-control"
#define UI_WEBVIEW_POINTER_LOCK_ACQUIRED "uiWebViewPointerLockAcquired"
#define UI_WEBVIEW_POINTER_LOCK_RELEASED "uiWebViewPointerLockReleased"
#define UI_WEBVIEW_FOCUS_WORLD "ui-webview-focus"
#define UI_WEBVIEW_FOCUS_NEXT "uiWebViewFocusNext"
#define UI_WEBVIEW_FOCUS_PREVIOUS "uiWebViewFocusPrevious"
#define UI_WEBVIEW_DRAG_WORLD "ui-webview-drag"
#define UI_WEBVIEW_DRAG_START "uiWebViewDragStart"

static const char *pointer_lock_script =
    "(function () {"
    "  const acquired = window.webkit"
    "    && window.webkit.messageHandlers"
    "    && window.webkit.messageHandlers."
        UI_WEBVIEW_POINTER_LOCK_ACQUIRED ";"
    "  const released = window.webkit"
    "    && window.webkit.messageHandlers"
    "    && window.webkit.messageHandlers."
        UI_WEBVIEW_POINTER_LOCK_RELEASED ";"
    "  if (!acquired || !released) return;"
    "  const notify = () => {"
    "    const locked = document.pointerLockElement !== null;"
    "    (locked ? acquired : released).postMessage(locked ? '1' : '0');"
    "  };"
    "  document.addEventListener('pointerlockchange', notify, true);"
    "  notify();"
    "})();";

static const char *focus_boundary_script =
    "(function () {"
    "  const handlers = window.webkit && window.webkit.messageHandlers;"
    "  const next = handlers && handlers." UI_WEBVIEW_FOCUS_NEXT ";"
    "  const previous = handlers && handlers." UI_WEBVIEW_FOCUS_PREVIOUS ";"
    "  if (!next || !previous) return;"
    "  const selector = 'a[href],button,input,select,textarea,summary,"
    "iframe,audio[controls],video[controls],"
    "[contenteditable]:not([contenteditable=false]),[tabindex]';"
    "  const tabbable = element => {"
    "    if (element.disabled || element.hidden || element.tabIndex < 0"
    "        || element.closest('[inert]') || element.getClientRects().length === 0)"
    "      return false;"
    "    if (element.type !== 'radio' || element.checked) return true;"
    "    if (!element.name) return true;"
    "    const root = element.form || document;"
    "    const group = Array.from(root.querySelectorAll('input[type=radio]'))"
    "      .filter(candidate => candidate.name === element.name);"
    "    return group.find(candidate => candidate.checked) === null"
    "      ? group.find(candidate => !candidate.disabled) === element"
    "      : element.checked;"
    "  };"
    "  const ordered = () => Array.from(document.querySelectorAll(selector))"
    "    .filter(tabbable)"
    "    .sort((left, right) => {"
    "      const leftPositive = left.tabIndex > 0;"
    "      const rightPositive = right.tabIndex > 0;"
    "      if (leftPositive !== rightPositive) return leftPositive ? -1 : 1;"
    "      return leftPositive ? left.tabIndex - right.tabIndex : 0;"
    "    });"
    "  window.addEventListener('keydown', event => {"
    "    if (event.key !== 'Tab' || event.altKey || event.ctrlKey || event.metaKey"
    "        || event.isComposing || event.defaultPrevented) return;"
    "    const elements = ordered();"
    "    const active = document.activeElement;"
    "    const index = elements.indexOf(active);"
    "    const atPageStart = active === null || active === document.body"
    "      || active === document.documentElement;"
    "    const leaves = event.shiftKey"
    "      ? (elements.length === 0 || atPageStart || index === 0)"
    "      : (elements.length === 0 || index === elements.length - 1);"
    "    if (!leaves) return;"
    "    (event.shiftKey ? previous : next).postMessage('1');"
    "    event.preventDefault();"
    "  }, false);"
    "})();";

static const char *drag_source_script =
    "(function () {"
    "  const handler = window.webkit"
    "    && window.webkit.messageHandlers"
    "    && window.webkit.messageHandlers." UI_WEBVIEW_DRAG_START ";"
    "  if (!handler) return;"
    "  const dragRect = source => {"
    "    const selection = window.getSelection();"
    "    if (selection && selection.rangeCount && !selection.isCollapsed) {"
    "      const rects = Array.from(selection.getRangeAt(0).getClientRects())"
    "        .filter(rect => rect.width > 0 && rect.height > 0);"
    "      if (rects.length) {"
    "        const left = Math.min(...rects.map(rect => rect.left));"
    "        const top = Math.min(...rects.map(rect => rect.top));"
    "        const right = Math.max(...rects.map(rect => rect.right));"
    "        const bottom = Math.max(...rects.map(rect => rect.bottom));"
    "        return { x: left, y: top, width: right - left, height: bottom - top };"
    "      }"
    "    }"
    "    if (source && source.getClientRects) {"
    "      const sourceRects = Array.from(source.getClientRects())"
    "        .filter(rect => rect.width > 0 && rect.height > 0);"
    "      if (sourceRects.length) {"
    "        const rect = sourceRects[0];"
    "        return { x: rect.left, y: rect.top,"
    "          width: rect.width, height: rect.height };"
    "      }"
    "    }"
    "    return null;"
    "  };"
    "  const serialize = (event, transfer, effect, rect) => {"
    "    const types = Array.from(transfer.types || []);"
    "    const items = types.map(type => ({ type: type, data: transfer.getData(type) }))"
    "      .filter(item => item.type && item.data);"
    "    const selection = window.getSelection();"
    "    const selected = selection ? selection.toString() : '';"
    "    if (selected && !items.some(item => item.data === selected)) {"
    "      items.unshift({ type: 'text/plain', data: selected });"
    "      if (!types.includes('text/plain')) types.unshift('text/plain');"
    "    }"
    "    const message = { x: event.clientX, y: event.clientY, types: types,"
    "      items: items, effect: effect || 'copy' };"
    "    if (rect) message.rect = rect;"
    "    return message;"
    "  };"
    "  document.addEventListener('dragstart', event => {"
    "    if (!event.dataTransfer || event.defaultPrevented) return;"
    "    handler.postMessage(JSON.stringify(serialize(event, event.dataTransfer,"
    "      event.dataTransfer.effectAllowed, dragRect(event.target))));"
    "  }, false);"
    "})();";

static const char *drag_target_script =
    "(function () {"
    "  let active = null;"
    "  const nodeAt = (x, y) => document.elementFromPoint(x, y) || document.body;"
    "  const effectName = effect => ({ copy: 'copy', move: 'move', link: 'link' })[effect]"
    "    || 'uninitialized';"
    "  const eventAt = (type, x, y, data, effect) => {"
    "    const init = { bubbles: true, cancelable: true, clientX: x, clientY: y,"
    "      dataTransfer: data };"
    "    const event = new DragEvent(type, init);"
    "    data.dropEffect = effectName(effect);"
    "    return event;"
    "  };"
    "  window.uiWebViewDrag = json => {"
    "    const message = JSON.parse(json);"
    "    const target = nodeAt(message.x, message.y);"
    "    const focusable = target.closest('input,textarea,[contenteditable]:not([contenteditable=false])');"
    "    if (focusable && focusable.focus) focusable.focus();"
    "    const pointer = type => {"
    "      const event = new PointerEvent(type, { bubbles: true, cancelable: true,"
    "        clientX: message.x, clientY: message.y, pointerId: 1,"
    "        pointerType: 'mouse', isPrimary: true, button: 0, buttons: 1 });"
    "      target.dispatchEvent(event);"
    "    };"
    "    if (message.phase === 'enter') {"
    "      const data = new DataTransfer();"
    "      for (const type of message.types || []) data.setData(type, '');"
    "      data.effectAllowed = effectName(message.effect);"
    "      active = data;"
    "      pointer('pointermove');"
    "      target.dispatchEvent(eventAt('dragenter', message.x, message.y, data, message.effect));"
    "    } else if (message.phase === 'over') {"
    "      active = active || new DataTransfer();"
    "      active.effectAllowed = effectName(message.effect);"
    "      pointer('pointermove');"
    "      const over = eventAt('dragover', message.x, message.y, active, message.effect);"
    "      target.dispatchEvent(over);"
    "      if (!over.defaultPrevented) over.preventDefault();"
    "    } else if (message.phase === 'leave') {"
    "      if (active) target.dispatchEvent(eventAt('dragleave', message.x, message.y, active, 'none'));"
    "      active = null;"
    "    } else if (message.phase === 'drop') {"
    "      const data = new DataTransfer();"
    "      for (const item of message.items || []) data.setData(item.type, item.data);"
    "      data.effectAllowed = effectName(message.effect);"
    "      pointer('pointerdown');"
    "      target.dispatchEvent(eventAt('drop', message.x, message.y, data, message.effect));"
    "      pointer('pointerup');"
    "      active = null;"
    "    }"
    "  };"
    "})();";

typedef struct UiWebViewWpeBrowser UiWebViewWpeBrowser;
typedef struct UiWebViewWpeCookieOperation UiWebViewWpeCookieOperation;

typedef struct {
    WPEDisplay *display;
    WebKitNetworkSession *network_session;
} UiWebViewWpeDisplay;

typedef struct {
    const char *name;
    const char *value;
    const char *domain;
    const char *path;
    int secure;
    int http_only;
    int has_expires;
    int64_t expires;
    int same_site;
} UiWebViewWpeCookie;

typedef struct {
    uint64_t id;
    uint64_t parent;
    const char *label;
    int kind;
    int enabled;
    int checked;
} UiWebViewWpeContextMenuItem;

typedef struct {
    void (*frame_rendered)(
        void *owner,
        int width,
        int height,
        uint32_t format,
        uint32_t plane_count,
        int file_descriptor,
        uint32_t offset,
        uint32_t stride,
        uint64_t modifier);
    void (*loading_changed)(void *owner, int loading);
    void (*load_failed)(void *owner, const char *uri, const char *reason);
    void (*process_failed)(void *owner, const char *reason);
    void (*popup_requested)(
        void *owner,
        const char *uri,
        const char *target_frame_name,
        int user_gesture);
    void (*page_focus_changed)(void *owner, int focused);
    void (*ime_caret_changed)(void *owner, int x, int y, int width, int height);
    void (*ime_purpose_changed)(void *owner, int purpose);
    void (*ime_surrounding_changed)(
        void *owner,
        const char *text,
        unsigned int cursor,
        unsigned int anchor);
    void (*cursor_named)(void *owner, const char *name);
    void (*cursor_custom)(
        void *owner,
        const uint8_t *pixels,
        size_t size,
        unsigned int width,
        unsigned int height,
        unsigned int stride,
        unsigned int hotspot_x,
        unsigned int hotspot_y);
    void (*cursor_hidden)(void *owner);
    void (*clipboard_write)(void *owner, const char *text);
    void (*context_menu)(
        void *owner,
        uint64_t handle,
        int x,
        int y,
        const UiWebViewWpeContextMenuItem *items,
        size_t item_count);
    void (*requested)(
        void *owner,
        uint64_t handle,
        int kind,
        int mode,
        const char *primary,
        const char *secondary,
        const char *origin,
        const char *const *values,
        size_t value_count);
    void (*pointer_lock_changed)(void *owner, int locked);
    void (*focus_move_requested)(void *owner, int next);
    void (*cookie_completed)(
        void *owner,
        uint64_t operation,
        int success,
        const char *error,
        const UiWebViewWpeCookie *cookies,
        size_t cookie_count);
    void (*closed)(void *owner);
} UiWebViewWpeCallbacks;

typedef struct {
    WebKitInputMethodContext parent;
    UiWebViewWpeBrowser *browser;
    char *preedit;
    unsigned int preedit_cursor;
    gboolean preedit_active;
    gboolean enable_preedit;
    char *surrounding;
    unsigned int surrounding_length;
    unsigned int surrounding_cursor;
    unsigned int surrounding_anchor;
} UiWebViewWpeInputMethodContext;

typedef struct {
    WebKitInputMethodContextClass parent_class;
} UiWebViewWpeInputMethodContextClass;

typedef struct UiWebViewWpeRequest UiWebViewWpeRequest;
typedef struct {
    uint64_t id;
    WebKitContextMenuItem *item;
    char *label;
} UiWebViewWpeContextMenuItemNative;

typedef struct {
    const char *name;
    const char *value;
} UiWebViewWpeDragValue;

struct UiWebViewWpeRequest {
    uint64_t handle;
    int kind;
    union {
        WebKitScriptDialog *javascript;
        WebKitFileChooserRequest *file_chooser;
        WebKitPermissionRequest *permission;
        WebKitContextMenu *context_menu;
    } native;
    GArray *context_menu_items;
    UiWebViewWpeRequest *next;
};

struct UiWebViewWpeBrowser {
    WPEDisplay *display;
    WebKitWebView *web_view;
    WPEView *view;
    WebKitInputMethodContext *input_method_context;
    const UiWebViewWpeCallbacks *callbacks;
    void *owner;
    guint load_changed_handler;
    guint load_failed_handler;
    guint create_handler;
    guint process_terminated_handler;
    guint frame_handler;
    guint close_handler;
    guint script_dialog_handler;
    guint file_chooser_handler;
    guint permission_handler;
    guint context_menu_handler;
    gulong pointer_lock_acquired_handler;
    gulong pointer_lock_released_handler;
    gboolean pointer_lock_handlers_registered;
    gulong focus_next_handler;
    gulong focus_previous_handler;
    gboolean focus_handlers_registered;
    gulong drag_start_handler;
    gboolean drag_handlers_registered;
    WPEClipboard *clipboard;
    WPEModifiers modifiers;
    double last_pointer_x;
    double last_pointer_y;
    gboolean has_pointer_position;
    guint pressed_pointer_buttons;
    gboolean host_context_menu;
    gboolean native_focused;
    gboolean clipboard_write_pending;
    gint64 clipboard_baseline_change_count;
    gint64 clipboard_write_deadline;
    gboolean pointer_locked;
    gboolean closing;
    uint64_t next_request_handle;
    UiWebViewWpeRequest *requests;
    UiWebViewWpeCookieOperation *cookie_operations;
};

enum {
    UI_WEBVIEW_COOKIE_READ = 1,
    UI_WEBVIEW_COOKIE_SET = 2,
    UI_WEBVIEW_COOKIE_CLEAR = 3,
};

struct UiWebViewWpeCookieOperation {
    uint64_t id;
    int kind;
    UiWebViewWpeBrowser *browser;
    void *owner;
    const UiWebViewWpeCallbacks *callbacks;
    GCancellable *cancellable;
    char *url;
    char *name;
    SoupCookie *cookie;
    GList *replacement;
    int completed;
    UiWebViewWpeCookieOperation *next;
};

void ui_webview_wpe_browser_free(UiWebViewWpeBrowser *browser);
void ui_webview_wpe_browser_pointer_cancel(UiWebViewWpeBrowser *browser);

static GQuark cursor_browser_quark;
static void (*original_cursor_from_name)(WPEView *, const char *);
static void (*original_cursor_from_bytes)(
    WPEView *,
    GBytes *,
    guint,
    guint,
    guint,
    guint,
    guint);

static void capture_cursor_from_name(WPEView *view, const char *name)
{
    UiWebViewWpeBrowser *browser =
        g_object_get_qdata(G_OBJECT(view), cursor_browser_quark);
    if (browser && !browser->closing) {
        if (g_strcmp0(name, "none") == 0)
            browser->callbacks->cursor_hidden(browser->owner);
        else
            browser->callbacks->cursor_named(browser->owner, name);
    }
    if (original_cursor_from_name)
        original_cursor_from_name(view, name);
}

static void capture_cursor_from_bytes(
    WPEView *view,
    GBytes *bytes,
    guint width,
    guint height,
    guint stride,
    guint hotspot_x,
    guint hotspot_y)
{
    UiWebViewWpeBrowser *browser =
        g_object_get_qdata(G_OBJECT(view), cursor_browser_quark);
    if (browser && !browser->closing) {
        gsize size = 0;
        const uint8_t *pixels = g_bytes_get_data(bytes, &size);
        browser->callbacks->cursor_custom(
            browser->owner,
            pixels,
            size,
            width,
            height,
            stride,
            hotspot_x,
            hotspot_y);
    }
    if (original_cursor_from_bytes)
        original_cursor_from_bytes(
            view,
            bytes,
            width,
            height,
            stride,
            hotspot_x,
            hotspot_y);
}

static void install_cursor_capture(UiWebViewWpeBrowser *browser)
{
    static gsize installed = 0;
    if (g_once_init_enter(&installed)) {
        cursor_browser_quark = g_quark_from_static_string(
            "ui-webview-wpe-browser");
        WPEViewClass *view_class = WPE_VIEW_CLASS(
            g_type_class_ref(WPE_TYPE_VIEW_HEADLESS));
        original_cursor_from_name = view_class->set_cursor_from_name;
        original_cursor_from_bytes = view_class->set_cursor_from_bytes;
        view_class->set_cursor_from_name = capture_cursor_from_name;
        view_class->set_cursor_from_bytes = capture_cursor_from_bytes;
        g_type_class_unref(view_class);
        g_once_init_leave(&installed, 1);
    }
    g_object_set_qdata(G_OBJECT(browser->view), cursor_browser_quark, browser);
}

G_DEFINE_TYPE(
    UiWebViewWpeInputMethodContext,
    ui_webview_wpe_input_method_context,
    WEBKIT_TYPE_INPUT_METHOD_CONTEXT)

static int input_purpose_code(WebKitInputPurpose purpose)
{
    switch (purpose) {
    case WEBKIT_INPUT_PURPOSE_DIGITS:
        return 2;
    case WEBKIT_INPUT_PURPOSE_NUMBER:
        return 1;
    case WEBKIT_INPUT_PURPOSE_PHONE:
        return 3;
    case WEBKIT_INPUT_PURPOSE_URL:
        return 4;
    case WEBKIT_INPUT_PURPOSE_EMAIL:
        return 5;
    case WEBKIT_INPUT_PURPOSE_PASSWORD:
        return 6;
    case WEBKIT_INPUT_PURPOSE_SEARCH:
        return 7;
    case WEBKIT_INPUT_PURPOSE_FREE_FORM:
    default:
        return 0;
    }
}

static void notify_ime_purpose(UiWebViewWpeInputMethodContext *context)
{
    if (!context->browser || context->browser->closing)
        return;
    context->browser->callbacks->ime_purpose_changed(
        context->browser->owner,
        input_purpose_code(
            webkit_input_method_context_get_input_purpose(
                WEBKIT_INPUT_METHOD_CONTEXT(context))));
}

static void ui_webview_wpe_input_method_context_finalize(GObject *object)
{
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)object;
    g_clear_pointer(&context->preedit, g_free);
    g_clear_pointer(&context->surrounding, g_free);
    G_OBJECT_CLASS(ui_webview_wpe_input_method_context_parent_class)->finalize(object);
}

static void ui_webview_wpe_input_method_context_set_enable_preedit(
    WebKitInputMethodContext *base,
    gboolean enabled)
{
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)base;
    context->enable_preedit = enabled;
}

static void ui_webview_wpe_input_method_context_get_preedit(
    WebKitInputMethodContext *base,
    char **text,
    GList **underlines,
    unsigned int *cursor_offset)
{
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)base;
    if (text)
        *text = g_strdup(context->preedit ? context->preedit : "");
    if (underlines)
        *underlines = NULL;
    if (cursor_offset)
        *cursor_offset = context->preedit_cursor;
}

static gboolean ui_webview_wpe_input_method_context_filter_key_event(
    WebKitInputMethodContext *base,
    void *event)
{
    (void)base;
    (void)event;
    // Host IME transactions enter through the public bridge below. This context
    // translates them into WebKit signals; it does not interpret key sequences.
    return FALSE;
}

static void ui_webview_wpe_input_method_context_notify_focus_in(
    WebKitInputMethodContext *base)
{
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)base;
    if (!context->browser || context->browser->closing)
        return;
    context->browser->callbacks->page_focus_changed(
        context->browser->owner,
        TRUE);
    notify_ime_purpose(context);
}

static void ui_webview_wpe_input_method_context_notify_focus_out(
    WebKitInputMethodContext *base)
{
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)base;
    g_clear_pointer(&context->surrounding, g_free);
    context->surrounding_length = 0;
    context->surrounding_cursor = 0;
    context->surrounding_anchor = 0;
    if (!context->browser || context->browser->closing)
        return;
    context->browser->callbacks->page_focus_changed(
        context->browser->owner,
        FALSE);
    context->browser->callbacks->ime_caret_changed(
        context->browser->owner,
        -1,
        -1,
        0,
        0);
    context->browser->callbacks->ime_surrounding_changed(
        context->browser->owner,
        NULL,
        0,
        0);
}

static void ui_webview_wpe_input_method_context_notify_cursor_area(
    WebKitInputMethodContext *base,
    int x,
    int y,
    int width,
    int height)
{
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)base;
    if (!context->browser || context->browser->closing)
        return;
    context->browser->callbacks->ime_caret_changed(
        context->browser->owner,
        x,
        y,
        width,
        height);
    notify_ime_purpose(context);
}

static void ui_webview_wpe_input_method_context_notify_surrounding(
    WebKitInputMethodContext *base,
    const char *text,
    unsigned int length,
    unsigned int cursor_index,
    unsigned int selection_index)
{
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)base;
    g_free(context->surrounding);
    context->surrounding = g_strndup(text ? text : "", length);
    context->surrounding_length = (unsigned int)strlen(context->surrounding);
    context->surrounding_cursor = MIN(cursor_index, context->surrounding_length);
    context->surrounding_anchor = MIN(selection_index, context->surrounding_length);
    if (!context->browser || context->browser->closing)
        return;
    context->browser->callbacks->ime_surrounding_changed(
        context->browser->owner,
        context->surrounding,
        context->surrounding_cursor,
        context->surrounding_anchor);
    notify_ime_purpose(context);
}

static void ui_webview_wpe_input_method_context_reset(
    WebKitInputMethodContext *base)
{
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)base;
    context->preedit_active = FALSE;
    context->preedit_cursor = 0;
    g_clear_pointer(&context->preedit, g_free);
}

static void ui_webview_wpe_input_method_context_class_init(
    UiWebViewWpeInputMethodContextClass *klass)
{
    GObjectClass *object_class = G_OBJECT_CLASS(klass);
    WebKitInputMethodContextClass *context_class =
        WEBKIT_INPUT_METHOD_CONTEXT_CLASS(klass);
    object_class->finalize = ui_webview_wpe_input_method_context_finalize;
    context_class->set_enable_preedit =
        ui_webview_wpe_input_method_context_set_enable_preedit;
    context_class->get_preedit =
        ui_webview_wpe_input_method_context_get_preedit;
    context_class->filter_key_event =
        ui_webview_wpe_input_method_context_filter_key_event;
    context_class->notify_focus_in =
        ui_webview_wpe_input_method_context_notify_focus_in;
    context_class->notify_focus_out =
        ui_webview_wpe_input_method_context_notify_focus_out;
    context_class->notify_cursor_area =
        ui_webview_wpe_input_method_context_notify_cursor_area;
    context_class->notify_surrounding =
        ui_webview_wpe_input_method_context_notify_surrounding;
    context_class->reset = ui_webview_wpe_input_method_context_reset;
}

static void ui_webview_wpe_input_method_context_init(
    UiWebViewWpeInputMethodContext *context)
{
    context->browser = NULL;
    context->preedit = NULL;
    context->preedit_cursor = 0;
    context->preedit_active = FALSE;
    context->enable_preedit = FALSE;
    context->surrounding = NULL;
    context->surrounding_length = 0;
    context->surrounding_cursor = 0;
    context->surrounding_anchor = 0;
}

static guint32 event_time(void)
{
    gint64 microseconds = g_get_monotonic_time();
    if (microseconds <= 0)
        return 0;
    return (guint32)((guint64)microseconds / 1000);
}

static WPEModifiers modifiers_from_bits(uint32_t bits)
{
    WPEModifiers modifiers = 0;
    if (bits & (1U << 0))
        modifiers |= WPE_MODIFIER_KEYBOARD_SHIFT;
    if (bits & (1U << 1))
        modifiers |= WPE_MODIFIER_KEYBOARD_CONTROL;
    if (bits & (1U << 2))
        modifiers |= WPE_MODIFIER_KEYBOARD_ALT;
    if (bits & (1U << 3))
        modifiers |= WPE_MODIFIER_KEYBOARD_META;
    if (bits & (1U << 4))
        modifiers |= WPE_MODIFIER_POINTER_BUTTON1;
    if (bits & (1U << 5))
        modifiers |= WPE_MODIFIER_POINTER_BUTTON2;
    if (bits & (1U << 6))
        modifiers |= WPE_MODIFIER_POINTER_BUTTON3;
    return modifiers;
}

static void dispatch_event(WPEView *view, WPEEvent *event)
{
    if (!view || !event)
        return;
    wpe_view_event(view, event);
    wpe_event_unref(event);
}

static void update_pointer_position(UiWebViewWpeBrowser *browser, double x, double y)
{
    browser->last_pointer_x = x;
    browser->last_pointer_y = y;
    browser->has_pointer_position = TRUE;
}

static guint keycode_for_keyval(WPEDisplay *display, guint keyval)
{
    WPEKeymap *keymap = wpe_display_get_keymap(display);
    WPEKeymapEntry *entries = NULL;
    guint count = 0;
    guint keycode = 0;
    if (keymap && wpe_keymap_get_entries_for_keyval(keymap, keyval, &entries, &count) && count)
        keycode = entries[0].keycode;
    g_free(entries);
    return keycode;
}

static void on_buffer_rendered(WPEView *view, WPEBuffer *buffer, gpointer user_data)
{
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser->closing && WPE_IS_BUFFER_DMA_BUF(buffer)) {
        WPEBufferDMABuf *dma_buffer = WPE_BUFFER_DMA_BUF(buffer);
        browser->callbacks->frame_rendered(
            browser->owner,
            wpe_buffer_get_width(buffer),
            wpe_buffer_get_height(buffer),
            wpe_buffer_dma_buf_get_format(dma_buffer),
            wpe_buffer_dma_buf_get_n_planes(dma_buffer),
            wpe_buffer_dma_buf_get_fd(dma_buffer, 0),
            wpe_buffer_dma_buf_get_offset(dma_buffer, 0),
            wpe_buffer_dma_buf_get_stride(dma_buffer, 0),
            wpe_buffer_dma_buf_get_modifier(dma_buffer));
    } else if (!browser->closing) {
        browser->callbacks->process_failed(
            browser->owner,
            "WPE produced a buffer that is not a single dma-buf carrier");
    }
    wpe_view_buffer_released(view, buffer);
}

static void on_load_changed(
    WebKitWebView *web_view,
    WebKitLoadEvent event,
    gpointer user_data)
{
    (void)web_view;
    UiWebViewWpeBrowser *browser = user_data;
    if (browser->closing)
        return;
    browser->callbacks->loading_changed(
        browser->owner,
        event != WEBKIT_LOAD_FINISHED);
}

static gboolean on_load_failed(
    WebKitWebView *web_view,
    WebKitLoadEvent event,
    const char *uri,
    GError *error,
    gpointer user_data)
{
    (void)event;
    (void)web_view;
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser->closing) {
        browser->callbacks->load_failed(
            browser->owner,
            uri ? uri : "",
            error ? error->message : "load failed");
    }
    return FALSE;
}

static WebKitWebView *on_create(
    WebKitWebView *web_view,
    WebKitNavigationAction *action,
    gpointer user_data)
{
    (void)web_view;
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser->closing) {
        WebKitURIRequest *request =
            webkit_navigation_action_get_request(action);
        const char *uri = request ? webkit_uri_request_get_uri(request) : "";
        const char *frame_name =
            webkit_navigation_action_get_frame_name(action);
        browser->callbacks->popup_requested(
            browser->owner,
            uri ? uri : "",
            frame_name ? frame_name : "",
            webkit_navigation_action_is_user_gesture(action));
    }
    return NULL;
}

static void on_process_terminated(
    WebKitWebView *web_view,
    WebKitWebProcessTerminationReason reason,
    gpointer user_data)
{
    (void)web_view;
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser->closing) {
        char *message = g_strdup_printf(
            "WPE web process terminated (%d)",
            (int)reason);
        browser->callbacks->process_failed(browser->owner, message);
        g_free(message);
    }
}

static void on_close(WebKitWebView *web_view, gpointer user_data)
{
    (void)web_view;
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser->closing) {
        browser->closing = TRUE;
        browser->callbacks->closed(browser->owner);
    }
}

static UiWebViewWpeRequest *register_request(
    UiWebViewWpeBrowser *browser,
    int kind)
{
    UiWebViewWpeRequest *request = g_new0(UiWebViewWpeRequest, 1);
    request->kind = kind;
    request->handle = ++browser->next_request_handle;
    request->next = browser->requests;
    browser->requests = request;
    return request;
}

static void free_request(UiWebViewWpeRequest *request)
{
    if (!request)
        return;
    if (request->kind == UI_WEBVIEW_REQUEST_CONTEXT_MENU
        && request->context_menu_items) {
        for (guint index = 0;
             index < request->context_menu_items->len;
             index++) {
            UiWebViewWpeContextMenuItemNative *entry = &g_array_index(
                request->context_menu_items,
                UiWebViewWpeContextMenuItemNative,
                index);
            g_free(entry->label);
            if (entry->item)
                g_object_unref(entry->item);
        }
    }
    g_clear_pointer(&request->native.context_menu, g_object_unref);
    g_clear_pointer(&request->context_menu_items, g_array_unref);
    g_free(request);
}

static UiWebViewWpeRequest *take_request(
    UiWebViewWpeBrowser *browser,
    uint64_t handle)
{
    UiWebViewWpeRequest **cursor = &browser->requests;
    while (*cursor) {
        UiWebViewWpeRequest *request = *cursor;
        if (request->handle == handle) {
            *cursor = request->next;
            request->next = NULL;
            return request;
        }
        cursor = &request->next;
    }
    return NULL;
}

static void complete_request(
    UiWebViewWpeRequest *request,
    gboolean accepted,
    const char *text,
    uint64_t command,
    const char *const *paths,
    size_t path_count,
    gboolean context_menu_response)
{
    if (!request)
        return;
    switch (request->kind) {
    case UI_WEBVIEW_REQUEST_JAVASCRIPT: {
        WebKitScriptDialog *dialog = request->native.javascript;
        WebKitScriptDialogType type = webkit_script_dialog_get_dialog_type(dialog);
        if (type == WEBKIT_SCRIPT_DIALOG_CONFIRM
            || type == WEBKIT_SCRIPT_DIALOG_BEFORE_UNLOAD_CONFIRM)
            webkit_script_dialog_confirm_set_confirmed(dialog, accepted);
        else if (type == WEBKIT_SCRIPT_DIALOG_PROMPT && accepted)
            webkit_script_dialog_prompt_set_text(dialog, text ? text : "");
        webkit_script_dialog_close(dialog);
        webkit_script_dialog_unref(dialog);
        break;
    }
    case UI_WEBVIEW_REQUEST_FILE_CHOOSER:
        if (accepted && paths && path_count) {
            const char **terminated = g_new0(const char *, path_count + 1);
            for (size_t index = 0; index < path_count; index++)
                terminated[index] = paths[index];
            webkit_file_chooser_request_select_files(
                request->native.file_chooser,
                terminated);
            g_free(terminated);
        } else {
            webkit_file_chooser_request_cancel(
                request->native.file_chooser);
        }
        g_object_unref(request->native.file_chooser);
        break;
    case UI_WEBVIEW_REQUEST_PERMISSION:
    case UI_WEBVIEW_REQUEST_POINTER_LOCK:
        if (accepted)
            webkit_permission_request_allow(request->native.permission);
        else
            webkit_permission_request_deny(request->native.permission);
        g_object_unref(request->native.permission);
        break;
    case UI_WEBVIEW_REQUEST_CONTEXT_MENU:
        if (!context_menu_response && accepted && command && request->context_menu_items) {
            for (guint index = 0;
                 index < request->context_menu_items->len;
                 index++) {
                UiWebViewWpeContextMenuItemNative *entry =
                    &g_array_index(
                        request->context_menu_items,
                        UiWebViewWpeContextMenuItemNative,
                        index);
                if (entry->id != command
                    || !WEBKIT_IS_CONTEXT_MENU_ITEM(entry->item))
                    continue;
                GAction *action =
                    webkit_context_menu_item_get_gaction(entry->item);
                if (action) {
                    g_action_activate(
                        action,
                        webkit_context_menu_item_get_gaction_target(
                            entry->item));
                }
                break;
            }
        }
        g_clear_pointer(
            &request->native.context_menu,
            g_object_unref);
        g_clear_pointer(&request->context_menu_items, g_array_unref);
        break;
    case UI_WEBVIEW_REQUEST_DRAG:
        break;
    default:
        break;
    }
    g_free(request);
}

static gboolean context_menu_item_checked(WebKitContextMenuItem *item)
{
    if (!WEBKIT_IS_CONTEXT_MENU_ITEM(item))
        return FALSE;
    GAction *action = webkit_context_menu_item_get_gaction(item);
    if (!action)
        return FALSE;
    GVariant *state = g_action_get_state(action);
    gboolean checked = state
        && g_variant_is_of_type(state, G_VARIANT_TYPE_BOOLEAN)
        && g_variant_get_boolean(state);
    g_clear_pointer(&state, g_variant_unref);
    return checked;
}

static gboolean context_menu_item_enabled(WebKitContextMenuItem *item)
{
    if (!WEBKIT_IS_CONTEXT_MENU_ITEM(item))
        return TRUE;
    GAction *action = webkit_context_menu_item_get_gaction(item);
    if (!action)
        return TRUE;
    return g_action_get_enabled(action);
}

static char *context_menu_item_label(WebKitContextMenuItem *item)
{
    if (!WEBKIT_IS_CONTEXT_MENU_ITEM(item))
        return NULL;
    const char *title = webkit_context_menu_item_get_title(item);
    if (!title)
        return NULL;
    char *label = g_strdup(title);
    gchar *scan = label;
    gchar *clean = label;
    for (; *scan; scan++) {
        if (*scan != '_') {
            *clean++ = *scan;
            continue;
        }
        if (*(scan + 1) == '_') {
            *clean++ = '_';
            scan++;
        }
    }
    *clean = '\0';
    return label;
}

static void collect_context_menu_items(
    WebKitContextMenu *menu,
    uint64_t parent,
    GArray *native_entries,
    GArray *portable_entries,
    uint64_t *next_id,
    guint *remaining)
{
    GList *items = webkit_context_menu_get_items(menu);
    for (GList *node = items;
         node && *remaining && WEBKIT_IS_CONTEXT_MENU_ITEM(node->data);
         node = node->next) {
        WebKitContextMenuItem *native = node->data;
        (*remaining)--;
        UiWebViewWpeContextMenuItem entry = {
            .id = 0,
            .parent = parent,
            .label = NULL,
            .kind = UI_WEBVIEW_CONTEXT_MENU_ITEM,
            .enabled = TRUE,
            .checked = FALSE,
        };
        if (webkit_context_menu_item_is_separator(native)) {
            entry.kind = UI_WEBVIEW_CONTEXT_MENU_SEPARATOR;
            entry.enabled = FALSE;
        } else {
            entry.id = ++(*next_id);
            entry.enabled = context_menu_item_enabled(native);
            entry.checked = context_menu_item_checked(native);
            WebKitContextMenu *submenu =
                webkit_context_menu_item_get_submenu(native);
            if (submenu)
                entry.kind = UI_WEBVIEW_CONTEXT_MENU_SUBMENU;
            UiWebViewWpeContextMenuItemNative saved = {
                .id = entry.id,
                .item = g_object_ref(native),
                .label = NULL,
            };
            saved.label = context_menu_item_label(native);
            if (saved.label)
                entry.label = saved.label;
            g_array_append_val(native_entries, saved);
        }
        g_array_append_val(portable_entries, entry);
        WebKitContextMenu *submenu =
            webkit_context_menu_item_get_submenu(native);
        if (submenu && *remaining) {
            collect_context_menu_items(
                submenu,
                entry.id,
                native_entries,
                portable_entries,
                next_id,
                remaining);
        }
    }
}

static gboolean on_context_menu(
    WebKitWebView *web_view,
    WebKitContextMenu *menu,
    WebKitHitTestResult *hit_test,
    gpointer user_data)
{
    (void)web_view;
    (void)hit_test;
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser
        || browser->closing
        || !browser->host_context_menu
        || !menu)
        return FALSE;
    UiWebViewWpeRequest *request =
        register_request(browser, UI_WEBVIEW_REQUEST_CONTEXT_MENU);
    request->native.context_menu = g_object_ref(menu);
    request->context_menu_items = g_array_new(
        FALSE,
        FALSE,
        sizeof(UiWebViewWpeContextMenuItemNative));
    GArray *entries = g_array_new(
        FALSE,
        FALSE,
        sizeof(UiWebViewWpeContextMenuItem));
    uint64_t next_id = 0;
    guint remaining = UI_WEBVIEW_MAX_CONTEXT_MENU_ITEMS;
    collect_context_menu_items(
        menu,
        0,
        request->context_menu_items,
        entries,
        &next_id,
        &remaining);
    if (!entries->len) {
        g_array_unref(entries);
        free_request(request);
        return FALSE;
    }
    gint x = 0;
    gint y = 0;
    if (!webkit_context_menu_get_position(menu, &x, &y)) {
        x = browser->has_pointer_position
            ? (gint)browser->last_pointer_x
            : 0;
        y = browser->has_pointer_position
            ? (gint)browser->last_pointer_y
            : 0;
    }
    browser->callbacks->context_menu(
        browser->owner,
        request->handle,
        x,
        y,
        (const UiWebViewWpeContextMenuItem *)entries->data,
        entries->len);
    g_array_unref(entries);
    return TRUE;
}

static gboolean on_script_dialog(
    WebKitWebView *web_view,
    WebKitScriptDialog *dialog,
    gpointer user_data)
{
    UiWebViewWpeBrowser *browser = user_data;
    if (browser->closing || !dialog)
        return FALSE;
    UiWebViewWpeRequest *request =
        register_request(browser, UI_WEBVIEW_REQUEST_JAVASCRIPT);
    request->native.javascript = webkit_script_dialog_ref(dialog);
    int kind = (int)webkit_script_dialog_get_dialog_type(dialog);
    const char *message = webkit_script_dialog_get_message(dialog);
    const char *default_text = "";
    if (kind == WEBKIT_SCRIPT_DIALOG_PROMPT)
        default_text = webkit_script_dialog_prompt_get_default_text(dialog);
    const char *uri = webkit_web_view_get_uri(web_view);
    browser->callbacks->requested(
        browser->owner,
        request->handle,
        UI_WEBVIEW_REQUEST_JAVASCRIPT,
        kind,
        message ? message : "",
        default_text ? default_text : "",
        uri ? uri : "",
        NULL,
        0);
    return TRUE;
}

static gboolean on_file_chooser(
    WebKitWebView *web_view,
    WebKitFileChooserRequest *chooser,
    gpointer user_data)
{
    (void)web_view;
    UiWebViewWpeBrowser *browser = user_data;
    if (browser->closing || !chooser)
        return FALSE;
    UiWebViewWpeRequest *request =
        register_request(browser, UI_WEBVIEW_REQUEST_FILE_CHOOSER);
    request->native.file_chooser = g_object_ref(chooser);
    const char *const *mime_types =
        webkit_file_chooser_request_get_mime_types(chooser);
    size_t count = 0;
    if (mime_types) {
        while (mime_types[count])
            count++;
    }
    browser->callbacks->requested(
        browser->owner,
        request->handle,
        UI_WEBVIEW_REQUEST_FILE_CHOOSER,
        webkit_file_chooser_request_get_select_multiple(chooser) ? 1 : 0,
        "",
        "",
        "",
        mime_types,
        count);
    return TRUE;
}

static gboolean on_permission_request(
    WebKitWebView *web_view,
    WebKitPermissionRequest *permission,
    gpointer user_data)
{
    (void)web_view;
    UiWebViewWpeBrowser *browser = user_data;
    if (browser->closing || !permission)
        return FALSE;
    UiWebViewWpeRequest *request = register_request(
        browser,
        WEBKIT_IS_POINTER_LOCK_PERMISSION_REQUEST(permission)
            ? UI_WEBVIEW_REQUEST_POINTER_LOCK
            : UI_WEBVIEW_REQUEST_PERMISSION);
    request->native.permission = g_object_ref(permission);
    const char *type_name = G_OBJECT_TYPE_NAME(permission);
    const char *values[] = {type_name ? type_name : "permission", NULL};
    const char *uri = webkit_web_view_get_uri(web_view);
    browser->callbacks->requested(
        browser->owner,
        request->handle,
        request->kind,
        0,
        "",
        "",
        uri ? uri : "",
        values,
        1);
    return TRUE;
}

static void cancel_requests(UiWebViewWpeBrowser *browser)
{
    while (browser->requests) {
        UiWebViewWpeRequest *request = browser->requests;
        browser->requests = request->next;
        request->next = NULL;
        complete_request(request, FALSE, NULL, 0, NULL, 0, FALSE);
    }
}

static void cancel_clipboard_write(UiWebViewWpeBrowser *browser)
{
    browser->clipboard_write_pending = FALSE;
    browser->clipboard_baseline_change_count = 0;
    browser->clipboard_write_deadline = 0;
}

static void begin_clipboard_write(
    UiWebViewWpeBrowser *browser,
    gboolean copy_or_cut)
{
    cancel_clipboard_write(browser);
    if (!copy_or_cut || !browser->clipboard || browser->closing)
        return;
    browser->clipboard_write_pending = TRUE;
    browser->clipboard_baseline_change_count =
        wpe_clipboard_get_change_count(browser->clipboard);
    browser->clipboard_write_deadline =
        g_get_monotonic_time() + UI_WEBVIEW_CLIPBOARD_WRITE_TIMEOUT;
}

static const char *clipboard_text_format(WPEClipboard *clipboard)
{
    const char *const *formats = wpe_clipboard_get_formats(clipboard);
    if (!formats)
        return NULL;
    for (const char *const *format = formats; *format; format++) {
        if (strcmp(*format, "text/plain;charset=utf-8") == 0)
            return *format;
    }
    for (const char *const *format = formats; *format; format++) {
        if (strcmp(*format, "text/plain") == 0
            || strcmp(*format, "UTF8_STRING") == 0)
            return *format;
    }
    return NULL;
}

static void poll_clipboard_write(UiWebViewWpeBrowser *browser)
{
    if (!browser || browser->closing || !browser->clipboard_write_pending)
        return;
    if (!browser->native_focused) {
        cancel_clipboard_write(browser);
        return;
    }
    if (g_get_monotonic_time() > browser->clipboard_write_deadline) {
        cancel_clipboard_write(browser);
        return;
    }
    if (wpe_clipboard_get_change_count(browser->clipboard)
        == browser->clipboard_baseline_change_count)
        return;

    const char *text = NULL;
    char *owned_text = NULL;
    WPEClipboardContent *content =
        wpe_clipboard_get_content(browser->clipboard);
    if (content)
        text = wpe_clipboard_content_get_text(content);
    if (!text) {
        const char *format = clipboard_text_format(browser->clipboard);
        if (format)
            owned_text = wpe_clipboard_read_text(
                browser->clipboard,
                format,
                NULL);
        text = owned_text;
    }
    cancel_clipboard_write(browser);
    if (text && text[0])
        browser->callbacks->clipboard_write(browser->owner, text);
    g_free(owned_text);
}

UiWebViewWpeDisplay *ui_webview_wpe_display_new(
    const char *data_directory,
    const char *cache_directory,
    char **error_message)
{
    if (!data_directory || !data_directory[0]
        || !cache_directory || !cache_directory[0]) {
        if (error_message)
            *error_message = g_strdup(
                "WPE needs explicit persistent data and cache directories");
        return NULL;
    }
    GError *error = NULL;
    WPEDisplay *display = wpe_display_headless_new();
    if (!display) {
        if (error_message)
            *error_message = g_strdup("could not create the WPE headless display");
        return NULL;
    }
    if (!wpe_display_connect(display, &error)) {
        if (error_message)
            *error_message = g_strdup(error ? error->message : "could not connect WPE display");
        g_clear_error(&error);
        g_object_unref(display);
        return NULL;
    }
    wpe_display_set_primary(display);
    WebKitNetworkSession *network_session =
        webkit_network_session_new(data_directory, cache_directory);
    if (!network_session) {
        if (error_message)
            *error_message = g_strdup(
                "could not create the persistent WPE network session");
        g_object_unref(display);
        return NULL;
    }
    WebKitCookieManager *cookies =
        webkit_network_session_get_cookie_manager(network_session);
    if (!cookies) {
        if (error_message)
            *error_message = g_strdup(
                "the persistent WPE network session has no cookie manager");
        g_object_unref(network_session);
        g_object_unref(display);
        return NULL;
    }
    char *cookie_file = g_build_filename(
        data_directory,
        "cookies.sqlite",
        NULL);
    webkit_cookie_manager_set_persistent_storage(
        cookies,
        cookie_file,
        WEBKIT_COOKIE_PERSISTENT_STORAGE_SQLITE);
    g_free(cookie_file);
    UiWebViewWpeDisplay *runtime = g_new0(UiWebViewWpeDisplay, 1);
    runtime->display = display;
    runtime->network_session = network_session;
    return runtime;
}

void ui_webview_wpe_display_free(UiWebViewWpeDisplay *runtime)
{
    if (!runtime)
        return;
    if (runtime->network_session)
        g_object_unref(runtime->network_session);
    if (runtime->display)
        g_object_unref(runtime->display);
    g_free(runtime);
}

static void notify_pointer_lock(UiWebViewWpeBrowser *browser, gboolean locked)
{
    if (browser->pointer_locked == locked)
        return;
    browser->pointer_locked = locked;
    browser->callbacks->pointer_lock_changed(browser->owner, locked);
}

static void release_pointer_lock(UiWebViewWpeBrowser *browser)
{
    if (!browser || !browser->pointer_locked)
        return;
    notify_pointer_lock(browser, FALSE);
    wpe_view_unlock_pointer(browser->view);
    webkit_web_view_evaluate_javascript(
        browser->web_view,
        "if (document.pointerLockElement)"
        " document.exitPointerLock();",
        -1,
        UI_WEBVIEW_POINTER_LOCK_WORLD,
        NULL,
        NULL,
        NULL,
        NULL);
}

static void on_pointer_lock_acquired(
    WebKitUserContentManager *manager,
    gpointer script_result,
    gpointer user_data)
{
    (void)manager;
    (void)script_result;
    notify_pointer_lock(user_data, TRUE);
}

static void on_pointer_lock_released(
    WebKitUserContentManager *manager,
    gpointer script_result,
    gpointer user_data)
{
    (void)manager;
    (void)script_result;
    notify_pointer_lock(user_data, FALSE);
}

static gboolean install_pointer_lock_events(
    UiWebViewWpeBrowser *browser,
    char **error_message)
{
    WebKitUserContentManager *manager =
        webkit_web_view_get_user_content_manager(browser->web_view);
    if (!manager) {
        if (error_message)
            *error_message = g_strdup("WebKitWebView has no user-content manager");
        return FALSE;
    }
    browser->pointer_lock_acquired_handler = g_signal_connect(
        manager,
        "script-message-received::" UI_WEBVIEW_POINTER_LOCK_ACQUIRED,
        G_CALLBACK(on_pointer_lock_acquired),
        browser);
    browser->pointer_lock_released_handler = g_signal_connect(
        manager,
        "script-message-received::" UI_WEBVIEW_POINTER_LOCK_RELEASED,
        G_CALLBACK(on_pointer_lock_released),
        browser);
    if (!webkit_user_content_manager_register_script_message_handler(
            manager,
            UI_WEBVIEW_POINTER_LOCK_ACQUIRED,
            UI_WEBVIEW_POINTER_LOCK_WORLD)
        || !webkit_user_content_manager_register_script_message_handler(
            manager,
            UI_WEBVIEW_POINTER_LOCK_RELEASED,
            UI_WEBVIEW_POINTER_LOCK_WORLD)) {
        webkit_user_content_manager_unregister_script_message_handler(
            manager,
            UI_WEBVIEW_POINTER_LOCK_ACQUIRED,
            UI_WEBVIEW_POINTER_LOCK_WORLD);
        webkit_user_content_manager_unregister_script_message_handler(
            manager,
            UI_WEBVIEW_POINTER_LOCK_RELEASED,
            UI_WEBVIEW_POINTER_LOCK_WORLD);
        g_signal_handler_disconnect(
            manager,
            browser->pointer_lock_acquired_handler);
        g_signal_handler_disconnect(
            manager,
            browser->pointer_lock_released_handler);
        browser->pointer_lock_acquired_handler = 0;
        browser->pointer_lock_released_handler = 0;
        if (error_message)
            *error_message = g_strdup(
                "could not register WPE pointer-lock script messages");
        return FALSE;
    }
    browser->pointer_lock_handlers_registered = TRUE;
    WebKitUserScript *script = webkit_user_script_new_for_world(
        pointer_lock_script,
        WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
        WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START,
        UI_WEBVIEW_POINTER_LOCK_WORLD,
        NULL,
        NULL);
    if (!script) {
        if (error_message)
            *error_message = g_strdup(
                "could not create the WPE pointer-lock observer");
        return FALSE;
    }
    webkit_user_content_manager_add_script(manager, script);
    webkit_user_script_unref(script);
    return TRUE;
}

static void on_focus_next(
    WebKitUserContentManager *manager,
    gpointer script_result,
    gpointer user_data)
{
    (void)manager;
    (void)script_result;
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser->closing)
        browser->callbacks->focus_move_requested(browser->owner, TRUE);
}

static void on_focus_previous(
    WebKitUserContentManager *manager,
    gpointer script_result,
    gpointer user_data)
{
    (void)manager;
    (void)script_result;
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser->closing)
        browser->callbacks->focus_move_requested(browser->owner, FALSE);
}

static gboolean install_focus_boundary(
    UiWebViewWpeBrowser *browser,
    char **error_message)
{
    WebKitUserContentManager *manager =
        webkit_web_view_get_user_content_manager(browser->web_view);
    if (!manager) {
        if (error_message)
            *error_message = g_strdup("WebKitWebView has no user-content manager");
        return FALSE;
    }
    browser->focus_next_handler = g_signal_connect(
        manager,
        "script-message-received::" UI_WEBVIEW_FOCUS_NEXT,
        G_CALLBACK(on_focus_next),
        browser);
    browser->focus_previous_handler = g_signal_connect(
        manager,
        "script-message-received::" UI_WEBVIEW_FOCUS_PREVIOUS,
        G_CALLBACK(on_focus_previous),
        browser);
    if (!webkit_user_content_manager_register_script_message_handler(
            manager,
            UI_WEBVIEW_FOCUS_NEXT,
            UI_WEBVIEW_FOCUS_WORLD)
        || !webkit_user_content_manager_register_script_message_handler(
            manager,
            UI_WEBVIEW_FOCUS_PREVIOUS,
            UI_WEBVIEW_FOCUS_WORLD)) {
        webkit_user_content_manager_unregister_script_message_handler(
            manager,
            UI_WEBVIEW_FOCUS_NEXT,
            UI_WEBVIEW_FOCUS_WORLD);
        webkit_user_content_manager_unregister_script_message_handler(
            manager,
            UI_WEBVIEW_FOCUS_PREVIOUS,
            UI_WEBVIEW_FOCUS_WORLD);
        g_signal_handler_disconnect(manager, browser->focus_next_handler);
        g_signal_handler_disconnect(manager, browser->focus_previous_handler);
        browser->focus_next_handler = 0;
        browser->focus_previous_handler = 0;
        if (error_message)
            *error_message = g_strdup(
                "could not register WPE focus-boundary script messages");
        return FALSE;
    }
    browser->focus_handlers_registered = TRUE;
    WebKitUserScript *script = webkit_user_script_new_for_world(
        focus_boundary_script,
        WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
        WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_END,
        UI_WEBVIEW_FOCUS_WORLD,
        NULL,
        NULL);
    if (!script) {
        if (error_message)
            *error_message = g_strdup(
                "could not create the WPE focus-boundary observer");
        return FALSE;
    }
    webkit_user_content_manager_add_script(manager, script);
    webkit_user_script_unref(script);
    return TRUE;
}

static void on_drag_start(
    WebKitUserContentManager *manager,
    gpointer script_result,
    gpointer user_data)
{
    (void)manager;
    UiWebViewWpeBrowser *browser = user_data;
    if (!browser || browser->closing)
        return;
    char *json = jsc_value_to_string(script_result);
    if (!json)
        return;
    UiWebViewWpeRequest *request = register_request(browser, UI_WEBVIEW_REQUEST_DRAG);
    browser->callbacks->requested(
        browser->owner,
        request->handle,
        UI_WEBVIEW_REQUEST_DRAG,
                1,
        json,
        NULL,
        NULL,
        NULL,
        0);
    g_free(json);
}

static gboolean install_drag_source(
    UiWebViewWpeBrowser *browser,
    char **error_message)
{
    WebKitUserContentManager *manager =
        webkit_web_view_get_user_content_manager(browser->web_view);
    if (!manager) {
        if (error_message)
            *error_message = g_strdup("WebKitWebView has no user-content manager");
        return FALSE;
    }
    browser->drag_start_handler = g_signal_connect(
        manager,
        "script-message-received::" UI_WEBVIEW_DRAG_START,
        G_CALLBACK(on_drag_start),
        browser);
    if (!webkit_user_content_manager_register_script_message_handler(
            manager, UI_WEBVIEW_DRAG_START, UI_WEBVIEW_DRAG_WORLD)) {
        g_signal_handler_disconnect(manager, browser->drag_start_handler);
        browser->drag_start_handler = 0;
        if (error_message)
            *error_message = g_strdup("could not register WPE drag script message");
        return FALSE;
    }
    browser->drag_handlers_registered = TRUE;
    WebKitUserScript *script = webkit_user_script_new_for_world(
        drag_source_script,
        WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
        WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_END,
        UI_WEBVIEW_DRAG_WORLD,
        NULL,
        NULL);
    if (!script) {
        if (error_message)
            *error_message = g_strdup("could not create the WPE drag observer");
        return FALSE;
    }
    webkit_user_content_manager_add_script(manager, script);
    webkit_user_script_unref(script);
    script = webkit_user_script_new(
        drag_target_script,
        WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES,
        WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_END,
        NULL,
        NULL);
    if (!script) {
        if (error_message)
            *error_message = g_strdup("could not create the WPE drop target");
        return FALSE;
    }
    webkit_user_content_manager_add_script(manager, script);
    webkit_user_script_unref(script);
    return TRUE;
}

void ui_webview_wpe_browser_evaluate(
    UiWebViewWpeBrowser *browser,
    const char *script,
    gssize length)
{
    if (!browser || browser->closing || !script)
        return;
    webkit_web_view_evaluate_javascript(
        browser->web_view,
        script,
        length,
        NULL,
        NULL,
        NULL,
        NULL,
        NULL);
}

UiWebViewWpeBrowser *ui_webview_wpe_browser_new(
    UiWebViewWpeDisplay *runtime,
    const UiWebViewWpeCallbacks *callbacks,
    void *owner,
    char **error_message)
{
    if (!runtime || !runtime->display || !runtime->network_session || !callbacks) {
        if (error_message)
            *error_message = g_strdup("invalid WPE browser arguments");
        return NULL;
    }
    UiWebViewWpeBrowser *browser = g_new0(UiWebViewWpeBrowser, 1);
    browser->display = runtime->display;
    browser->callbacks = callbacks;
    browser->owner = owner;
    browser->web_view = WEBKIT_WEB_VIEW(g_object_new(
        WEBKIT_TYPE_WEB_VIEW,
        "display", runtime->display,
        "network-session", runtime->network_session,
        NULL));
    if (!browser->web_view) {
        if (error_message)
            *error_message = g_strdup("could not create WebKitWebView");
        g_free(browser);
        return NULL;
    }
    if (!install_pointer_lock_events(browser, error_message)) {
        ui_webview_wpe_browser_free(browser);
        return NULL;
    }
    if (!install_focus_boundary(browser, error_message)) {
        ui_webview_wpe_browser_free(browser);
        return NULL;
    }
    if (!install_drag_source(browser, error_message)) {
        ui_webview_wpe_browser_free(browser);
        return NULL;
    }
    browser->view = webkit_web_view_get_wpe_view(browser->web_view);
    if (!browser->view) {
        if (error_message)
            *error_message = g_strdup("WebKitWebView did not expose a WPEView");
        ui_webview_wpe_browser_free(browser);
        return NULL;
    }
    install_cursor_capture(browser);
    browser->load_changed_handler = g_signal_connect(
        browser->web_view, "load-changed", G_CALLBACK(on_load_changed), browser);
    browser->load_failed_handler = g_signal_connect(
        browser->web_view, "load-failed", G_CALLBACK(on_load_failed), browser);
    browser->create_handler = g_signal_connect(
        browser->web_view, "create", G_CALLBACK(on_create), browser);
    browser->process_terminated_handler = g_signal_connect(
        browser->web_view, "web-process-terminated",
        G_CALLBACK(on_process_terminated), browser);
    browser->close_handler = g_signal_connect(
        browser->web_view, "close", G_CALLBACK(on_close), browser);
    browser->script_dialog_handler = g_signal_connect(
        browser->web_view,
        "script-dialog",
        G_CALLBACK(on_script_dialog),
        browser);
    browser->file_chooser_handler = g_signal_connect(
        browser->web_view,
        "run-file-chooser",
        G_CALLBACK(on_file_chooser),
        browser);
    browser->permission_handler = g_signal_connect(
        browser->web_view,
        "permission-request",
        G_CALLBACK(on_permission_request),
        browser);
    browser->context_menu_handler = g_signal_connect(
        browser->web_view,
        "context-menu",
        G_CALLBACK(on_context_menu),
        browser);
    browser->clipboard = wpe_display_get_clipboard(browser->display);
    browser->frame_handler = g_signal_connect(
        browser->view, "buffer-rendered", G_CALLBACK(on_buffer_rendered), browser);
    WebKitSettings *settings = webkit_web_view_get_settings(browser->web_view);
    if (settings)
        webkit_settings_set_javascript_can_access_clipboard(settings, FALSE);
    UiWebViewWpeInputMethodContext *input_method_context =
        g_object_new(ui_webview_wpe_input_method_context_get_type(), NULL);
    input_method_context->browser = browser;
    browser->input_method_context =
        WEBKIT_INPUT_METHOD_CONTEXT(input_method_context);
    webkit_web_view_set_input_method_context(
        browser->web_view,
        browser->input_method_context);
    wpe_view_set_visible(browser->view, TRUE);
    wpe_view_map(browser->view);
    return browser;
}

void ui_webview_wpe_browser_navigate(
    UiWebViewWpeBrowser *browser,
    const char *uri)
{
    if (browser && !browser->closing && uri)
        webkit_web_view_load_uri(browser->web_view, uri);
}

void ui_webview_wpe_browser_resize(
    UiWebViewWpeBrowser *browser,
    int width,
    int height,
    double scale)
{
    if (!browser || browser->closing)
        return;
    WPEToplevel *toplevel = wpe_view_get_toplevel(browser->view);
    if (toplevel)
        wpe_toplevel_scale_changed(toplevel, scale);
    wpe_view_resized(browser->view, width, height);
}

void ui_webview_wpe_browser_set_visible(
    UiWebViewWpeBrowser *browser,
    gboolean visible)
{
    if (!browser || browser->closing)
        return;
    wpe_view_set_visible(browser->view, visible);
    if (visible) {
        wpe_view_map(browser->view);
        if (browser->native_focused)
            wpe_view_focus_in(browser->view);
    } else {
        ui_webview_wpe_browser_pointer_cancel(browser);
        release_pointer_lock(browser);
        cancel_clipboard_write(browser);
        if (browser->native_focused)
            wpe_view_focus_out(browser->view);
        wpe_view_unmap(browser->view);
    }
}

void ui_webview_wpe_browser_set_context_menu_mode(
    UiWebViewWpeBrowser *browser,
    gboolean host)
{
    if (browser && !browser->closing)
        browser->host_context_menu = host;
}

void ui_webview_wpe_browser_set_focus(
    UiWebViewWpeBrowser *browser,
    gboolean focused)
{
    if (!browser || browser->closing)
        return;
    browser->native_focused = focused;
    if (!focused) {
        ui_webview_wpe_browser_pointer_cancel(browser);
        release_pointer_lock(browser);
        cancel_clipboard_write(browser);
        wpe_view_focus_out(browser->view);
    } else {
        wpe_view_focus_in(browser->view);
    }
}

void ui_webview_wpe_browser_set_modifiers(
    UiWebViewWpeBrowser *browser,
    uint32_t bits)
{
    if (browser)
        browser->modifiers = modifiers_from_bits(bits);
}

void ui_webview_wpe_browser_pointer_move(
    UiWebViewWpeBrowser *browser,
    double x,
    double y,
    gboolean leave)
{
    if (!browser || browser->closing)
        return;
    if (leave) {
        ui_webview_wpe_browser_pointer_cancel(browser);
        return;
    }
    double delta_x = 0;
    double delta_y = 0;
    if (browser->has_pointer_position) {
        delta_x = x - browser->last_pointer_x;
        delta_y = y - browser->last_pointer_y;
    }
    WPEEvent *event = wpe_event_pointer_move_new(
        WPE_EVENT_POINTER_MOVE,
        browser->view,
        WPE_INPUT_SOURCE_MOUSE,
        event_time(),
        browser->modifiers,
        x,
        y,
        delta_x,
        delta_y);
    dispatch_event(browser->view, event);
    update_pointer_position(browser, x, y);
}

void ui_webview_wpe_browser_pointer_motion(
    UiWebViewWpeBrowser *browser,
    double delta_x,
    double delta_y)
{
    if (!browser || browser->closing)
        return;
    double x = browser->has_pointer_position ? browser->last_pointer_x : 0;
    double y = browser->has_pointer_position ? browser->last_pointer_y : 0;
    WPEEvent *event = wpe_event_pointer_move_new(
        WPE_EVENT_POINTER_MOVE,
        browser->view,
        WPE_INPUT_SOURCE_MOUSE,
        event_time(),
        browser->modifiers,
        x,
        y,
        delta_x,
        delta_y);
    dispatch_event(browser->view, event);
    update_pointer_position(browser, x + delta_x, y + delta_y);
}

void ui_webview_wpe_browser_pointer_cancel(UiWebViewWpeBrowser *browser)
{
    if (!browser || browser->closing)
        return;
    if (browser->has_pointer_position) {
        const guint buttons[] = {1, 2, 3};
        for (size_t index = 0; index < G_N_ELEMENTS(buttons); index++) {
            guint button = buttons[index];
            if (!(browser->pressed_pointer_buttons & (1u << (button - 1))))
                continue;
            WPEEvent *event = wpe_event_pointer_button_new(
                WPE_EVENT_POINTER_UP,
                browser->view,
                WPE_INPUT_SOURCE_MOUSE,
                event_time(),
                browser->modifiers,
                button,
                browser->last_pointer_x,
                browser->last_pointer_y,
                0);
            dispatch_event(browser->view, event);
        }
    }
    browser->pressed_pointer_buttons = 0;
    browser->modifiers &=
        WPE_MODIFIER_KEYBOARD_SHIFT |
        WPE_MODIFIER_KEYBOARD_CONTROL |
        WPE_MODIFIER_KEYBOARD_ALT |
        WPE_MODIFIER_KEYBOARD_META |
        WPE_MODIFIER_KEYBOARD_CAPS_LOCK;
    if (browser->has_pointer_position) {
        WPEEvent *event = wpe_event_pointer_move_new(
            WPE_EVENT_POINTER_LEAVE,
            browser->view,
            WPE_INPUT_SOURCE_MOUSE,
            event_time(),
            browser->modifiers,
            browser->last_pointer_x,
            browser->last_pointer_y,
            0,
            0);
        dispatch_event(browser->view, event);
    }
    browser->has_pointer_position = FALSE;
}

void ui_webview_wpe_browser_pointer_button(
    UiWebViewWpeBrowser *browser,
    double x,
    double y,
    guint button,
    gboolean pressed,
    guint press_count)
{
    if (!browser || browser->closing)
        return;
    update_pointer_position(browser, x, y);
    guint bit = 1u << (button - 1);
    if (pressed)
        browser->pressed_pointer_buttons |= bit;
    else
        browser->pressed_pointer_buttons &= ~bit;
    guint count = pressed ? press_count : 0;
    WPEEvent *event = wpe_event_pointer_button_new(
        pressed ? WPE_EVENT_POINTER_DOWN : WPE_EVENT_POINTER_UP,
        browser->view,
        WPE_INPUT_SOURCE_MOUSE,
        event_time(),
        browser->modifiers,
        button,
        x,
        y,
        count);
    dispatch_event(browser->view, event);
}

static gboolean scroll_is_precise(guint32 precision)
{
    switch (precision) {
    case UI_WEBVIEW_SCROLL_PRECISION_UNKNOWN:
    case UI_WEBVIEW_SCROLL_PRECISION_PRECISE:
        return TRUE;
    case UI_WEBVIEW_SCROLL_PRECISION_DISCRETE:
    default:
        return FALSE;
    }
}

static WPEInputSource scroll_input_source(guint32 source)
{
    switch (source) {
    case UI_WEBVIEW_SCROLL_SOURCE_FINGER:
    case UI_WEBVIEW_SCROLL_SOURCE_CONTINUOUS:
        return WPE_INPUT_SOURCE_TOUCHPAD;
    case UI_WEBVIEW_SCROLL_SOURCE_UNKNOWN:
    case UI_WEBVIEW_SCROLL_SOURCE_WHEEL:
    case UI_WEBVIEW_SCROLL_SOURCE_WHEEL_TILT:
    default:
        return WPE_INPUT_SOURCE_MOUSE;
    }
}

void ui_webview_wpe_browser_scroll(
    UiWebViewWpeBrowser *browser,
    double x,
    double y,
    double delta_x,
    double delta_y,
    guint32 time,
    gboolean has_time,
    guint32 source,
    guint32 precision,
    gboolean stop)
{
    if (!browser || browser->closing)
        return;
    update_pointer_position(browser, x, y);
    gboolean precise = scroll_is_precise(precision);
    double scale = precise
        ? 1.0 / UI_WEBVIEW_SCROLL_PRECISE_PIXEL_MULTIPLIER
        : 1.0 / UI_WEBVIEW_SCROLL_PIXELS_PER_LINE;
    WPEEvent *event = wpe_event_scroll_new(
        browser->view,
        scroll_input_source(source),
        has_time ? time : event_time(),
        browser->modifiers,
        -delta_x * scale,
        -delta_y * scale,
        precise,
        stop,
        x,
        y);
    dispatch_event(browser->view, event);
}

void ui_webview_wpe_browser_key(
    UiWebViewWpeBrowser *browser,
    guint keyval,
    gboolean pressed)
{
    if (!browser || browser->closing)
        return;
    guint keycode = keycode_for_keyval(browser->display, keyval);
    WPEEvent *event = wpe_event_keyboard_new(
        pressed ? WPE_EVENT_KEYBOARD_KEY_DOWN : WPE_EVENT_KEYBOARD_KEY_UP,
        browser->view,
        WPE_INPUT_SOURCE_KEYBOARD,
        event_time(),
        browser->modifiers,
        keycode,
        keyval);
    dispatch_event(browser->view, event);
}

void ui_webview_wpe_browser_unicode_key(
    UiWebViewWpeBrowser *browser,
    uint32_t character,
    gboolean pressed)
{
    guint keyval = wpe_unicode_to_keyval((gunichar)character);
    ui_webview_wpe_browser_key(browser, keyval, pressed);
}

void ui_webview_wpe_browser_text(
    UiWebViewWpeBrowser *browser,
    const char *text)
{
    if (!browser || browser->closing || !text)
        return;
    const char *cursor = text;
    while (*cursor) {
        gunichar character = g_utf8_get_char_validated(cursor, -1);
        if (character == (gunichar)-1 || character == (gunichar)-2)
            break;
        guint keyval = wpe_unicode_to_keyval(character);
        ui_webview_wpe_browser_key(browser, keyval, TRUE);
        ui_webview_wpe_browser_key(browser, keyval, FALSE);
        cursor = g_utf8_next_char(cursor);
    }
}

static guint utf16_length(const char *text, gsize length)
{
    guint units = 0;
    const char *cursor = text;
    const char *end = text + length;
    while (cursor < end) {
        gunichar character = g_utf8_get_char_validated(cursor, end - cursor);
        if (character == (gunichar)-1 || character == (gunichar)-2)
            break;
        units += character > 0xffff ? 2 : 1;
        cursor = g_utf8_next_char(cursor);
    }
    return units;
}

static guint floor_utf8_boundary(const char *text, guint length, guint offset)
{
    offset = MIN(offset, length);
    while (offset > 0 && (text[offset] & 0xc0) == 0x80)
        offset--;
    return offset;
}

static guint ceil_utf8_boundary(const char *text, guint length, guint offset)
{
    offset = MIN(offset, length);
    while (offset < length && (text[offset] & 0xc0) == 0x80)
        offset++;
    return offset;
}

static void ui_webview_wpe_browser_ime_delete(
    UiWebViewWpeBrowser *browser,
    unsigned int bytes_before,
    unsigned int bytes_after)
{
    if (!browser || browser->closing || !browser->input_method_context)
        return;
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)browser->input_method_context;
    if (!context->surrounding || context->surrounding_length == 0)
        return;
    guint length = context->surrounding_length;
    guint selection_start = MIN(
        context->surrounding_cursor,
        context->surrounding_anchor);
    guint selection_end = MAX(
        context->surrounding_cursor,
        context->surrounding_anchor);
    selection_start = floor_utf8_boundary(
        context->surrounding,
        length,
        selection_start);
    selection_end = ceil_utf8_boundary(
        context->surrounding,
        length,
        selection_end);

    guint start = floor_utf8_boundary(
        context->surrounding,
        length,
        selection_start > bytes_before
            ? selection_start - bytes_before
            : 0);
    if (start < selection_start) {
        guint before = utf16_length(
            context->surrounding + start,
            selection_start - start);
        guint start_units = utf16_length(
            context->surrounding,
            start);
        guint selection_units = utf16_length(
            context->surrounding,
            selection_start);
        gint offset = start_units < selection_units
            ? -(gint)(selection_units - start_units)
            : 0;
        if (before)
            g_signal_emit_by_name(
                context,
                "delete-surrounding",
                offset,
                before);
    }

    guint end = ceil_utf8_boundary(
        context->surrounding,
        length,
        MIN(
            length,
            selection_end > G_MAXUINT - bytes_after
                ? length
                : selection_end + bytes_after));
    if (selection_end < end) {
        guint after = utf16_length(
            context->surrounding + selection_end,
            end - selection_end);
        guint selection_units = utf16_length(
            context->surrounding,
            selection_start);
        guint end_start_units = utf16_length(
            context->surrounding,
            selection_end);
        gint offset = end_start_units > selection_units
            ? (gint)(end_start_units - selection_units)
            : 0;
        if (after)
            g_signal_emit_by_name(
                context,
                "delete-surrounding",
                offset,
                after);
    }
}

static void ui_webview_wpe_browser_ime_commit(
    UiWebViewWpeBrowser *browser,
    const char *text)
{
    if (!browser || browser->closing || !browser->input_method_context || !text)
        return;
    g_signal_emit_by_name(browser->input_method_context, "committed", text);
}

static void ui_webview_wpe_browser_ime_preedit(
    UiWebViewWpeBrowser *browser,
    const char *text,
    unsigned int cursor,
    gboolean active)
{
    if (!browser || browser->closing || !browser->input_method_context)
        return;
    UiWebViewWpeInputMethodContext *context =
        (UiWebViewWpeInputMethodContext *)browser->input_method_context;
    gboolean had_preedit = context->preedit_active;
    gchar *next = g_strdup(text ? text : "");
    g_free(context->preedit);
    context->preedit = next;
    context->preedit_cursor = MIN(cursor, (unsigned int)strlen(next));
    while (context->preedit_cursor > 0
           && (next[context->preedit_cursor] & 0xc0) == 0x80)
        context->preedit_cursor--;
    context->preedit_active = active && next[0] != '\0';
    if (context->preedit_active && !had_preedit)
        g_signal_emit_by_name(context, "preedit-started");
    if (context->preedit_active)
        g_signal_emit_by_name(context, "preedit-changed");
    else if (had_preedit)
        g_signal_emit_by_name(context, "preedit-finished");
}

static gboolean execute_editing_command(
    UiWebViewWpeBrowser *browser,
    const char *command,
    gboolean copy_or_cut)
{
    if (!browser || browser->closing || !command)
        return FALSE;
    begin_clipboard_write(browser, copy_or_cut);
    webkit_web_view_execute_editing_command(browser->web_view, command);
    return TRUE;
}

gboolean ui_webview_wpe_browser_copy(UiWebViewWpeBrowser *browser)
{
    return execute_editing_command(
        browser,
        WEBKIT_EDITING_COMMAND_COPY,
        TRUE);
}

gboolean ui_webview_wpe_browser_cut(UiWebViewWpeBrowser *browser)
{
    return execute_editing_command(
        browser,
        WEBKIT_EDITING_COMMAND_CUT,
        TRUE);
}

gboolean ui_webview_wpe_browser_paste(UiWebViewWpeBrowser *browser)
{
    return execute_editing_command(
        browser,
        WEBKIT_EDITING_COMMAND_PASTE,
        FALSE);
}

gboolean ui_webview_wpe_browser_select_all(UiWebViewWpeBrowser *browser)
{
    return execute_editing_command(
        browser,
        WEBKIT_EDITING_COMMAND_SELECT_ALL,
        FALSE);
}

gboolean ui_webview_wpe_browser_undo(UiWebViewWpeBrowser *browser)
{
    return execute_editing_command(
        browser,
        WEBKIT_EDITING_COMMAND_UNDO,
        FALSE);
}

gboolean ui_webview_wpe_browser_redo(UiWebViewWpeBrowser *browser)
{
    return execute_editing_command(
        browser,
        WEBKIT_EDITING_COMMAND_REDO,
        FALSE);
}

void ui_webview_wpe_browser_ime(
    UiWebViewWpeBrowser *browser,
    const char *commit,
    const char *preedit,
    unsigned int cursor,
    gboolean active,
    unsigned int delete_before,
    unsigned int delete_after)
{
    if (!browser || browser->closing || !browser->input_method_context)
        return;
    if (delete_before || delete_after)
        ui_webview_wpe_browser_ime_delete(
            browser,
            delete_before,
            delete_after);
    if (commit)
        ui_webview_wpe_browser_ime_commit(browser, commit);
    ui_webview_wpe_browser_ime_preedit(browser, preedit, cursor, active);
}

void ui_webview_wpe_browser_poll(UiWebViewWpeBrowser *browser)
{
    poll_clipboard_write(browser);
}

void ui_webview_wpe_browser_paste_text(
    UiWebViewWpeBrowser *browser,
    const char *text)
{
    if (!browser || browser->closing || !text)
        return;
    cancel_clipboard_write(browser);
    WPEClipboard *clipboard = browser->clipboard;
    if (!clipboard)
        return;
    WPEClipboardContent *content = wpe_clipboard_content_new();
    wpe_clipboard_content_set_text(content, text);
    wpe_clipboard_set_content(clipboard, content);
    wpe_clipboard_content_unref(content);
    execute_editing_command(
        browser,
        WEBKIT_EDITING_COMMAND_PASTE,
        FALSE);
}

static WebKitCookieManager *browser_cookie_manager(
    UiWebViewWpeBrowser *browser)
{
    WebKitNetworkSession *session =
        webkit_web_view_get_network_session(browser->web_view);
    return session
        ? webkit_network_session_get_cookie_manager(session)
        : NULL;
}

static void cookie_operation_complete(
    UiWebViewWpeCookieOperation *operation,
    gboolean success,
    const char *error,
    const UiWebViewWpeCookie *cookies,
    size_t cookie_count)
{
    if (!operation || operation->completed)
        return;
    operation->completed = TRUE;
    if (operation->owner && operation->callbacks)
        operation->callbacks->cookie_completed(
            operation->owner,
            operation->id,
            success,
            error,
            cookies,
            cookie_count);
}

static void cookie_operation_free(UiWebViewWpeCookieOperation *operation)
{
    if (!operation)
        return;
    g_clear_object(&operation->cancellable);
    g_clear_pointer(&operation->url, g_free);
    g_clear_pointer(&operation->name, g_free);
    if (operation->cookie) {
        soup_cookie_free(operation->cookie);
        operation->cookie = NULL;
    }
    if (operation->replacement) {
        g_list_free_full(operation->replacement, (GDestroyNotify)soup_cookie_free);
        operation->replacement = NULL;
    }
    g_free(operation);
}

static void cookie_operation_unlink(
    UiWebViewWpeCookieOperation *operation)
{
    UiWebViewWpeBrowser *browser = operation ? operation->browser : NULL;
    if (!browser) {
        cookie_operation_free(operation);
        return;
    }
    UiWebViewWpeCookieOperation **cursor = &browser->cookie_operations;
    while (*cursor && *cursor != operation)
        cursor = &(*cursor)->next;
    if (*cursor)
        *cursor = operation->next;
    operation->next = NULL;
    operation->browser = NULL;
    cookie_operation_free(operation);
}

static void cancel_cookie_operations(UiWebViewWpeBrowser *browser)
{
    if (!browser)
        return;
    UiWebViewWpeCookieOperation *operation = browser->cookie_operations;
    browser->cookie_operations = NULL;
    while (operation) {
        UiWebViewWpeCookieOperation *next = operation->next;
        operation->next = NULL;
        operation->browser = NULL;
        operation->owner = NULL;
        operation->callbacks = NULL;
        g_cancellable_cancel(operation->cancellable);
        operation = next;
    }
}

static UiWebViewWpeCookieOperation *cookie_operation_new(
    UiWebViewWpeBrowser *browser,
    uint64_t id,
    int kind)
{
    UiWebViewWpeCookieOperation *operation =
        g_new0(UiWebViewWpeCookieOperation, 1);
    operation->id = id;
    operation->kind = kind;
    operation->browser = browser;
    operation->owner = browser->owner;
    operation->callbacks = browser->callbacks;
    operation->cancellable = g_cancellable_new();
    operation->next = browser->cookie_operations;
    browser->cookie_operations = operation;
    return operation;
}

static int cookie_same_site(SoupCookie *cookie)
{
    SoupSameSitePolicy policy = soup_cookie_get_same_site_policy(cookie);
    switch (policy) {
    case SOUP_SAME_SITE_POLICY_NONE:
        return 0;
    case SOUP_SAME_SITE_POLICY_LAX:
        return 1;
    case SOUP_SAME_SITE_POLICY_STRICT:
        return 2;
    default:
        return -1;
    }
}

static void cookie_read_finished(
    GObject *source,
    GAsyncResult *result,
    gpointer user_data)
{
    UiWebViewWpeCookieOperation *operation = user_data;
    GError *error = NULL;
    GList *list = webkit_cookie_manager_get_cookies_finish(
        WEBKIT_COOKIE_MANAGER(source),
        result,
        &error);
    if (!operation->completed) {
        if (error) {
            cookie_operation_complete(
                operation,
                FALSE,
                error->message,
                NULL,
                0);
        } else {
            guint count = g_list_length(list);
            UiWebViewWpeCookie *cookies =
                g_new0(UiWebViewWpeCookie, count);
            guint index = 0;
            for (GList *item = list; item; item = item->next) {
                SoupCookie *cookie = item->data;
                GDateTime *expires = soup_cookie_get_expires(cookie);
                cookies[index].name = soup_cookie_get_name(cookie);
                cookies[index].value = soup_cookie_get_value(cookie);
                cookies[index].domain = soup_cookie_get_domain(cookie);
                cookies[index].path = soup_cookie_get_path(cookie);
                cookies[index].secure = soup_cookie_get_secure(cookie);
                cookies[index].http_only = soup_cookie_get_http_only(cookie);
                cookies[index].has_expires = expires != NULL;
                cookies[index].expires = expires
                    ? g_date_time_to_unix(expires)
                    : 0;
                cookies[index].same_site = cookie_same_site(cookie);
                index++;
            }
            cookie_operation_complete(
                operation,
                TRUE,
                NULL,
                cookies,
                count);
            g_free(cookies);
        }
    }
    g_clear_error(&error);
    if (list)
        g_list_free_full(list, (GDestroyNotify)soup_cookie_free);
    cookie_operation_unlink(operation);
}

static void cookie_write_finished(
    GObject *source,
    GAsyncResult *result,
    gpointer user_data)
{
    UiWebViewWpeCookieOperation *operation = user_data;
    GError *error = NULL;
    gboolean success = operation->kind == UI_WEBVIEW_COOKIE_SET
        ? webkit_cookie_manager_add_cookie_finish(
            WEBKIT_COOKIE_MANAGER(source),
            result,
            &error)
        : webkit_cookie_manager_replace_cookies_finish(
            WEBKIT_COOKIE_MANAGER(source),
            result,
            &error);
    if (!operation->completed)
        cookie_operation_complete(
            operation,
            success,
            error ? error->message : NULL,
            NULL,
            0);
    g_clear_error(&error);
    cookie_operation_unlink(operation);
}

static void cookie_clear_loaded(
    GObject *source,
    GAsyncResult *result,
    gpointer user_data)
{
    UiWebViewWpeCookieOperation *operation = user_data;
    WebKitCookieManager *manager = WEBKIT_COOKIE_MANAGER(source);
    GError *error = NULL;
    GList *all = webkit_cookie_manager_get_all_cookies_finish(
        manager,
        result,
        &error);
    if (error) {
        if (!operation->completed)
            cookie_operation_complete(
                operation,
                FALSE,
                error->message,
                NULL,
                0);
        g_clear_error(&error);
        cookie_operation_unlink(operation);
        return;
    }
    GUri *uri = NULL;
    if (operation->url) {
        uri = g_uri_parse(operation->url, G_URI_FLAGS_NONE, &error);
        if (error) {
            if (!operation->completed)
                cookie_operation_complete(
                    operation,
                    FALSE,
                    error->message,
                    NULL,
                    0);
            g_clear_error(&error);
            if (all)
                g_list_free_full(all, (GDestroyNotify)soup_cookie_free);
            cookie_operation_unlink(operation);
            return;
        }
    }
    for (GList *item = all; item; item = item->next) {
        SoupCookie *cookie = item->data;
        gboolean matches_url = !operation->url
            || soup_cookie_applies_to_uri(cookie, uri);
        const char *cookie_name = soup_cookie_get_name(cookie);
        gboolean matches_name = !operation->name
            || (cookie_name && strcmp(cookie_name, operation->name) == 0);
        if (!(matches_url && matches_name))
            operation->replacement = g_list_prepend(
                operation->replacement,
                soup_cookie_copy(cookie));
    }
    if (all)
        g_list_free_full(all, (GDestroyNotify)soup_cookie_free);
    if (uri)
        g_uri_unref(uri);
    webkit_cookie_manager_replace_cookies(
        manager,
        operation->replacement,
        operation->cancellable,
        cookie_write_finished,
        operation);
}

static char *copy_uri_host(const char *url)
{
    GError *error = NULL;
    GUri *uri = g_uri_parse(url, G_URI_FLAGS_NONE, &error);
    g_clear_error(&error);
    if (!uri)
        return NULL;
    const char *host = g_uri_get_host(uri);
    char *copy = host ? g_strdup(host) : NULL;
    g_uri_unref(uri);
    return copy;
}

static char *copy_uri_default_path(const char *url)
{
    GError *error = NULL;
    GUri *uri = g_uri_parse(url, G_URI_FLAGS_NONE, &error);
    g_clear_error(&error);
    if (!uri)
        return NULL;
    const char *path = g_uri_get_path(uri);
    char *copy = NULL;
    if (!path || path[0] != '/') {
        copy = g_strdup("/");
    } else {
        const char *separator = strrchr(path, '/');
        copy = separator && separator != path
            ? g_strndup(path, (gsize)(separator - path))
            : g_strdup("/");
    }
    g_uri_unref(uri);
    return copy;
}

gboolean ui_webview_wpe_browser_read_cookies(
    UiWebViewWpeBrowser *browser,
    uint64_t operation_id,
    const char *url)
{
    if (!browser || browser->closing || !url)
        return FALSE;
    WebKitCookieManager *manager = browser_cookie_manager(browser);
    if (!manager)
        return FALSE;
    UiWebViewWpeCookieOperation *operation =
        cookie_operation_new(browser, operation_id, UI_WEBVIEW_COOKIE_READ);
    operation->url = g_strdup(url);
    webkit_cookie_manager_get_cookies(
        manager,
        url,
        operation->cancellable,
        cookie_read_finished,
        operation);
    return TRUE;
}

gboolean ui_webview_wpe_browser_set_cookie(
    UiWebViewWpeBrowser *browser,
    uint64_t operation_id,
    const char *url,
    const char *name,
    const char *value,
    const char *domain,
    const char *path,
    gboolean secure,
    gboolean http_only,
    int same_site,
    gboolean has_expires,
    int64_t expires)
{
    if (!browser || browser->closing || !url || !name || !value)
        return FALSE;
    WebKitCookieManager *manager = browser_cookie_manager(browser);
    if (!manager)
        return FALSE;
    char *owned_domain = domain ? NULL : copy_uri_host(url);
    char *owned_path = path ? NULL : copy_uri_default_path(url);
    const char *cookie_domain = domain ? domain : owned_domain;
    const char *cookie_path = path ? path : owned_path;
    SoupCookie *cookie = cookie_domain && cookie_path
        ? soup_cookie_new(name, value, cookie_domain, cookie_path, -1)
        : NULL;
    g_free(owned_domain);
    g_free(owned_path);
    if (!cookie)
        return FALSE;
    soup_cookie_set_secure(cookie, secure);
    soup_cookie_set_http_only(cookie, http_only);
    switch (same_site) {
    case 0:
        soup_cookie_set_same_site_policy(cookie, SOUP_SAME_SITE_POLICY_NONE);
        break;
    case 1:
        soup_cookie_set_same_site_policy(cookie, SOUP_SAME_SITE_POLICY_LAX);
        break;
    case 2:
        soup_cookie_set_same_site_policy(cookie, SOUP_SAME_SITE_POLICY_STRICT);
        break;
    default:
        break;
    }
    if (has_expires) {
        GDateTime *date = g_date_time_new_from_unix_utc(expires);
        if (!date) {
            soup_cookie_free(cookie);
            return FALSE;
        }
        soup_cookie_set_expires(cookie, date);
        g_date_time_unref(date);
    }
    UiWebViewWpeCookieOperation *operation =
        cookie_operation_new(browser, operation_id, UI_WEBVIEW_COOKIE_SET);
    operation->url = g_strdup(url);
    operation->cookie = cookie;
    webkit_cookie_manager_add_cookie(
        manager,
        cookie,
        operation->cancellable,
        cookie_write_finished,
        operation);
    return TRUE;
}

gboolean ui_webview_wpe_browser_clear_cookies(
    UiWebViewWpeBrowser *browser,
    uint64_t operation_id,
    const char *url,
    const char *name)
{
    if (!browser || browser->closing || (name && !url))
        return FALSE;
    WebKitCookieManager *manager = browser_cookie_manager(browser);
    if (!manager)
        return FALSE;
    UiWebViewWpeCookieOperation *operation =
        cookie_operation_new(browser, operation_id, UI_WEBVIEW_COOKIE_CLEAR);
    operation->url = url ? g_strdup(url) : NULL;
    operation->name = name ? g_strdup(name) : NULL;
    webkit_cookie_manager_get_all_cookies(
        manager,
        operation->cancellable,
        cookie_clear_loaded,
        operation);
    return TRUE;
}

gboolean ui_webview_wpe_browser_respond(
    UiWebViewWpeBrowser *browser,
    uint64_t handle,
    gboolean accepted,
    const char *text,
    uint64_t command,
    const char *const *paths,
    size_t path_count,
    gboolean context_menu_response)
{
    if (!browser)
        return FALSE;
    UiWebViewWpeRequest *request = take_request(browser, handle);
    if (!request)
        return FALSE;
    complete_request(
        request,
        accepted,
        text,
        command,
        paths,
        path_count,
        context_menu_response);
    return TRUE;
}

void ui_webview_wpe_browser_cancel_requests(
    UiWebViewWpeBrowser *browser)
{
    if (browser)
        cancel_requests(browser);
}

void ui_webview_wpe_browser_close(UiWebViewWpeBrowser *browser)
{
    if (!browser || browser->closing)
        return;
    ui_webview_wpe_browser_pointer_cancel(browser);
    browser->closing = TRUE;
    release_pointer_lock(browser);
    cancel_clipboard_write(browser);
    cancel_cookie_operations(browser);
    cancel_requests(browser);
    webkit_web_view_stop_loading(browser->web_view);
    wpe_view_unmap(browser->view);
}

void ui_webview_wpe_browser_free(UiWebViewWpeBrowser *browser)
{
    if (!browser)
        return;
    release_pointer_lock(browser);
    cancel_cookie_operations(browser);
    WebKitUserContentManager *manager =
        webkit_web_view_get_user_content_manager(browser->web_view);
    if (manager) {
        if (browser->pointer_lock_acquired_handler)
            g_signal_handler_disconnect(
                manager,
                browser->pointer_lock_acquired_handler);
        if (browser->pointer_lock_released_handler)
            g_signal_handler_disconnect(
                manager,
                browser->pointer_lock_released_handler);
        if (browser->focus_next_handler)
            g_signal_handler_disconnect(manager, browser->focus_next_handler);
        if (browser->focus_previous_handler)
            g_signal_handler_disconnect(manager, browser->focus_previous_handler);
        if (browser->drag_start_handler)
            g_signal_handler_disconnect(manager, browser->drag_start_handler);
        if (browser->pointer_lock_handlers_registered) {
            webkit_user_content_manager_unregister_script_message_handler(
                manager,
                UI_WEBVIEW_POINTER_LOCK_ACQUIRED,
                UI_WEBVIEW_POINTER_LOCK_WORLD);
            webkit_user_content_manager_unregister_script_message_handler(
                manager,
                UI_WEBVIEW_POINTER_LOCK_RELEASED,
                UI_WEBVIEW_POINTER_LOCK_WORLD);
        }
        if (browser->focus_handlers_registered) {
            webkit_user_content_manager_unregister_script_message_handler(
                manager,
                UI_WEBVIEW_FOCUS_NEXT,
                UI_WEBVIEW_FOCUS_WORLD);
            webkit_user_content_manager_unregister_script_message_handler(
                manager,
                UI_WEBVIEW_FOCUS_PREVIOUS,
                UI_WEBVIEW_FOCUS_WORLD);
        }
        if (browser->drag_handlers_registered) {
            webkit_user_content_manager_unregister_script_message_handler(
                manager,
                UI_WEBVIEW_DRAG_START,
                UI_WEBVIEW_DRAG_WORLD);
        }
    }
    if (browser->frame_handler)
        g_signal_handler_disconnect(browser->view, browser->frame_handler);
    if (browser->load_changed_handler)
        g_signal_handler_disconnect(browser->web_view, browser->load_changed_handler);
    if (browser->load_failed_handler)
        g_signal_handler_disconnect(browser->web_view, browser->load_failed_handler);
    if (browser->create_handler)
        g_signal_handler_disconnect(browser->web_view, browser->create_handler);
    if (browser->process_terminated_handler)
        g_signal_handler_disconnect(browser->web_view, browser->process_terminated_handler);
    if (browser->close_handler)
        g_signal_handler_disconnect(browser->web_view, browser->close_handler);
    g_object_set_qdata(G_OBJECT(browser->view), cursor_browser_quark, NULL);
    if (browser->script_dialog_handler)
        g_signal_handler_disconnect(
            browser->web_view,
            browser->script_dialog_handler);
    if (browser->file_chooser_handler)
        g_signal_handler_disconnect(
            browser->web_view,
            browser->file_chooser_handler);
    if (browser->permission_handler)
        g_signal_handler_disconnect(
            browser->web_view,
            browser->permission_handler);
    if (browser->context_menu_handler)
        g_signal_handler_disconnect(
            browser->web_view,
            browser->context_menu_handler);
    cancel_requests(browser);
    if (browser->input_method_context) {
        UiWebViewWpeInputMethodContext *context =
            (UiWebViewWpeInputMethodContext *)browser->input_method_context;
        context->browser = NULL;
        webkit_web_view_set_input_method_context(browser->web_view, NULL);
        g_object_unref(browser->input_method_context);
        browser->input_method_context = NULL;
    }
    g_object_unref(browser->web_view);
    g_free(browser);
}

gboolean ui_webview_wpe_pump(void)
{
    gboolean dispatched = FALSE;
    while (g_main_context_iteration(NULL, FALSE))
        dispatched = TRUE;
    return dispatched;
}

void ui_webview_wpe_free(char *string)
{
    g_free(string);
}
