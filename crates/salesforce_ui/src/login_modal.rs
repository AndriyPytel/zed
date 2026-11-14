use crate::open_org::login_args;
use crate::status_item::SalesforceStatusItem;
use anyhow::Result;
use editor::Editor;
use gpui::{
    Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, WeakEntity, Window, px,
};
use serde_json::Value;
use ui::{Checkbox, ToggleState, prelude::*};
use util::ResultExt;
use workspace::{ModalView, Workspace};

const PRODUCTION_URL: &str = "https://login.salesforce.com";
const SANDBOX_URL: &str = "https://test.salesforce.com";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OrgType {
    Production,
    Sandbox,
    Custom,
}

impl OrgType {
    const ALL: [OrgType; 3] = [OrgType::Production, OrgType::Sandbox, OrgType::Custom];

    fn label(self) -> &'static str {
        match self {
            OrgType::Production => "Production",
            OrgType::Sandbox => "Sandbox",
            OrgType::Custom => "Custom URL",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LoginError {
    AliasRequired,
    UrlRequired,
}

impl LoginError {
    fn message(self) -> &'static str {
        match self {
            LoginError::AliasRequired => "Alias is required",
            LoginError::UrlRequired => "URL is required",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct LoginRequest {
    pub alias: String,
    pub instance_url: String,
    pub set_default: bool,
}

impl LoginRequest {
    pub fn args(&self) -> Vec<&str> {
        login_args(Some(&self.alias), Some(&self.instance_url), self.set_default)
    }
}

fn login_request(alias: &str, org_type: OrgType, custom_url: &str, set_default: bool) -> Result<LoginRequest, LoginError> {
    let alias = alias.trim();
    if alias.is_empty() {
        return Err(LoginError::AliasRequired);
    }
    let instance_url = match org_type {
        OrgType::Production => PRODUCTION_URL,
        OrgType::Sandbox => SANDBOX_URL,
        OrgType::Custom => match custom_url.trim() {
            "" => return Err(LoginError::UrlRequired),
            url => url,
        },
    };
    Ok(LoginRequest { alias: alias.to_string(), instance_url: instance_url.to_string(), set_default })
}

pub fn login_outcome_text(outcome: &Result<Value>, alias: &str) -> String {
    match outcome {
        Ok(result) => format!("Logged in as {}", result["username"].as_str().unwrap_or(alias)),
        Err(error) => error.to_string(),
    }
}

pub fn open(
    workspace: &mut Workspace,
    status: WeakEntity<SalesforceStatusItem>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    workspace.toggle_modal(window, cx, move |window, cx| LoginModal::new(status, window, cx));
}

struct LoginModal {
    status: WeakEntity<SalesforceStatusItem>,
    alias: Entity<Editor>,
    custom_url: Entity<Editor>,
    org_type: OrgType,
    set_default: bool,
    error: Option<LoginError>,
    focus_handle: FocusHandle,
}

impl LoginModal {
    fn new(status: WeakEntity<SalesforceStatusItem>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut editor = Editor::single_line(window, cx);
                editor.set_placeholder_text(placeholder, window, cx);
                editor
            })
        };
        let alias = field("Alias", window, cx);
        let custom_url = field("https://mydomain.my.salesforce.com", window, cx);
        let focus_handle = alias.focus_handle(cx);
        window.focus(&focus_handle, cx);
        Self {
            status,
            alias,
            custom_url,
            org_type: OrgType::Production,
            set_default: false,
            error: None,
            focus_handle,
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let alias = self.alias.read(cx).text(cx);
        let custom_url = self.custom_url.read(cx).text(cx);
        match login_request(&alias, self.org_type, &custom_url, self.set_default) {
            Ok(request) => {
                self.status.update(cx, |status, cx| status.log_in(request, window, cx)).log_err();
                cx.emit(DismissEvent);
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}

impl EventEmitter<DismissEvent> for LoginModal {}
impl ModalView for LoginModal {}

impl Focusable for LoginModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LoginModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let error_border = cx.theme().status().error_border;
        let field = |editor: &Entity<Editor>, invalid: bool| {
            div()
                .w_full()
                .px_2()
                .py_1()
                .border_1()
                .border_color(if invalid { error_border } else { colors.border })
                .rounded_sm()
                .child(editor.clone())
        };
        let mut modal = v_flex()
            .key_context("SalesforceLogin")
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)))
            .elevation_3(cx)
            .w(px(460.))
            .p_3()
            .gap_2()
            .child(Headline::new("Log in to Org").size(HeadlineSize::Small))
            .child(field(&self.alias, self.error == Some(LoginError::AliasRequired)))
            .child(h_flex().gap_1().children(OrgType::ALL.into_iter().map(|org_type| {
                Button::new(("sf-login-type", org_type as usize), org_type.label())
                    .toggle_state(self.org_type == org_type)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.org_type = org_type;
                        this.error = None;
                        cx.notify();
                    }))
            })));
        if self.org_type == OrgType::Custom {
            modal = modal.child(field(&self.custom_url, self.error == Some(LoginError::UrlRequired)));
        }
        modal = modal.child(
            Checkbox::new("sf-login-default", if self.set_default { ToggleState::Selected } else { ToggleState::Unselected })
                .label("Set as default")
                .on_click(cx.listener(|this, state: &ToggleState, _, cx| {
                    this.set_default = state.selected();
                    cx.notify();
                })),
        );
        if let Some(error) = self.error {
            modal = modal.child(Label::new(error.message()).color(Color::Error));
        }
        modal.child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(Button::new("sf-login-cancel", "Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))))
                .child(
                    Button::new("sf-login-confirm", "Log in")
                        .style(ButtonStyle::Filled)
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sf::parse_envelope;
    use serde_json::json;

    #[test]
    fn production_and_sandbox_use_their_login_urls() {
        let request = |org_type| login_request("dev", org_type, "", false).unwrap();
        assert_eq!(request(OrgType::Production).instance_url, "https://login.salesforce.com");
        assert_eq!(request(OrgType::Sandbox).instance_url, "https://test.salesforce.com");
    }

    #[test]
    fn custom_url_is_trimmed_and_required() {
        let request = login_request("dev", OrgType::Custom, "  https://acme.my.salesforce.com ", true).unwrap();
        assert_eq!(request.instance_url, "https://acme.my.salesforce.com");
        assert!(request.set_default);
        assert_eq!(login_request("dev", OrgType::Custom, "  ", false), Err(LoginError::UrlRequired));
    }

    #[test]
    fn production_and_sandbox_ignore_a_leftover_custom_url() {
        let request = login_request("dev", OrgType::Sandbox, "https://acme.my.salesforce.com", false).unwrap();
        assert_eq!(request.instance_url, "https://test.salesforce.com");
    }

    #[test]
    fn an_empty_alias_is_rejected_before_any_login_starts() {
        assert_eq!(login_request("", OrgType::Production, "", false), Err(LoginError::AliasRequired));
        assert_eq!(login_request("   ", OrgType::Sandbox, "", false), Err(LoginError::AliasRequired));
        assert_eq!(login_request(" dev ", OrgType::Sandbox, "", false).unwrap().alias, "dev");
    }

    #[test]
    fn the_login_command_carries_alias_url_and_set_default() {
        let request = login_request("dev", OrgType::Sandbox, "", true).unwrap();
        assert_eq!(
            request.args(),
            ["org", "login", "web", "--alias", "dev", "--instance-url", "https://test.salesforce.com", "--set-default"]
        );
        let request = login_request("dev", OrgType::Production, "", false).unwrap();
        assert_eq!(
            request.args(),
            ["org", "login", "web", "--alias", "dev", "--instance-url", "https://login.salesforce.com"]
        );
    }

    #[test]
    fn a_successful_login_names_the_username_from_the_sf_result() {
        let result = Ok(json!({"username": "me@acme.com", "orgId": "00D"}));
        assert_eq!(login_outcome_text(&result, "dev"), "Logged in as me@acme.com");
    }

    #[test]
    fn a_failed_login_shows_the_sf_error_text() {
        let failed = parse_envelope(br#"{"status":1,"message":"user canceled the login"}"#, "");
        assert_eq!(login_outcome_text(&failed, "dev"), "user canceled the login");
    }
}
