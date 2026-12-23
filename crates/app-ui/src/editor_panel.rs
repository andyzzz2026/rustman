//! Request Editor UI panels for Phase 05:
//! Params, Headers (reusable Key-Value table + Bulk Edit), Authorization, Body
//! (None, JSON, Raw, x-www-form-urlencoded, multipart/form-data), Scripts, Settings,
//! and `Ctrl+S` atomic YAML persistence.

use core_model::{
    ApiKeyLocation, AuthConfig, CollectionItem, DEFAULT_TIMEOUT_MS, KeyValueRow, MultipartField,
    MultipartFieldValue, RequestBody,
};
use gpui_kit::{
    AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    assets::IconName,
    component::{
        Sizable, Size,
        input::{Editor, EditorState, Input, InputEvent, InputState, Textarea, TextareaState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder,
    px, relative,
};
use uuid::Uuid;

use crate::request_editor::{
    ensure_json_content_type, format_kv_bulk, parse_kv_bulk, parse_url_query_params, prettify_json,
    sync_url_with_params, validate_json,
};
use crate::shell::RustmanShell;
use crate::state::{RequestEditorTab, TabSource, find_request_mut};
use crate::theme::ObsidianTheme;

/// Which script editor sub-tab is currently visible inside the Scripts tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    PreRequest,
    PostResponse,
}

/// Which key-value table a reusable row edit targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KvTableKind {
    Params,
    Headers,
    FormUrlEncoded,
}

/// Input entities backing a single row of the reusable Key-Value table.
pub struct KvRowInputs {
    pub id: Uuid,
    pub key: Entity<InputState>,
    pub value: Entity<InputState>,
    pub description: Entity<InputState>,
    _subs: Vec<Subscription>,
}

/// Input entities backing a single row of the `multipart/form-data` editor.
pub struct MultipartRowInputs {
    pub id: Uuid,
    pub key: Entity<InputState>,
    pub text_value: Entity<InputState>,
    pub description: Entity<InputState>,
    _subs: Vec<Subscription>,
}

/// All input/editor states for the currently active tab's Request Editor pane.
pub struct RequestEditorInputs {
    // Reusable KV tables
    pub param_rows: Vec<KvRowInputs>,
    pub header_rows: Vec<KvRowInputs>,
    pub form_rows: Vec<KvRowInputs>,
    pub multipart_rows: Vec<MultipartRowInputs>,

    // Bulk edit toggles & buffers
    pub params_bulk: bool,
    pub headers_bulk: bool,
    pub params_bulk_input: Entity<TextareaState>,
    pub headers_bulk_input: Entity<TextareaState>,

    // Auth inputs
    pub auth_secret_visible: bool,
    pub auth_bearer_input: Entity<InputState>,
    pub auth_basic_user_input: Entity<InputState>,
    pub auth_basic_pass_input: Entity<InputState>,
    pub auth_api_key_input: Entity<InputState>,
    pub auth_api_value_input: Entity<InputState>,

    // Body editors
    pub body_json_editor: Entity<EditorState>,
    pub body_json_error: Option<String>,
    pub body_raw_editor: Entity<EditorState>,
    pub body_raw_ct_input: Entity<InputState>,

    // Scripts editors (persisted; execution arrives in Phase 07)
    pub active_script_kind: ScriptKind,
    pub pre_script_editor: Entity<EditorState>,
    pub post_script_editor: Entity<EditorState>,

    // Settings inputs
    pub timeout_input: Entity<InputState>,
    pub timeout_error: Option<String>,
    pub proxy_input: Entity<InputState>,

    // Loop prevention guard while programmatically syncing editors
    pub syncing: bool,
    _subs: Vec<Subscription>,
}

impl RequestEditorInputs {
    pub fn new(window: &mut Window, cx: &mut Context<RustmanShell>) -> Self {
        let params_bulk_input = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("key: value (prefix disabled rows with # )")
        });
        let headers_bulk_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Header-Name: value (prefix disabled rows with # )")
        });

        let auth_bearer_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Bearer token or {{token}}")
                .masked(true)
        });
        let auth_basic_user_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Username or {{username}}"));
        let auth_basic_pass_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Password or {{password}}")
                .masked(true)
        });
        let auth_api_key_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. X-API-Key"));
        let auth_api_value_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("API key value or {{apiKey}}")
                .masked(true)
        });

        let body_json_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .folding(true)
                .placeholder("{\n  \"key\": \"value\"\n}")
        });
        let body_raw_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .placeholder("Raw request body...")
        });
        let body_raw_ct_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. text/plain"));

        let pre_script_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("javascript")
                .line_number(true)
                .folding(true)
                .placeholder("// Pre-request script (executed in Phase 07)")
        });
        let post_script_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("javascript")
                .line_number(true)
                .folding(true)
                .placeholder("// Post-response script (executed in Phase 07)\nrustman.test(\"Status is 200\", () => {\n  rustman.response.to.have.status(200);\n});")
        });

        let timeout_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("30000")
                .default_value(DEFAULT_TIMEOUT_MS.to_string())
        });
        let proxy_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. http://localhost:9090 (optional)")
        });

        let mut subs = Vec::new();

        // Bulk Edit subscriptions
        subs.push(
            cx.subscribe(&params_bulk_input, |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = input.read(cx).value().to_string();
                let new_url = if let Some(tab) = this.active_tab_mut() {
                    let parsed = parse_kv_bulk(&text, &tab.spec.params);
                    tab.spec.params = parsed;
                    tab.spec.url = sync_url_with_params(&tab.spec.url, &tab.spec.params);
                    tab.dirty = true;
                    Some(tab.spec.url.clone())
                } else {
                    None
                };
                if let Some(url) = new_url {
                    this.set_url_input_silently(url, cx);
                }
                cx.notify();
            }),
        );

        subs.push(cx.subscribe(
            &headers_bulk_input,
            |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut() {
                    tab.spec.headers = parse_kv_bulk(&text, &tab.spec.headers);
                    tab.dirty = true;
                    cx.notify();
                }
            },
        ));

        // Auth subscriptions
        subs.push(
            cx.subscribe(&auth_bearer_input, |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && let AuthConfig::Bearer { token } = &mut tab.spec.auth
                    && *token != val
                {
                    *token = val;
                    tab.dirty = true;
                    cx.notify();
                }
            }),
        );

        subs.push(cx.subscribe(
            &auth_basic_user_input,
            |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && let AuthConfig::Basic { username, .. } = &mut tab.spec.auth
                    && *username != val
                {
                    *username = val;
                    tab.dirty = true;
                    cx.notify();
                }
            },
        ));

        subs.push(cx.subscribe(
            &auth_basic_pass_input,
            |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && let AuthConfig::Basic { password, .. } = &mut tab.spec.auth
                    && *password != val
                {
                    *password = val;
                    tab.dirty = true;
                    cx.notify();
                }
            },
        ));

        subs.push(cx.subscribe(
            &auth_api_key_input,
            |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && let AuthConfig::ApiKey { key, .. } = &mut tab.spec.auth
                    && *key != val
                {
                    *key = val;
                    tab.dirty = true;
                    cx.notify();
                }
            },
        ));

        subs.push(cx.subscribe(
            &auth_api_value_input,
            |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && let AuthConfig::ApiKey { value, .. } = &mut tab.spec.auth
                    && *value != val
                {
                    *value = val;
                    tab.dirty = true;
                    cx.notify();
                }
            },
        ));

        // Body subscriptions
        subs.push(
            cx.subscribe(&body_json_editor, |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                let validation_err = validate_json(&val).err();
                this.editor.body_json_error = validation_err;
                if let Some(tab) = this.active_tab_mut() {
                    if let RequestBody::Json(ref mut content) = tab.spec.body {
                        if *content != val {
                            *content = val;
                            tab.dirty = true;
                        }
                    } else {
                        tab.spec.body = RequestBody::Json(val);
                        tab.dirty = true;
                    }
                    cx.notify();
                }
            }),
        );

        subs.push(
            cx.subscribe(&body_raw_editor, |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && let RequestBody::Raw { content, .. } = &mut tab.spec.body
                    && *content != val
                {
                    *content = val;
                    tab.dirty = true;
                    cx.notify();
                }
            }),
        );

        subs.push(
            cx.subscribe(&body_raw_ct_input, |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && let RequestBody::Raw { content_type, .. } = &mut tab.spec.body
                    && *content_type != val
                {
                    *content_type = val;
                    tab.dirty = true;
                    cx.notify();
                }
            }),
        );

        // Scripts subscriptions
        subs.push(
            cx.subscribe(&pre_script_editor, |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && tab.spec.pre_request_script != val
                {
                    tab.spec.pre_request_script = val;
                    tab.dirty = true;
                    cx.notify();
                }
            }),
        );

        subs.push(cx.subscribe(
            &post_script_editor,
            |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let val = input.read(cx).value().to_string();
                if let Some(tab) = this.active_tab_mut()
                    && tab.spec.post_response_script != val
                {
                    tab.spec.post_response_script = val;
                    tab.dirty = true;
                    cx.notify();
                }
            },
        ));

        // Settings timeout subscription
        subs.push(
            cx.subscribe(&timeout_input, |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let raw = input.read(cx).value().trim().to_owned();
                if raw.is_empty() {
                    this.editor.timeout_error = Some("Enter a timeout in ms".to_owned());
                } else {
                    match raw.parse::<u64>() {
                        Ok(ms) if ms > 0 => {
                            this.editor.timeout_error = None;
                            if let Some(tab) = this.active_tab_mut()
                                && tab.spec.timeout_ms != ms
                            {
                                tab.spec.timeout_ms = ms;
                                tab.dirty = true;
                            }
                        }
                        _ => {
                            this.editor.timeout_error =
                                Some("Must be a positive integer (ms)".to_owned());
                        }
                    }
                }
                cx.notify();
            }),
        );

        subs.push(
            cx.subscribe(&proxy_input, |this, input, event: &InputEvent, cx| {
                if this.editor.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let raw = input.read(cx).value().trim().to_owned();
                let next_proxy = if raw.is_empty() { None } else { Some(raw) };
                if let Some(tab) = this.active_tab_mut()
                    && tab.spec.proxy != next_proxy
                {
                    tab.spec.proxy = next_proxy;
                    tab.dirty = true;
                    cx.notify();
                }
            }),
        );

        Self {
            param_rows: Vec::new(),
            header_rows: Vec::new(),
            form_rows: Vec::new(),
            multipart_rows: Vec::new(),
            params_bulk: false,
            headers_bulk: false,
            params_bulk_input,
            headers_bulk_input,
            auth_secret_visible: false,
            auth_bearer_input,
            auth_basic_user_input,
            auth_basic_pass_input,
            auth_api_key_input,
            auth_api_value_input,
            body_json_editor,
            body_json_error: None,
            body_raw_editor,
            body_raw_ct_input,
            active_script_kind: ScriptKind::PostResponse,
            pre_script_editor,
            post_script_editor,
            timeout_input,
            timeout_error: None,
            proxy_input,
            syncing: false,
            _subs: subs,
        }
    }
}

fn build_kv_row_inputs(
    kind: KvTableKind,
    row: &KeyValueRow,
    window: &mut Window,
    cx: &mut Context<RustmanShell>,
) -> KvRowInputs {
    let row_id = row.id;
    let key_val = row.key.clone();
    let val_val = row.value.clone();
    let desc_val = row.description.clone();

    let (key_ph, val_ph, desc_ph) = match kind {
        KvTableKind::Params => ("param", "value", "Description"),
        KvTableKind::Headers => ("Header", "value", "Description"),
        KvTableKind::FormUrlEncoded => ("field", "value", "Description"),
    };

    let key = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(key_ph)
            .default_value(key_val)
    });
    let value = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(val_ph)
            .default_value(val_val)
    });
    let description = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(desc_ph)
            .default_value(desc_val)
    });

    let mut subs = Vec::new();
    subs.push(
        cx.subscribe(&key, move |this, input, event: &InputEvent, cx| {
            if this.editor.syncing || !matches!(event, InputEvent::Change) {
                return;
            }
            let text = input.read(cx).value().to_string();
            this.update_kv_field(kind, row_id, KvField::Key(text), cx);
        }),
    );
    subs.push(
        cx.subscribe(&value, move |this, input, event: &InputEvent, cx| {
            if this.editor.syncing || !matches!(event, InputEvent::Change) {
                return;
            }
            let text = input.read(cx).value().to_string();
            this.update_kv_field(kind, row_id, KvField::Value(text), cx);
        }),
    );
    subs.push(
        cx.subscribe(&description, move |this, input, event: &InputEvent, cx| {
            if this.editor.syncing || !matches!(event, InputEvent::Change) {
                return;
            }
            let text = input.read(cx).value().to_string();
            this.update_kv_field(kind, row_id, KvField::Description(text), cx);
        }),
    );

    KvRowInputs {
        id: row_id,
        key,
        value,
        description,
        _subs: subs,
    }
}

fn build_multipart_row_inputs(
    field: &MultipartField,
    window: &mut Window,
    cx: &mut Context<RustmanShell>,
) -> MultipartRowInputs {
    let row_id = field.id;
    let key_val = field.key.clone();
    let desc_val = field.description.clone();
    let text_val = match &field.value {
        MultipartFieldValue::Text(s) => s.clone(),
        MultipartFieldValue::File { .. } => String::new(),
    };

    let key = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("field")
            .default_value(key_val)
    });
    let text_value = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("value")
            .default_value(text_val)
    });
    let description = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("Description")
            .default_value(desc_val)
    });

    let mut subs = Vec::new();
    subs.push(
        cx.subscribe(&key, move |this, input, event: &InputEvent, cx| {
            if this.editor.syncing || !matches!(event, InputEvent::Change) {
                return;
            }
            let val = input.read(cx).value().to_string();
            if let Some(tab) = this.active_tab_mut()
                && let RequestBody::Multipart(fields) = &mut tab.spec.body
                && let Some(f) = fields.iter_mut().find(|f| f.id == row_id)
                && f.key != val
            {
                f.key = val;
                tab.dirty = true;
                cx.notify();
            }
        }),
    );
    subs.push(
        cx.subscribe(&text_value, move |this, input, event: &InputEvent, cx| {
            if this.editor.syncing || !matches!(event, InputEvent::Change) {
                return;
            }
            let val = input.read(cx).value().to_string();
            if let Some(tab) = this.active_tab_mut()
                && let RequestBody::Multipart(fields) = &mut tab.spec.body
                && let Some(f) = fields.iter_mut().find(|f| f.id == row_id)
                && let MultipartFieldValue::Text(ref mut s) = f.value
                && *s != val
            {
                *s = val;
                tab.dirty = true;
                cx.notify();
            }
        }),
    );
    subs.push(
        cx.subscribe(&description, move |this, input, event: &InputEvent, cx| {
            if this.editor.syncing || !matches!(event, InputEvent::Change) {
                return;
            }
            let val = input.read(cx).value().to_string();
            if let Some(tab) = this.active_tab_mut()
                && let RequestBody::Multipart(fields) = &mut tab.spec.body
                && let Some(f) = fields.iter_mut().find(|f| f.id == row_id)
                && f.description != val
            {
                f.description = val;
                tab.dirty = true;
                cx.notify();
            }
        }),
    );

    MultipartRowInputs {
        id: row_id,
        key,
        text_value,
        description,
        _subs: subs,
    }
}

enum KvField {
    Key(String),
    Value(String),
    Description(String),
}

impl RustmanShell {
    /// Synchronizes all Request Editor inputs/editors to match the active tab's `RequestSpec`.
    pub fn sync_editor_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spec) = self.active_tab().map(|t| t.spec.clone()) else {
            return;
        };

        self.editor.syncing = true;

        // Rebuild KV rows
        self.editor.param_rows = spec
            .params
            .iter()
            .map(|r| build_kv_row_inputs(KvTableKind::Params, r, window, cx))
            .collect();
        self.editor.header_rows = spec
            .headers
            .iter()
            .map(|r| build_kv_row_inputs(KvTableKind::Headers, r, window, cx))
            .collect();

        // Sync bulk buffers
        let params_bulk_text = format_kv_bulk(&spec.params);
        let headers_bulk_text = format_kv_bulk(&spec.headers);
        self.editor.params_bulk_input.update(cx, |state, cx| {
            state.set_value(params_bulk_text, window, cx);
        });
        self.editor.headers_bulk_input.update(cx, |state, cx| {
            state.set_value(headers_bulk_text, window, cx);
        });

        // Auth inputs
        let (bearer, b_user, b_pass, api_k, api_v) = match &spec.auth {
            AuthConfig::None => ("", "", "", "", ""),
            AuthConfig::Bearer { token } => (token.as_str(), "", "", "", ""),
            AuthConfig::Basic { username, password } => {
                ("", username.as_str(), password.as_str(), "", "")
            }
            AuthConfig::ApiKey { key, value, .. } => ("", "", "", key.as_str(), value.as_str()),
        };
        let masked = !self.editor.auth_secret_visible;
        self.editor.auth_bearer_input.update(cx, |state, cx| {
            state.set_value(bearer.to_owned(), window, cx);
            state.set_masked(masked, window, cx);
        });
        self.editor.auth_basic_user_input.update(cx, |state, cx| {
            state.set_value(b_user.to_owned(), window, cx);
        });
        self.editor.auth_basic_pass_input.update(cx, |state, cx| {
            state.set_value(b_pass.to_owned(), window, cx);
            state.set_masked(masked, window, cx);
        });
        self.editor.auth_api_key_input.update(cx, |state, cx| {
            state.set_value(api_k.to_owned(), window, cx);
        });
        self.editor.auth_api_value_input.update(cx, |state, cx| {
            state.set_value(api_v.to_owned(), window, cx);
            state.set_masked(masked, window, cx);
        });

        // Body editors
        match &spec.body {
            RequestBody::Json(content) => {
                self.editor.body_json_error = validate_json(content).err();
                self.editor.body_json_editor.update(cx, |state, cx| {
                    state.set_value(content.clone(), window, cx);
                });
                self.editor.form_rows.clear();
                self.editor.multipart_rows.clear();
            }
            RequestBody::Raw {
                content,
                content_type,
            } => {
                self.editor.body_json_error = None;
                self.editor.body_raw_editor.update(cx, |state, cx| {
                    state.set_value(content.clone(), window, cx);
                });
                self.editor.body_raw_ct_input.update(cx, |state, cx| {
                    state.set_value(content_type.clone(), window, cx);
                });
                self.editor.form_rows.clear();
                self.editor.multipart_rows.clear();
            }
            RequestBody::FormUrlEncoded(rows) => {
                self.editor.body_json_error = None;
                self.editor.form_rows = rows
                    .iter()
                    .map(|r| build_kv_row_inputs(KvTableKind::FormUrlEncoded, r, window, cx))
                    .collect();
                self.editor.multipart_rows.clear();
            }
            RequestBody::Multipart(fields) => {
                self.editor.body_json_error = None;
                self.editor.form_rows.clear();
                self.editor.multipart_rows = fields
                    .iter()
                    .map(|f| build_multipart_row_inputs(f, window, cx))
                    .collect();
            }
            RequestBody::None => {
                self.editor.body_json_error = None;
                self.editor.form_rows.clear();
                self.editor.multipart_rows.clear();
            }
        }

        // Scripts editors
        self.editor.pre_script_editor.update(cx, |state, cx| {
            state.set_value(spec.pre_request_script.clone(), window, cx);
        });
        self.editor.post_script_editor.update(cx, |state, cx| {
            state.set_value(spec.post_response_script.clone(), window, cx);
        });

        // Settings
        self.editor.timeout_error = None;
        self.editor.timeout_input.update(cx, |state, cx| {
            state.set_value(spec.timeout_ms.to_string(), window, cx);
        });
        let proxy_val = spec.proxy.clone().unwrap_or_default();
        self.editor.proxy_input.update(cx, |state, cx| {
            state.set_value(proxy_val, window, cx);
        });

        self.editor.syncing = false;
    }

    /// Two-way sync: called when the user edits the URL bar directly.
    /// Parses query params into `tab.spec.params` and updates param rows without touching `url_input`.
    pub fn sync_params_from_url(
        &mut self,
        new_url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let updated_params = if let Some(tab) = self.active_tab_mut() {
            let parsed = parse_url_query_params(new_url, &tab.spec.params);
            if parsed != tab.spec.params {
                tab.spec.params = parsed;
                Some(tab.spec.params.clone())
            } else {
                None
            }
        } else {
            None
        };

        if let Some(params) = updated_params {
            self.editor.syncing = true;
            self.editor.param_rows = params
                .iter()
                .map(|r| build_kv_row_inputs(KvTableKind::Params, r, window, cx))
                .collect();
            let bulk = format_kv_bulk(&params);
            self.editor.params_bulk_input.update(cx, |state, cx| {
                state.set_value(bulk, window, cx);
            });
            self.editor.syncing = false;
        }
    }

    fn kv_rows_mut(&mut self, kind: KvTableKind) -> Option<&mut Vec<KeyValueRow>> {
        let tab = self.active_tab_mut()?;
        match kind {
            KvTableKind::Params => Some(&mut tab.spec.params),
            KvTableKind::Headers => Some(&mut tab.spec.headers),
            KvTableKind::FormUrlEncoded => {
                if let RequestBody::FormUrlEncoded(ref mut rows) = tab.spec.body {
                    Some(rows)
                } else {
                    None
                }
            }
        }
    }

    fn update_kv_field(
        &mut self,
        kind: KvTableKind,
        row_id: Uuid,
        field: KvField,
        cx: &mut Context<Self>,
    ) {
        let mut url_to_sync: Option<String> = None;
        let mut changed = false;

        if let Some(rows) = self.kv_rows_mut(kind)
            && let Some(row) = rows.iter_mut().find(|r| r.id == row_id)
        {
            match field {
                KvField::Key(k) if row.key != k => {
                    row.key = k;
                    changed = true;
                }
                KvField::Value(v) if row.value != v => {
                    row.value = v;
                    changed = true;
                }
                KvField::Description(d) if row.description != d => {
                    row.description = d;
                    changed = true;
                }
                _ => {}
            }
        }

        if changed {
            if let Some(tab) = self.active_tab_mut() {
                tab.dirty = true;
                if kind == KvTableKind::Params {
                    tab.spec.url = sync_url_with_params(&tab.spec.url, &tab.spec.params);
                    url_to_sync = Some(tab.spec.url.clone());
                }
            }
            if let Some(url) = url_to_sync {
                self.set_url_input_silently(url, cx);
            }
            cx.notify();
        }
    }

    fn toggle_kv_row(
        &mut self,
        kind: KvTableKind,
        row_id: Uuid,
        checked: bool,
        cx: &mut Context<Self>,
    ) {
        let mut url_to_sync = None;
        if let Some(rows) = self.kv_rows_mut(kind)
            && let Some(row) = rows.iter_mut().find(|r| r.id == row_id)
        {
            row.enabled = checked;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.dirty = true;
            if kind == KvTableKind::Params {
                tab.spec.url = sync_url_with_params(&tab.spec.url, &tab.spec.params);
                url_to_sync = Some(tab.spec.url.clone());
            }
        }
        if let Some(url) = url_to_sync {
            self.set_url_input_silently(url, cx);
        }
        cx.notify();
    }

    fn add_kv_row(&mut self, kind: KvTableKind, window: &mut Window, cx: &mut Context<Self>) {
        let new_row = KeyValueRow::new("", "");
        let row_inputs = build_kv_row_inputs(kind, &new_row, window, cx);
        if let Some(rows) = self.kv_rows_mut(kind) {
            rows.push(new_row);
        }
        match kind {
            KvTableKind::Params => self.editor.param_rows.push(row_inputs),
            KvTableKind::Headers => self.editor.header_rows.push(row_inputs),
            KvTableKind::FormUrlEncoded => self.editor.form_rows.push(row_inputs),
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.dirty = true;
        }
        cx.notify();
    }

    fn delete_kv_row(&mut self, kind: KvTableKind, row_id: Uuid, cx: &mut Context<Self>) {
        let mut url_to_sync = None;
        if let Some(rows) = self.kv_rows_mut(kind) {
            rows.retain(|r| r.id != row_id);
        }
        match kind {
            KvTableKind::Params => self.editor.param_rows.retain(|r| r.id != row_id),
            KvTableKind::Headers => self.editor.header_rows.retain(|r| r.id != row_id),
            KvTableKind::FormUrlEncoded => self.editor.form_rows.retain(|r| r.id != row_id),
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.dirty = true;
            if kind == KvTableKind::Params {
                tab.spec.url = sync_url_with_params(&tab.spec.url, &tab.spec.params);
                url_to_sync = Some(tab.spec.url.clone());
            }
        }
        if let Some(url) = url_to_sync {
            self.set_url_input_silently(url, cx);
        }
        cx.notify();
    }

    fn toggle_bulk_mode(&mut self, kind: KvTableKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rows) = self.active_tab().map(|t| match kind {
            KvTableKind::Params => t.spec.params.clone(),
            KvTableKind::Headers => t.spec.headers.clone(),
            KvTableKind::FormUrlEncoded => Vec::new(),
        }) else {
            return;
        };

        self.editor.syncing = true;
        match kind {
            KvTableKind::Params => {
                self.editor.params_bulk = !self.editor.params_bulk;
                if self.editor.params_bulk {
                    let text = format_kv_bulk(&rows);
                    self.editor.params_bulk_input.update(cx, |s, cx| {
                        s.set_value(text, window, cx);
                    });
                } else {
                    self.editor.param_rows = rows
                        .iter()
                        .map(|r| build_kv_row_inputs(KvTableKind::Params, r, window, cx))
                        .collect();
                }
            }
            KvTableKind::Headers => {
                self.editor.headers_bulk = !self.editor.headers_bulk;
                if self.editor.headers_bulk {
                    let text = format_kv_bulk(&rows);
                    self.editor.headers_bulk_input.update(cx, |s, cx| {
                        s.set_value(text, window, cx);
                    });
                } else {
                    self.editor.header_rows = rows
                        .iter()
                        .map(|r| build_kv_row_inputs(KvTableKind::Headers, r, window, cx))
                        .collect();
                }
            }
            KvTableKind::FormUrlEncoded => {}
        }
        self.editor.syncing = false;
        cx.notify();
    }

    fn toggle_auth_secret_visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.auth_secret_visible = !self.editor.auth_secret_visible;
        let masked = !self.editor.auth_secret_visible;
        self.editor.auth_bearer_input.update(cx, |s, cx| {
            s.set_masked(masked, window, cx);
        });
        self.editor.auth_basic_pass_input.update(cx, |s, cx| {
            s.set_masked(masked, window, cx);
        });
        self.editor.auth_api_value_input.update(cx, |s, cx| {
            s.set_masked(masked, window, cx);
        });
        cx.notify();
    }

    fn set_auth_mode(&mut self, mode: AuthMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        let next = match mode {
            AuthMode::None => AuthConfig::None,
            AuthMode::Bearer => match &tab.spec.auth {
                AuthConfig::Bearer { .. } => return,
                _ => AuthConfig::Bearer {
                    token: String::new(),
                },
            },
            AuthMode::Basic => match &tab.spec.auth {
                AuthConfig::Basic { .. } => return,
                _ => AuthConfig::Basic {
                    username: String::new(),
                    password: String::new(),
                },
            },
            AuthMode::ApiKey => match &tab.spec.auth {
                AuthConfig::ApiKey { .. } => return,
                _ => AuthConfig::ApiKey {
                    key: "X-API-Key".to_owned(),
                    value: String::new(),
                    add_to: ApiKeyLocation::Header,
                },
            },
        };
        tab.spec.auth = next;
        tab.dirty = true;
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn set_body_mode(&mut self, mode: BodyMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        let mut header_changed = false;
        let next = match mode {
            BodyMode::None => RequestBody::None,
            BodyMode::Json => match &tab.spec.body {
                RequestBody::Json(_) => return,
                _ => {
                    header_changed = ensure_json_content_type(&mut tab.spec.headers);
                    RequestBody::Json(String::new())
                }
            },
            BodyMode::Raw => match &tab.spec.body {
                RequestBody::Raw { .. } => return,
                _ => RequestBody::Raw {
                    content: String::new(),
                    content_type: "text/plain".to_owned(),
                },
            },
            BodyMode::FormUrlEncoded => match &tab.spec.body {
                RequestBody::FormUrlEncoded(_) => return,
                _ => RequestBody::FormUrlEncoded(vec![KeyValueRow::new("", "")]),
            },
            BodyMode::Multipart => match &tab.spec.body {
                RequestBody::Multipart(_) => return,
                _ => RequestBody::Multipart(vec![MultipartField::text("", "")]),
            },
        };
        tab.spec.body = next;
        tab.dirty = true;
        if header_changed {
            self.status_notice = Some("Synced Content-Type: application/json header".to_owned());
        }
        self.sync_editor_inputs(window, cx);
        cx.notify();
    }

    fn prettify_active_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.editor.body_json_editor.read(cx).value().to_string();
        match prettify_json(&current) {
            Ok(pretty) => {
                self.editor.syncing = true;
                self.editor.body_json_editor.update(cx, |s, cx| {
                    s.set_value(pretty.clone(), window, cx);
                });
                self.editor.syncing = false;
                self.editor.body_json_error = None;
                if let Some(tab) = self.active_tab_mut() {
                    let changed = !matches!(&tab.spec.body, RequestBody::Json(c) if c == &pretty);
                    tab.spec.body = RequestBody::Json(pretty);
                    if changed {
                        tab.dirty = true;
                    }
                }
                cx.notify();
            }
            Err(err) => {
                self.editor.body_json_error = Some(err);
                cx.notify();
            }
        }
    }

    fn add_multipart_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = MultipartField::text("", "");
        let row_inputs = build_multipart_row_inputs(&field, window, cx);
        if let Some(tab) = self.active_tab_mut() {
            if let RequestBody::Multipart(fields) = &mut tab.spec.body {
                fields.push(field);
            }
            tab.dirty = true;
        }
        self.editor.multipart_rows.push(row_inputs);
        cx.notify();
    }

    fn pick_multipart_file(&mut self, row_id: Uuid, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select file for multipart field".into()),
        });
        let tab_id = self.active_tab_id;
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(selected))) = paths.await else {
                return;
            };
            let Some(path) = selected.first().cloned() else {
                return;
            };
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToOwned::to_owned);
            let _ = this.update(cx, |shell, cx| {
                if let Some(tab) = shell.tabs.iter_mut().find(|t| t.id == tab_id)
                    && let RequestBody::Multipart(fields) = &mut tab.spec.body
                    && let Some(f) = fields.iter_mut().find(|f| f.id == row_id)
                {
                    f.value = MultipartFieldValue::File {
                        path,
                        file_name,
                        content_type: None,
                    };
                    tab.dirty = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Saves the active request atomically via `core-storage` (`Ctrl+S`).
    pub fn save_active_request(&mut self, cx: &mut Context<Self>) {
        let tab_id = self.active_tab_id;
        let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };

        let source = self.tabs[tab_idx].source.clone();
        let spec_to_save = self.tabs[tab_idx].spec.clone();

        match source {
            TabSource::Collection {
                collection_id,
                request_id,
            } => {
                let Some(col) = self.collections.iter_mut().find(|c| c.id == collection_id) else {
                    self.status_notice = Some("Parent collection not found".to_owned());
                    cx.notify();
                    return;
                };
                if let Some(req) = find_request_mut(&mut col.items, request_id) {
                    *req = spec_to_save.clone();
                } else {
                    col.items
                        .push(CollectionItem::Request(Box::new(spec_to_save.clone())));
                }
                match self.workspace.save_collection(col) {
                    Ok(_) => {
                        self.tabs[tab_idx].dirty = false;
                        self.status_notice =
                            Some(format!("Saved '{}'", self.tabs[tab_idx].display_title()));
                    }
                    Err(err) => {
                        self.status_notice = Some(format!("Save failed: {err}"));
                    }
                }
            }
            TabSource::Scratch | TabSource::HistorySnapshot => {
                // Save into the first available collection, creating one if none exist.
                if self.collections.is_empty() {
                    let col = core_model::Collection::new("My Requests");
                    if self.workspace.save_collection(&col).is_ok() {
                        self.expanded_collections.insert(col.id);
                        self.collections.push(col);
                    }
                }
                let Some(col) = self.collections.first_mut() else {
                    self.status_notice = Some("No collection available to save into".to_owned());
                    cx.notify();
                    return;
                };
                let col_id = col.id;
                let mut new_spec = spec_to_save;
                if new_spec.name.trim().is_empty() || new_spec.name == "New Request" {
                    new_spec.name = self.tabs[tab_idx].display_title();
                }
                let req_id = new_spec.id;
                col.items
                    .push(CollectionItem::Request(Box::new(new_spec.clone())));
                match self.workspace.save_collection(col) {
                    Ok(_) => {
                        self.expanded_collections.insert(col_id);
                        self.tabs[tab_idx].spec = new_spec;
                        self.tabs[tab_idx].source = TabSource::Collection {
                            collection_id: col_id,
                            request_id: req_id,
                        };
                        self.tabs[tab_idx].dirty = false;
                        self.status_notice = Some(format!(
                            "Saved '{}' to collection",
                            self.tabs[tab_idx].display_title()
                        ));
                    }
                    Err(err) => {
                        self.status_notice = Some(format!("Save failed: {err}"));
                    }
                }
            }
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    pub fn render_request_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let param_count = self
            .active_tab()
            .map(RequestTabCount::active_param_count)
            .unwrap_or(0);
        let header_count = self
            .active_tab()
            .map(RequestTabCount::active_header_count)
            .unwrap_or(0);
        let body_label = match self.active_tab().map(|tb| &tb.spec.body) {
            Some(RequestBody::Json(_)) => "Body (JSON)",
            Some(RequestBody::Raw { .. }) => "Body (Raw)",
            Some(RequestBody::FormUrlEncoded(_)) => "Body (Form)",
            Some(RequestBody::Multipart(_)) => "Body (Multipart)",
            _ => "Body",
        };

        let tabs = [
            (RequestEditorTab::Params, format!("Params ({param_count})")),
            (
                RequestEditorTab::Headers,
                format!("Headers ({header_count})"),
            ),
            (RequestEditorTab::Auth, "Authorization".to_owned()),
            (RequestEditorTab::Body, body_label.to_owned()),
            (RequestEditorTab::Scripts, "Scripts".to_owned()),
            (RequestEditorTab::Settings, "Settings".to_owned()),
        ];

        div()
            .size_full()
            .bg(t.bg_surface)
            .rounded(px(10.0))
            .border_1()
            .border_color(t.border_hairline)
            .flex()
            .flex_col()
            .overflow_hidden()
            // Editor tab strip
            .child(
                div()
                    .h(px(38.0))
                    .flex_shrink_0()
                    .px_3()
                    .border_b_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().h_full().flex().items_center().gap_4().children(
                        tabs.into_iter().map(|(kind, label)| {
                            let is_active = self.active_request_tab == kind;
                            div()
                                .id(SharedString::from(format!("req-tab-{label}")))
                                .h_full()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .border_b_2()
                                .border_color(if is_active {
                                    t.accent_cyan
                                } else {
                                    gpui_kit::transparent_black()
                                })
                                .text_size(px(12.5))
                                .font_weight(if is_active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_active {
                                    t.text_primary
                                } else {
                                    t.text_secondary
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.active_request_tab = kind;
                                    cx.notify();
                                }))
                                .child(label)
                        }),
                    ))
                    .child(
                        div()
                            .id("save-req-btn")
                            .px_2()
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(11.0))
                            .text_color(if self.active_tab().is_some_and(|tb| tb.dirty) {
                                t.accent_cyan
                            } else {
                                t.text_muted
                            })
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_active_request(cx);
                            }))
                            .child(IconName::Save)
                            .child("Ctrl+S"),
                    ),
            )
            // Active editor body
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(match self.active_request_tab {
                        RequestEditorTab::Params => self
                            .render_kv_section(KvTableKind::Params, cx)
                            .into_any_element(),
                        RequestEditorTab::Headers => self
                            .render_kv_section(KvTableKind::Headers, cx)
                            .into_any_element(),
                        RequestEditorTab::Auth => self.render_auth_tab(cx).into_any_element(),
                        RequestEditorTab::Body => self.render_body_tab(cx).into_any_element(),
                        RequestEditorTab::Scripts => self.render_scripts_tab(cx).into_any_element(),
                        RequestEditorTab::Settings => {
                            self.render_settings_tab(cx).into_any_element()
                        }
                    }),
            )
    }

    fn render_kv_section(&self, kind: KvTableKind, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let is_bulk = match kind {
            KvTableKind::Params => self.editor.params_bulk,
            KvTableKind::Headers => self.editor.headers_bulk,
            KvTableKind::FormUrlEncoded => false,
        };
        let can_bulk = matches!(kind, KvTableKind::Params | KvTableKind::Headers);
        let add_label = match kind {
            KvTableKind::Params => "+ Add query parameter",
            KvTableKind::Headers => "+ Add header",
            KvTableKind::FormUrlEncoded => "+ Add form field",
        };

        let (rows_meta, row_inputs): (Vec<(Uuid, bool)>, &[KvRowInputs]) = match kind {
            KvTableKind::Params => (
                self.active_tab()
                    .map(|tb| tb.spec.params.iter().map(|r| (r.id, r.enabled)).collect())
                    .unwrap_or_default(),
                &self.editor.param_rows,
            ),
            KvTableKind::Headers => (
                self.active_tab()
                    .map(|tb| tb.spec.headers.iter().map(|r| (r.id, r.enabled)).collect())
                    .unwrap_or_default(),
                &self.editor.header_rows,
            ),
            KvTableKind::FormUrlEncoded => (
                self.active_tab()
                    .and_then(|tb| match &tb.spec.body {
                        RequestBody::FormUrlEncoded(rows) => {
                            Some(rows.iter().map(|r| (r.id, r.enabled)).collect())
                        }
                        _ => None,
                    })
                    .unwrap_or_default(),
                &self.editor.form_rows,
            ),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top micro toolbar
            .when(can_bulk, |this| {
                this.child(
                    div()
                        .h(px(30.0))
                        .flex_shrink_0()
                        .px_3()
                        .border_b_1()
                        .border_color(t.border_hairline)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(11.0)).text_color(t.text_muted).child(
                            if kind == KvTableKind::Params {
                                "Two-way synced with URL query string"
                            } else {
                                "Supports {{var}} placeholders"
                            },
                        ))
                        .child(
                            div()
                                .id(SharedString::from(format!("bulk-toggle-{kind:?}")))
                                .px_2()
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .bg(if is_bulk {
                                    ObsidianTheme::tint(t.accent_cyan, 0.14)
                                } else {
                                    gpui_kit::transparent_black()
                                })
                                .border_1()
                                .border_color(if is_bulk {
                                    t.border_focus
                                } else {
                                    t.border_hairline
                                })
                                .text_size(px(11.0))
                                .text_color(if is_bulk {
                                    t.accent_cyan
                                } else {
                                    t.text_secondary
                                })
                                .hover(|s| s.bg(t.bg_hover))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_bulk_mode(kind, window, cx);
                                }))
                                .child(if is_bulk {
                                    "Key-Value View"
                                } else {
                                    "Bulk Edit"
                                }),
                        ),
                )
            })
            // Table or Bulk Textarea
            .child(if is_bulk {
                let state = match kind {
                    KvTableKind::Params => &self.editor.params_bulk_input,
                    _ => &self.editor.headers_bulk_input,
                };
                div()
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .font_family(ObsidianTheme::FONT_MONO)
                    .text_size(px(ObsidianTheme::TEXT_CODE_PX))
                    .child(Textarea::new(state).appearance(false).bordered(false))
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("kv-scroll-{kind:?}")))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    // Column headers
                    .child(
                        div()
                            .h(px(28.0))
                            .flex_shrink_0()
                            .px_3()
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .gap_3()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .child(div().w(px(36.0)).flex_shrink_0())
                            .child(div().flex_1().min_w_0().child("Key"))
                            .child(div().flex_1().min_w_0().child("Value"))
                            .child(div().flex_1().min_w_0().child("Description"))
                            .child(div().w(px(26.0)).flex_shrink_0()),
                    )
                    // Rows
                    .children(rows_meta.into_iter().zip(row_inputs.iter()).map(
                        |((row_id, enabled), inputs)| {
                            let entity = cx.entity();
                            div()
                                .h(px(36.0))
                                .flex_shrink_0()
                                .px_3()
                                .border_b_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .items_center()
                                .gap_3()
                                .hover(|s| s.bg(t.bg_hover))
                                // Toggle Switch
                                .child(
                                    div().w(px(36.0)).flex_shrink_0().child(
                                        Switch::new(SharedString::from(format!("sw-{row_id}")))
                                            .checked(enabled)
                                            .with_size(Size::Small)
                                            .color(t.accent_cyan)
                                            .on_change(move |checked, _, cx| {
                                                let val = *checked;
                                                entity.update(cx, |this, cx| {
                                                    this.toggle_kv_row(kind, row_id, val, cx);
                                                });
                                            }),
                                    ),
                                )
                                // Key
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(ObsidianTheme::FONT_MONO)
                                        .text_size(px(12.0))
                                        .opacity(if enabled { 1.0 } else { 0.5 })
                                        .child(
                                            Input::new(&inputs.key)
                                                .appearance(false)
                                                .bordered(false)
                                                .focus_bordered(false),
                                        ),
                                )
                                // Value
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(ObsidianTheme::FONT_MONO)
                                        .text_size(px(12.0))
                                        .opacity(if enabled { 1.0 } else { 0.5 })
                                        .child(
                                            Input::new(&inputs.value)
                                                .appearance(false)
                                                .bordered(false)
                                                .focus_bordered(false),
                                        ),
                                )
                                // Description
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.0))
                                        .text_color(t.text_secondary)
                                        .opacity(if enabled { 1.0 } else { 0.5 })
                                        .child(
                                            Input::new(&inputs.description)
                                                .appearance(false)
                                                .bordered(false)
                                                .focus_bordered(false),
                                        ),
                                )
                                // Delete button
                                .child(
                                    div()
                                        .id(SharedString::from(format!("del-kv-{row_id}")))
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .flex_shrink_0()
                                        .rounded(px(5.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(t.text_muted)
                                        .hover(|s| s.bg(t.bg_elevated).text_color(t.status_danger))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_kv_row(kind, row_id, cx);
                                        }))
                                        .child(IconName::Trash),
                                )
                        },
                    ))
                    // Add row button
                    .child(
                        div()
                            .id(SharedString::from(format!("add-kv-{kind:?}")))
                            .h(px(34.0))
                            .flex_shrink_0()
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(t.text_muted)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.add_kv_row(kind, window, cx);
                            }))
                            .child(add_label),
                    )
                    .into_any_element()
            })
    }

    fn render_auth_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let current_auth = self
            .active_tab()
            .map(|tb| tb.spec.auth.clone())
            .unwrap_or_default();
        let active_mode = match current_auth {
            AuthConfig::None => AuthMode::None,
            AuthConfig::Bearer { .. } => AuthMode::Bearer,
            AuthConfig::Basic { .. } => AuthMode::Basic,
            AuthConfig::ApiKey { .. } => AuthMode::ApiKey,
        };
        let secret_visible = self.editor.auth_secret_visible;

        div()
            .id("auth-tab-scroll")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            // Mode pills
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div().flex().items_center().gap_1p5().children(
                            [
                                (AuthMode::None, "No Auth"),
                                (AuthMode::Bearer, "Bearer Token"),
                                (AuthMode::Basic, "Basic Auth"),
                                (AuthMode::ApiKey, "API Key"),
                            ]
                            .into_iter()
                            .map(|(mode, label)| {
                                let is_active = active_mode == mode;
                                div()
                                    .id(SharedString::from(format!("auth-mode-{label}")))
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .bg(if is_active {
                                        ObsidianTheme::tint(t.accent_cyan, 0.14)
                                    } else {
                                        t.bg_elevated
                                    })
                                    .border_1()
                                    .border_color(if is_active {
                                        t.border_focus
                                    } else {
                                        t.border_hairline
                                    })
                                    .text_size(px(12.0))
                                    .text_color(if is_active {
                                        t.accent_cyan
                                    } else {
                                        t.text_secondary
                                    })
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_auth_mode(mode, window, cx);
                                    }))
                                    .child(label)
                            }),
                        ),
                    )
                    .when(active_mode != AuthMode::None, |this| {
                        this.child(
                            div()
                                .id("toggle-auth-secret-btn")
                                .px_2()
                                .py_1()
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .bg(t.bg_elevated)
                                .border_1()
                                .border_color(t.border_hairline)
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_size(px(11.5))
                                .text_color(t.text_secondary)
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_auth_secret_visibility(window, cx);
                                }))
                                .child(if secret_visible {
                                    IconName::EyeOff
                                } else {
                                    IconName::Eye
                                })
                                .child(if secret_visible { "Hide" } else { "Reveal" }),
                        )
                    }),
            )
            // Mode fields
            .child(match current_auth {
                AuthConfig::None => div()
                    .text_size(px(12.5))
                    .text_color(t.text_muted)
                    .child("This request does not use any authorization header or query key.")
                    .into_any_element(),
                AuthConfig::Bearer { .. } => div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .max_w(px(560.0))
                    .child(self.render_field_label("Token (supports {{var}})"))
                    .child(self.render_input_box(&self.editor.auth_bearer_input, true))
                    .into_any_element(),
                AuthConfig::Basic { .. } => div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .max_w(px(560.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(self.render_field_label("Username"))
                            .child(self.render_input_box(&self.editor.auth_basic_user_input, true)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(self.render_field_label("Password"))
                            .child(self.render_input_box(&self.editor.auth_basic_pass_input, true)),
                    )
                    .into_any_element(),
                AuthConfig::ApiKey { add_to, .. } => div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .max_w(px(560.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(self.render_field_label("Key Name"))
                            .child(self.render_input_box(&self.editor.auth_api_key_input, true)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(self.render_field_label("Value (supports {{var}})"))
                            .child(self.render_input_box(&self.editor.auth_api_value_input, true)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(self.render_field_label("Add to:"))
                            .children(
                                [
                                    (ApiKeyLocation::Header, "Header"),
                                    (ApiKeyLocation::Query, "Query Params"),
                                ]
                                .into_iter()
                                .map(|(loc, label)| {
                                    let is_active = add_to == loc;
                                    div()
                                        .id(SharedString::from(format!("apikey-loc-{label}")))
                                        .px_2p5()
                                        .py(px(3.0))
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .bg(if is_active {
                                            ObsidianTheme::tint(t.accent_cyan, 0.14)
                                        } else {
                                            t.bg_elevated
                                        })
                                        .border_1()
                                        .border_color(if is_active {
                                            t.border_focus
                                        } else {
                                            t.border_hairline
                                        })
                                        .text_size(px(11.5))
                                        .text_color(if is_active {
                                            t.accent_cyan
                                        } else {
                                            t.text_secondary
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(tab) = this.active_tab_mut()
                                                && let AuthConfig::ApiKey { add_to, .. } =
                                                    &mut tab.spec.auth
                                                && *add_to != loc
                                            {
                                                *add_to = loc;
                                                tab.dirty = true;
                                                cx.notify();
                                            }
                                        }))
                                        .child(label)
                                }),
                            ),
                    )
                    .into_any_element(),
            })
    }

    fn render_body_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let current_body = self.active_tab().map(|tb| &tb.spec.body);
        let active_mode = match current_body {
            Some(RequestBody::Json(_)) => BodyMode::Json,
            Some(RequestBody::Raw { .. }) => BodyMode::Raw,
            Some(RequestBody::FormUrlEncoded(_)) => BodyMode::FormUrlEncoded,
            Some(RequestBody::Multipart(_)) => BodyMode::Multipart,
            _ => BodyMode::None,
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Body mode bar
            .child(
                div()
                    .h(px(36.0))
                    .flex_shrink_0()
                    .px_3()
                    .border_b_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div().flex().items_center().gap_1p5().children(
                            [
                                (BodyMode::None, "None"),
                                (BodyMode::Json, "JSON"),
                                (BodyMode::Raw, "Raw"),
                                (BodyMode::FormUrlEncoded, "x-www-form-urlencoded"),
                                (BodyMode::Multipart, "multipart/form-data"),
                            ]
                            .into_iter()
                            .map(|(mode, label)| {
                                let is_active = active_mode == mode;
                                div()
                                    .id(SharedString::from(format!("body-mode-{label}")))
                                    .px_2()
                                    .py(px(2.5))
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .bg(if is_active {
                                        ObsidianTheme::tint(t.accent_cyan, 0.14)
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .border_1()
                                    .border_color(if is_active {
                                        t.border_focus
                                    } else {
                                        t.border_hairline
                                    })
                                    .text_size(px(11.5))
                                    .text_color(if is_active {
                                        t.accent_cyan
                                    } else {
                                        t.text_secondary
                                    })
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_body_mode(mode, window, cx);
                                    }))
                                    .child(label)
                            }),
                        ),
                    )
                    .when(active_mode == BodyMode::Json, |this| {
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(if let Some(err) = &self.editor.body_json_error {
                                    div()
                                        .max_w(px(280.0))
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(t.status_danger)
                                        .child(format!("JSON Error: {err}"))
                                        .into_any_element()
                                } else {
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(t.status_success)
                                        .child("Valid JSON")
                                        .into_any_element()
                                })
                                .child(
                                    div()
                                        .id("prettify-json-btn")
                                        .px_2()
                                        .py(px(2.5))
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .bg(t.bg_elevated)
                                        .border_1()
                                        .border_color(t.border_hairline)
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(px(11.0))
                                        .text_color(t.text_primary)
                                        .hover(|s| s.bg(t.bg_hover))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.prettify_active_json(window, cx);
                                        }))
                                        .child(IconName::Sparkles)
                                        .child("Prettify"),
                                ),
                        )
                    }),
            )
            // Body content
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(match active_mode {
                        BodyMode::None => div()
                            .p_4()
                            .text_size(px(12.5))
                            .text_color(t.text_muted)
                            .child("This request does not have a body.")
                            .into_any_element(),
                        BodyMode::Json => div()
                            .size_full()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .font_family(ObsidianTheme::FONT_MONO)
                            .text_size(px(ObsidianTheme::TEXT_CODE_PX))
                            .child(
                                Editor::new(&self.editor.body_json_editor)
                                    .h(relative(1.0))
                                    .appearance(false)
                                    .bordered(false),
                            )
                            .into_any_element(),
                        BodyMode::Raw => div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(34.0))
                                    .flex_shrink_0()
                                    .px_3()
                                    .border_b_1()
                                    .border_color(t.border_hairline)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(t.text_secondary)
                                            .child("Content-Type:"),
                                    )
                                    .child(
                                        div()
                                            .w(px(220.0))
                                            .font_family(ObsidianTheme::FONT_MONO)
                                            .text_size(px(12.0))
                                            .child(
                                                Input::new(&self.editor.body_raw_ct_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .focus_bordered(false),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .font_family(ObsidianTheme::FONT_MONO)
                                    .text_size(px(ObsidianTheme::TEXT_CODE_PX))
                                    .child(
                                        Editor::new(&self.editor.body_raw_editor)
                                            .h(relative(1.0))
                                            .appearance(false)
                                            .bordered(false),
                                    ),
                            )
                            .into_any_element(),
                        BodyMode::FormUrlEncoded => self
                            .render_kv_section(KvTableKind::FormUrlEncoded, cx)
                            .into_any_element(),
                        BodyMode::Multipart => self.render_multipart_section(cx).into_any_element(),
                    }),
            )
    }

    fn render_multipart_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let fields = self
            .active_tab()
            .and_then(|tb| match &tb.spec.body {
                RequestBody::Multipart(f) => Some(f.clone()),
                _ => None,
            })
            .unwrap_or_default();

        div()
            .id("multipart-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(
                fields
                    .into_iter()
                    .zip(self.editor.multipart_rows.iter())
                    .map(|(field, inputs)| {
                        let row_id = field.id;
                        let enabled = field.enabled;
                        let is_file = matches!(field.value, MultipartFieldValue::File { .. });
                        let file_label = match &field.value {
                            MultipartFieldValue::File {
                                path, file_name, ..
                            } => file_name
                                .clone()
                                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
                            MultipartFieldValue::Text(_) => String::new(),
                        };
                        let entity = cx.entity();

                        div()
                            .h(px(36.0))
                            .flex_shrink_0()
                            .px_3()
                            .border_b_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                Switch::new(SharedString::from(format!("mp-sw-{row_id}")))
                                    .checked(enabled)
                                    .with_size(Size::Small)
                                    .color(t.accent_cyan)
                                    .on_change(move |checked, _, cx| {
                                        let val = *checked;
                                        entity.update(cx, |this, cx| {
                                            if let Some(tab) = this.active_tab_mut()
                                                && let RequestBody::Multipart(fields) =
                                                    &mut tab.spec.body
                                                && let Some(f) =
                                                    fields.iter_mut().find(|f| f.id == row_id)
                                            {
                                                f.enabled = val;
                                                tab.dirty = true;
                                                cx.notify();
                                            }
                                        });
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(140.0))
                                    .font_family(ObsidianTheme::FONT_MONO)
                                    .text_size(px(12.0))
                                    .child(
                                        Input::new(&inputs.key)
                                            .appearance(false)
                                            .bordered(false)
                                            .focus_bordered(false),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("mp-kind-{row_id}")))
                                    .px_1p5()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .text_size(px(10.5))
                                    .text_color(t.text_secondary)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(tab) = this.active_tab_mut()
                                            && let RequestBody::Multipart(fields) =
                                                &mut tab.spec.body
                                            && let Some(f) =
                                                fields.iter_mut().find(|f| f.id == row_id)
                                        {
                                            f.value = if is_file {
                                                MultipartFieldValue::Text(String::new())
                                            } else {
                                                MultipartFieldValue::File {
                                                    path: std::path::PathBuf::new(),
                                                    file_name: None,
                                                    content_type: None,
                                                }
                                            };
                                            tab.dirty = true;
                                        }
                                        this.sync_editor_inputs(window, cx);
                                        cx.notify();
                                    }))
                                    .child(if is_file { "File" } else { "Text" }),
                            )
                            .child(if is_file {
                                div()
                                    .id(SharedString::from(format!("mp-pick-{row_id}")))
                                    .flex_1()
                                    .min_w_0()
                                    .px_2()
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_hairline)
                                    .text_size(px(11.5))
                                    .text_color(if file_label.is_empty() {
                                        t.text_muted
                                    } else {
                                        t.text_primary
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pick_multipart_file(row_id, cx);
                                    }))
                                    .child(if file_label.is_empty() {
                                        "Choose file...".to_owned()
                                    } else {
                                        file_label
                                    })
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(ObsidianTheme::FONT_MONO)
                                    .text_size(px(12.0))
                                    .child(
                                        Input::new(&inputs.text_value)
                                            .appearance(false)
                                            .bordered(false)
                                            .focus_bordered(false),
                                    )
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(t.text_secondary)
                                    .child(
                                        Input::new(&inputs.description)
                                            .appearance(false)
                                            .bordered(false)
                                            .focus_bordered(false),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("mp-del-{row_id}")))
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(t.text_muted)
                                    .hover(|s| s.bg(t.bg_elevated).text_color(t.status_danger))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(tab) = this.active_tab_mut()
                                            && let RequestBody::Multipart(fields) =
                                                &mut tab.spec.body
                                        {
                                            fields.retain(|f| f.id != row_id);
                                            tab.dirty = true;
                                        }
                                        this.editor.multipart_rows.retain(|r| r.id != row_id);
                                        cx.notify();
                                    }))
                                    .child(IconName::Trash),
                            )
                    }),
            )
            .child(
                div()
                    .id("mp-add-btn")
                    .h(px(34.0))
                    .flex_shrink_0()
                    .px_3()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(t.text_muted)
                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.add_multipart_field(window, cx);
                    }))
                    .child("+ Add multipart field"),
            )
    }

    fn render_scripts_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let active = self.editor.active_script_kind;

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(34.0))
                    .flex_shrink_0()
                    .px_3()
                    .border_b_1()
                    .border_color(t.border_hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div().flex().items_center().gap_1p5().children(
                            [
                                (ScriptKind::PreRequest, "Pre-request Script"),
                                (ScriptKind::PostResponse, "Post-response Script"),
                            ]
                            .into_iter()
                            .map(|(kind, label)| {
                                let is_active = active == kind;
                                div()
                                    .id(SharedString::from(format!("script-kind-{label}")))
                                    .px_2()
                                    .py(px(2.5))
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .bg(if is_active {
                                        ObsidianTheme::tint(t.accent_cyan, 0.14)
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .border_1()
                                    .border_color(if is_active {
                                        t.border_focus
                                    } else {
                                        t.border_hairline
                                    })
                                    .text_size(px(11.5))
                                    .text_color(if is_active {
                                        t.accent_cyan
                                    } else {
                                        t.text_secondary
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.editor.active_script_kind = kind;
                                        cx.notify();
                                    }))
                                    .child(label)
                            }),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(t.text_muted)
                            .child("Saved with request · QuickJS execution arrives in Phase 07"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .font_family(ObsidianTheme::FONT_MONO)
                    .text_size(px(ObsidianTheme::TEXT_CODE_PX))
                    .child(
                        Editor::new(match active {
                            ScriptKind::PreRequest => &self.editor.pre_script_editor,
                            ScriptKind::PostResponse => &self.editor.post_script_editor,
                        })
                        .h(relative(1.0))
                        .appearance(false)
                        .bordered(false),
                    ),
            )
    }

    fn render_settings_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let follow_redirects = self.active_tab().is_none_or(|tb| tb.spec.follow_redirects);
        let entity = cx.entity();

        div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .max_w(px(480.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(self.render_field_label("Request Timeout (ms)"))
                    .child(self.render_input_box(&self.editor.timeout_input, true))
                    .when_some(self.editor.timeout_error.as_ref(), |this, err| {
                        this.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(t.status_danger)
                                .child(err.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(self.render_field_label("Proxy URL"))
                    .child(self.render_input_box(&self.editor.proxy_input, true))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(t.text_muted)
                            .child("Optional HTTP/HTTPS/SOCKS proxy (e.g. http://localhost:9090)"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .rounded(px(8.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_hairline)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .child("Follow Redirects"),
                            )
                            .child(
                                div().text_size(px(11.5)).text_color(t.text_muted).child(
                                    "Automatically follow HTTP 3xx responses (up to 10 hops)",
                                ),
                            ),
                    )
                    .child(
                        Switch::new("settings-follow-redirects")
                            .checked(follow_redirects)
                            .with_size(Size::Small)
                            .color(t.accent_cyan)
                            .on_change(move |checked, _, cx| {
                                let val = *checked;
                                entity.update(cx, |this, cx| {
                                    if let Some(tab) = this.active_tab_mut()
                                        && tab.spec.follow_redirects != val
                                    {
                                        tab.spec.follow_redirects = val;
                                        tab.dirty = true;
                                        cx.notify();
                                    }
                                });
                            }),
                    ),
            )
    }

    fn render_field_label(&self, text: &'static str) -> impl IntoElement {
        div()
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.theme.text_secondary)
            .child(text)
    }

    fn render_input_box(&self, state: &Entity<InputState>, mono: bool) -> impl IntoElement {
        let t = self.theme;
        div()
            .px_2p5()
            .py_1()
            .rounded(px(6.0))
            .bg(t.bg_canvas)
            .border_1()
            .border_color(t.border_hairline)
            .when(mono, |this| this.font_family(ObsidianTheme::FONT_MONO))
            .text_size(px(12.5))
            .child(
                Input::new(state)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false),
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthMode {
    None,
    Bearer,
    Basic,
    ApiKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyMode {
    None,
    Json,
    Raw,
    FormUrlEncoded,
    Multipart,
}

trait RequestTabCount {
    fn active_param_count(&self) -> usize;
    fn active_header_count(&self) -> usize;
}

impl RequestTabCount for crate::state::RequestTab {
    fn active_param_count(&self) -> usize {
        self.active_param_count()
    }
    fn active_header_count(&self) -> usize {
        self.active_header_count()
    }
}
