use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use ui_core::input::edit::TextEditor;
use ui_core::input::handlers::{DropPhase, EventKind};
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::view::PopupAnchor;
use ui_core::{Component, Cx, Id, Interactive, Key, Modifiers, NodeElement, ParentElement, View};
use ui_host::webview::{
    ContextMenuRequest, CookieFilter, CookieSetRequest, WebView, WebViewContextMenuMode,
    WebViewCookie, WebViewElement, WebViewError, WebViewEvent, WebViewHost, WebViewOperationResult,
    WebViewOptions, WebViewRequest, WebViewRequestId, WebViewResponse, WebViewResponseResult,
    WebViewSurfaceId, WebViewViewport,
};
use ui_widgets::control::{Button, ButtonVariant, Menu, TextField};

pub(super) const WEBVIEW: Id = Id::str("gallery/webview");
const HOST_SHORTCUT: ShortcutId = ShortcutId("gallery.webview.host-shortcut");
const DEMO_COOKIE_URL: &str = "https://gallery.invalid/";
const DEMO_COOKIE_NAME: &str = "session";
const DEMO_COOKIE_VALUE: &str = "gallery-demo-token";
const DEMO_COOKIE_EXPIRY_SECONDS: Duration = Duration::from_secs(4_102_444_800);

#[derive(Clone)]
pub(super) struct WebViewProvider {
    pub(super) host: Option<Rc<dyn WebViewHost>>,
    pub(super) surface: WebViewSurfaceId,
}

impl PartialEq for WebViewProvider {
    fn eq(&self, other: &Self) -> bool {
        if self.surface != other.surface {
            return false;
        }
        match (&self.host, &other.host) {
            (Some(left), Some(right)) => Rc::ptr_eq(left, right),
            (None, None) => true,
            _ => false,
        }
    }
}

#[derive(PartialEq, ui_host::Component)]
pub(super) struct WebViewPage {
    pub(super) provider: WebViewProvider,
}

type Browser = Option<Result<Rc<dyn WebView>, WebViewError>>;

impl Component for WebViewPage {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let url = sample_url(cx);
        let url = cx.state("webview-url", || url).get();
        let browser = cx.state("webview-browser", Browser::default);
        let status = cx.use_signal(Id::str("webview-status"), || "gallery-webview-loading");
        let cookie_status = cx.use_signal(
            Id::str("webview-cookie-status"),
            || "gallery-webview-cookie-idle",
        );
        let shortcut_count = cx.use_signal(Id::str("webview-host-shortcut-count"), || 0_u32);
        let shortcut_event = shortcut_count.clone();
        let shortcut_label = cx.tr("gallery-webview-host-shortcut");
        let editor_url = url.clone();
        let url_editor = cx.use_signal(Id::str("webview-url-editor"), || {
            TextEditor::new(editor_url)
        });
        let load_url = cx.state("webview-url", String::new);
        let load_status = status.clone();
        let url_input = url_editor.clone();
        let navigate = browser.get().and_then(Result::ok);
        let native_drop_status =
            cx.use_signal(Id::str("webview-native-drop-status"), || String::new());
        let drop_entered = native_drop_status.clone();
        let drop_left = native_drop_status.clone();
        let drop_received = native_drop_status.clone();
        let drop_hint = cx.tr("gallery-webview-native-drop-hint");
        let drop_idle = cx.tr("gallery-webview-native-drop-idle");
        let drop_idle_label = drop_idle.clone();
        let drop_entered_label = cx.tr("gallery-webview-native-drop-entered");
        let drop_received_label = cx.tr("gallery-webview-native-drop-received");
        let context_menu =
            cx.use_signal(
                Id::str("webview-context-menu"),
                || None::<ContextMenuRequest>,
            );
        let menu_request = cx.use_signal(Id::str("webview-context-menu-request"), || {
            None::<ui_host::webview::WebViewRequestId>
        });
        let menu_context = context_menu.clone();
        let mut card = View::column()
            .class("gallery-card")
            .child(super::section_title(&cx.tr("gallery-webview-title")))
            .child(View::text(cx.tr("gallery-webview-help")).class("gallery-subtitle"));
        card = card.child(
            View::row()
                .class("gallery-actions")
                .child(
                    TextField::new(url_input)
                        .placeholder(cx.tr("gallery-webview-url-placeholder"))
                        .on_input(move |value| {
                            if let Some(browser) = &navigate {
                                load_url.set(value.clone());
                                match browser.navigate(&value) {
                                    Ok(()) => load_status.set("gallery-webview-loading"),
                                    Err(error) => {
                                        eprintln!("gallery WebView navigate: {error}");
                                        load_status.set("gallery-webview-failed");
                                    }
                                }
                            }
                        }),
                )
                .child(View::text(cx.tr("gallery-webview-url-help")).class("gallery-value")),
        );
        card = card.child(
            View::column()
                .class("gallery-webview-native-drop")
                .accept_drop(["text/*"])
                .child(View::text(drop_hint))
                .on(EventKind::DropEntered, move |event| {
                    if let Some(DropPhase::Entered { types, .. }) = &event.drop {
                        drop_entered.set(format!("{drop_entered_label}: {}", types.join(", ")));
                        event.stop();
                    }
                })
                .on(EventKind::DropLeft, move |event| {
                    drop_left.set(drop_idle.clone());
                    event.stop();
                })
                .on(EventKind::Drop, move |event| {
                    if let Some(DropPhase::Dropped(report)) = &event.drop {
                        let text = report.data.text().unwrap_or_default();
                        drop_received.set(format!("{drop_received_label}: {text}"));
                        event.stop();
                    }
                })
                .child(
                    View::text(if native_drop_status.get().is_empty() {
                        drop_idle_label
                    } else {
                        native_drop_status.get()
                    })
                    .class("gallery-value"),
                ),
        );
        match browser.get() {
            Some(Ok(browser)) => {
                let reload = browser.clone();
                let set_cookie = browser.clone();
                let read_cookie = browser.clone();
                let clear_cookie = browser.clone();
                let event_browser = browser.clone();
                let reload_status = status.clone();
                let set_cookie_status = cookie_status.clone();
                let read_cookie_status = cookie_status.clone();
                let clear_cookie_status = cookie_status.clone();
                let event_status = status.clone();
                let event_cookie_status = cookie_status.clone();
                let context_status = status.clone();
                let menu_handler_request = menu_request.clone();
                let menu_browser = browser.clone();
                card = card
                    .child(
                        View::row()
                            .class("gallery-actions")
                            .child(
                                Button::new(cx.tr("gallery-webview-cookie-set"))
                                    .variant(ButtonVariant::Outlined)
                                    .on_click(move || {
                                        let request = CookieSetRequest {
                                            url: DEMO_COOKIE_URL.into(),
                                            cookie: WebViewCookie {
                                                name: DEMO_COOKIE_NAME.into(),
                                                value: DEMO_COOKIE_VALUE.into(),
                                                domain: None,
                                                path: Some("/".into()),
                                                secure: true,
                                                http_only: true,
                                                same_site: None,
                                                expires: Some(
                                                    UNIX_EPOCH + DEMO_COOKIE_EXPIRY_SECONDS,
                                                ),
                                            },
                                        };
                                        match set_cookie.set_cookie(request) {
                                            Ok(_) => set_cookie_status
                                                .set("gallery-webview-cookie-writing"),
                                            Err(error) => {
                                                eprintln!("gallery WebView cookie write: {error}");
                                                set_cookie_status
                                                    .set("gallery-webview-cookie-failed");
                                            }
                                        }
                                    }),
                            )
                            .child(
                                Button::new(cx.tr("gallery-webview-cookie-read"))
                                    .variant(ButtonVariant::Outlined)
                                    .on_click(move || {
                                        let filter = CookieFilter {
                                            url: DEMO_COOKIE_URL.into(),
                                            name: Some(DEMO_COOKIE_NAME.into()),
                                        };
                                        match read_cookie.read_cookies_matching(filter) {
                                            Ok(_) => read_cookie_status
                                                .set("gallery-webview-cookie-reading"),
                                            Err(error) => {
                                                eprintln!("gallery WebView cookie read: {error}");
                                                read_cookie_status
                                                    .set("gallery-webview-cookie-failed");
                                            }
                                        }
                                    }),
                            )
                            .child(
                                Button::new(cx.tr("gallery-webview-cookie-clear"))
                                    .variant(ButtonVariant::Outlined)
                                    .on_click(move || {
                                        let filter = CookieFilter {
                                            url: DEMO_COOKIE_URL.into(),
                                            name: Some(DEMO_COOKIE_NAME.into()),
                                        };
                                        match clear_cookie.clear_cookies(Some(filter)) {
                                            Ok(_) => clear_cookie_status
                                                .set("gallery-webview-cookie-clearing"),
                                            Err(error) => {
                                                eprintln!("gallery WebView cookie clear: {error}");
                                                clear_cookie_status
                                                    .set("gallery-webview-cookie-failed");
                                            }
                                        }
                                    }),
                            )
                            .child(
                                Button::new(cx.tr("gallery-webview-reload"))
                                    .variant(ButtonVariant::Outlined)
                                    .on_click(move || match reload.navigate(&url) {
                                        Ok(()) => reload_status.set("gallery-webview-loading"),
                                        Err(error) => {
                                            eprintln!("gallery WebView reload: {error}");
                                            reload_status.set("gallery-webview-failed");
                                        }
                                    }),
                            )
                            .child(View::text(cx.tr(status.get())).class("gallery-value")),
                    )
                    .child(
                        WebViewElement::new(browser)
                            .class("gallery-webview")
                            .on_event(move |event| match event {
                                WebViewEvent::Loading(loading) => event_status.set(if loading {
                                    "gallery-webview-loading"
                                } else {
                                    "gallery-webview-ready"
                                }),
                                WebViewEvent::LoadFailed { reason, .. }
                                | WebViewEvent::ProcessFailed(reason) => {
                                    eprintln!("gallery WebView: {reason}");
                                    event_status.set("gallery-webview-failed");
                                }
                                WebViewEvent::PopupRequested(_) => {
                                    event_status.set("gallery-webview-popup");
                                }
                                WebViewEvent::Requested { request, body } => {
                                    let response = match &body {
                                        WebViewRequest::Drag(_) => return,
                                        WebViewRequest::ContextMenu(menu) => {
                                            context_menu.set(Some(menu.clone()));
                                            menu_handler_request.set(Some(request));
                                            return;
                                        }
                                        _ => body.denied_response(request),
                                    };
                                    if let Err(error) = event_browser.respond(response) {
                                        eprintln!("gallery WebView denied request: {error}");
                                    }
                                }
                                WebViewEvent::OperationCompleted { result, .. } => match result {
                                    Ok(WebViewOperationResult::Cookies(cookies)) => {
                                        event_cookie_status.set(if cookies.is_empty() {
                                            "gallery-webview-cookie-missing"
                                        } else {
                                            "gallery-webview-cookie-found"
                                        });
                                    }
                                    Ok(WebViewOperationResult::CookieSet) => {
                                        event_cookie_status
                                            .set("gallery-webview-cookie-set-complete");
                                    }
                                    Ok(WebViewOperationResult::CookiesCleared) => {
                                        event_cookie_status.set("gallery-webview-cookie-cleared");
                                    }
                                    Ok(_) => {}
                                    Err(error) => {
                                        eprintln!("gallery WebView cookie operation: {error}");
                                        event_cookie_status.set("gallery-webview-cookie-failed");
                                    }
                                },
                                WebViewEvent::Closed => event_status.set("gallery-webview-closed"),
                                _ => {}
                            }),
                    )
                    .child(View::text(cx.tr(cookie_status.get())).class("gallery-subtitle"));
                if let Some(menu) = menu_context.get() {
                    let menu_state = menu_context.clone();
                    let menu_reply = menu_request.clone();
                    let select_browser = menu_browser.clone();
                    let close_state = menu_state.clone();
                    let close_reply = menu_reply.clone();
                    let cancelled_status = context_status.clone();
                    card = card.child(
                        Menu::new(PopupAnchor::Point(menu.position), menu.items.clone())
                            .on_select(move |selection| {
                                if let Some(request) = menu_reply.get() {
                                    let response = WebViewResponse {
                                        request: WebViewRequestId {
                                            view: menu.view,
                                            serial: request.serial,
                                        },
                                        result: WebViewResponseResult::ContextMenu(Some(
                                            selection.id,
                                        )),
                                    };
                                    if let Err(error) = select_browser.respond(response) {
                                        eprintln!("gallery WebView context menu response: {error}");
                                        menu_state.set(None);
                                        menu_reply.set(None);
                                        return;
                                    }
                                }
                                menu_reply.set(None);
                                menu_state.set(None);
                            })
                            .on_close(move |_| {
                                if close_state.get().is_some()
                                    && let Some(request) = close_reply.get()
                                {
                                    let response = WebViewResponse {
                                        request: WebViewRequestId {
                                            view: menu.view,
                                            serial: request.serial,
                                        },
                                        result: WebViewResponseResult::ContextMenu(None),
                                    };
                                    let _ = menu_browser.respond(response);
                                    cancelled_status.set("gallery-webview-context-cancel");
                                }
                            }),
                    );
                }
            }
            Some(Err(_)) => {
                card = card.child(
                    View::text(cx.tr("gallery-webview-unavailable")).class("gallery-subtitle"),
                );
            }
            None => {
                card = card.child(View::text(cx.tr("gallery-webview-loading")));
            }
        }
        View::column()
            .class("gallery-webview-page")
            .application_shortcut(
                KeyChord::new(
                    Key::Char('g'),
                    Modifiers {
                        ctrl: true,
                        alt: true,
                        ..Modifiers::NONE
                    },
                ),
                HOST_SHORTCUT,
            )
            .on(EventKind::Shortcut, move |event| {
                if event.shortcut == Some(HOST_SHORTCUT) {
                    shortcut_event.set(shortcut_event.get().saturating_add(1));
                }
            })
            .child(card)
            .child(
                View::text(format!("{shortcut_label}: {}", shortcut_count.get()))
                    .class("gallery-value"),
            )
    }

    fn on_mount(&self, cx: &mut Cx<'_>) {
        let url = cx.state("webview-url", String::new).get();
        let browser = self
            .provider
            .host
            .as_ref()
            .ok_or_else(|| WebViewError::Unavailable("host has no WebView provider".into()))
            .and_then(|provider| {
                provider.create(WebViewOptions {
                    url,
                    viewport: WebViewViewport {
                        x: 0.0,
                        y: 0.0,
                        width: 720,
                        height: 430,
                        scale: 1.0,
                    },
                    surface: Some(self.provider.surface),
                })
            });
        if let Err(error) = &browser {
            eprintln!("gallery WebView creation: {error}");
        }
        if let Ok(browser) = &browser
            && let Err(error) = browser.set_context_menu_mode(WebViewContextMenuMode::Host)
        {
            eprintln!("gallery WebView host context menu: {error}");
        }
        cx.state("webview-browser", Browser::default)
            .set(Some(browser));
        cx.use_signal(Id::str("webview-status"), || "gallery-webview-loading")
            .set("gallery-webview-loading");
        cx.use_signal(
            Id::str("webview-cookie-status"),
            || "gallery-webview-cookie-idle",
        )
        .set("gallery-webview-cookie-idle");
    }

    fn on_unmount(&self, cx: &mut Cx<'_>) {
        let browser = cx.state("webview-browser", Browser::default);
        if let Some(Ok(browser)) = browser.get() {
            browser.close();
        }
        browser.set(None);
    }
}

fn sample_url(cx: &Cx<'_>) -> String {
    let mut html = include_str!("webview.html").to_owned();
    for key in [
        "heading",
        "copy",
        "button",
        "input",
        "placeholder",
        "file-label",
        "scroll",
        "end",
        "shortcut-waiting",
        "shortcut-received",
    ] {
        let text = cx
            .tr(&format!("gallery-webview-document-{key}"))
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;");
        html = html.replace(&format!("@@{key}@@"), &text);
    }
    format!(
        "data:text/html;charset=utf-8,{}",
        percent_encoding::utf8_percent_encode(&html, percent_encoding::NON_ALPHANUMERIC)
    )
}
