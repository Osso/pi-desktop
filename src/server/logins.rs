//! Subscription login inventory and machine-scoped authorization flows.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub id: String,
    pub name: String,
    pub logged_in: bool,
    pub expires: Option<i64>,
}

impl Login {
    fn parse(data: &Value) -> Option<Self> {
        Some(Self {
            id: data["id"].as_str()?.into(),
            name: data["name"].as_str()?.into(),
            logged_in: data["loggedIn"].as_bool()?,
            expires: data["expires"].as_i64(),
        })
    }
}

#[derive(Debug, Default)]
pub enum LoginList {
    #[default]
    Loading,
    Available(Vec<Login>),
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoginFlow {
    pub login_id: String,
    pub url: String,
    pub user_code: Option<String>,
    pub instructions: Option<String>,
}

impl LoginFlow {
    /// The `redirect_uri` a browser would return to, when it is a loopback
    /// HTTP URL with an explicit port that pi-desktop can listen on.
    pub(crate) fn callback_target(&self) -> Option<crate::app::login_callback::CallbackTarget> {
        crate::app::login_callback::callback_target(&self.url)
    }

    fn parse(data: &Value) -> Option<Self> {
        let user_code = data["userCode"].as_str().map(str::to_owned);
        let url = if user_code.is_some() {
            data["verificationUri"].as_str()?
        } else {
            data["url"].as_str()?
        };
        // These links are displayed and opened outside the application.
        let parsed = reqwest::Url::parse(url).ok()?;
        if !matches!(parsed.scheme(), "https" | "http") {
            return None;
        }
        Some(Self {
            login_id: data["loginId"].as_str()?.into(),
            url: url.into(),
            user_code,
            instructions: data["instructions"].as_str().map(str::to_owned),
        })
    }
}

pub enum LoginAction<'a> {
    Start,
    Finish { login_id: &'a str, code: &'a str },
    Cancel { login_id: &'a str },
    Logout,
}

impl Host {
    pub(super) fn request_logins(&mut self) -> Result<(), String> {
        self.require_online()?;
        self.request(json!({"type":"list_logins"}), Pending::ListLogins);
        Ok(())
    }

    pub(super) fn replace_logins(&mut self, data: &Value) -> Vec<HostEvent> {
        let logins = data["logins"]
            .as_array()
            .and_then(|entries| entries.iter().map(Login::parse).collect::<Option<Vec<_>>>());
        self.logins = match logins {
            Some(logins) => LoginList::Available(logins),
            None => LoginList::Unavailable,
        };
        Vec::new()
    }

    pub(super) fn queue_login_action(
        &mut self,
        id: &str,
        action: LoginAction<'_>,
    ) -> Result<(), String> {
        self.require_online()?;
        let (frame, start) = match action {
            LoginAction::Start => (json!({"type":"start_login", "provider":id}), true),
            LoginAction::Finish { login_id, code } => (
                json!({"type":"finish_login", "loginId":login_id,"code":code}),
                false,
            ),
            LoginAction::Cancel { login_id } => {
                (json!({"type":"cancel_login", "loginId":login_id}), false)
            }
            LoginAction::Logout => (json!({"type":"logout", "provider":id}), false),
        };
        self.request(
            frame,
            Pending::LoginAction {
                id: id.into(),
                start,
            },
        );
        Ok(())
    }

    pub(super) fn login_reply(&self, id: String, start: bool, data: &Value) -> Vec<HostEvent> {
        let result = if start {
            LoginFlow::parse(data)
                .map(Some)
                .ok_or_else(|| "Invalid login response".into())
        } else {
            Ok(None)
        };
        vec![HostEvent::LoginAction { id, result }]
    }
}
