//! The HTTP side of the API. The server keeps sign-ins in a `dendrop_session` cookie; this
//! client reads it from the sign-in response and sends it back on every request, so the app can
//! keep it in the OS keychain instead of a cookie jar.

use reqwest::header::{COOKIE, HeaderValue, SET_COOKIE};
use reqwest::{Method, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use url::Url;

use crate::types::{AuthInfo, ChatServer, Conversation, Id, Me, Message, TwoFactorChallenge};

/// The name of the server's session cookie.
pub const SESSION_COOKIE: &str = "dendrop_session";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("That doesn't look like a server address: {0}")]
    BadUrl(String),
    #[error("Couldn't reach the server: {0}")]
    Network(#[from] reqwest::Error),
    /// The server said no, with its own words (it always answers errors as `{ "error": "..." }`).
    #[error("{message}")]
    Api { status: StatusCode, message: String },
    #[error("The server signed you in but didn't send a session")]
    NoSession,
    #[error("Sign in first")]
    SignedOut,
    #[error("Unexpected answer from the server: {0}")]
    Decode(#[from] serde_json::Error),
}

impl Error {
    /// The session is gone (expired, or signed out elsewhere): the app should show sign-in.
    pub fn is_signed_out(&self) -> bool {
        matches!(self, Error::SignedOut)
            || matches!(self, Error::Api { status, .. } if *status == StatusCode::UNAUTHORIZED)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// What happened after a username and password.
#[derive(Debug, Clone)]
pub enum LoginOutcome {
    SignedIn {
        me: Box<Me>,
        session: String,
    },
    /// The account has two-step sign-in: finish with [`Client::login_two_factor`].
    TwoFactor(TwoFactorChallenge),
}

#[derive(Clone)]
pub struct Client {
    base: Url,
    http: reqwest::Client,
    session: Option<String>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the session token.
        f.debug_struct("Client")
            .field("base", &self.base.as_str())
            .field("signed_in", &self.session.is_some())
            .finish()
    }
}

impl Client {
    /// A client for the server at `address`, like `https://chat.example.com` or `chat.example.com`
    /// (https is assumed when no scheme is given).
    pub fn new(address: &str) -> Result<Self> {
        let base = normalize_base(address)?;
        let http = reqwest::Client::builder()
            .user_agent(concat!("DenDrop-Rust/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            base,
            http,
            session: None,
        })
    }

    /// The same client, signed in with a session token saved earlier.
    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    pub fn base(&self) -> &Url {
        &self.base
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// The full address of a path on the server, such as an attachment's `url`.
    pub fn url(&self, path: &str) -> Result<Url> {
        self.base
            .join(path.trim_start_matches('/'))
            .map_err(|_| Error::BadUrl(path.to_owned()))
    }

    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder> {
        let mut req = self.http.request(method, self.url(path)?);
        if let Some(token) = &self.session {
            let value = HeaderValue::from_str(&format!("{SESSION_COOKIE}={token}"))
                .map_err(|_| Error::SignedOut)?;
            req = req.header(COOKIE, value);
        }
        Ok(req)
    }

    async fn send<T: DeserializeOwned>(&self, req: RequestBuilder) -> Result<T> {
        let res = check(req.send().await?).await?;
        Ok(serde_json::from_slice(&res.bytes().await?)?)
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.send(self.request(Method::GET, path)?).await
    }

    fn require_session(&self) -> Result<()> {
        if self.session.is_some() {
            Ok(())
        } else {
            Err(Error::SignedOut)
        }
    }

    // ---- Signing in ----------------------------------------------------------------------

    /// What sign-in methods the server offers. Works signed out.
    pub async fn auth_info(&self) -> Result<AuthInfo> {
        self.get("/api/auth/info").await
    }

    /// Signs in with a username and password. On success the client keeps the session.
    pub async fn login(&mut self, username: &str, password: &str) -> Result<LoginOutcome> {
        let req = self
            .request(Method::POST, "/api/auth/login")?
            .json(&json!({ "username": username, "password": password }));
        let res = check(req.send().await?).await?;
        let session = session_from(res.headers());
        let body: LoginBody = serde_json::from_slice(&res.bytes().await?)?;
        match body {
            LoginBody::TwoFactor { two_factor } => Ok(LoginOutcome::TwoFactor(two_factor)),
            LoginBody::Me(me) => {
                let session = session.ok_or(Error::NoSession)?;
                self.session = Some(session.clone());
                Ok(LoginOutcome::SignedIn { me, session })
            }
        }
    }

    /// The second step: a code from an authenticator app, or a recovery code.
    pub async fn login_two_factor(&mut self, ticket: &str, code: &str) -> Result<(Me, String)> {
        let req = self
            .request(Method::POST, "/api/auth/2fa")?
            .json(&json!({ "ticket": ticket, "code": code.trim() }));
        let res = check(req.send().await?).await?;
        let session = session_from(res.headers()).ok_or(Error::NoSession)?;
        let me: Me = serde_json::from_slice(&res.bytes().await?)?;
        self.session = Some(session.clone());
        Ok((me, session))
    }

    /// Ends this session on the server and forgets it here.
    pub async fn logout(&mut self) -> Result<()> {
        if self.session.is_some() {
            let _: serde_json::Value = self
                .send(self.request(Method::POST, "/api/auth/logout")?)
                .await?;
        }
        self.session = None;
        Ok(())
    }

    pub async fn me(&self) -> Result<Me> {
        self.require_session()?;
        self.get("/api/me").await
    }

    // ---- Chats -----------------------------------------------------------------------------

    /// Your DMs, group chats and notes to self.
    pub async fn conversations(&self) -> Result<Vec<Conversation>> {
        self.require_session()?;
        self.get("/api/conversations").await
    }

    /// The chat servers you're in, with their channels and members.
    pub async fn servers(&self) -> Result<Vec<ChatServer>> {
        self.require_session()?;
        self.get("/api/servers").await
    }

    /// A page of messages, oldest first: the newest ones, or those before `before`.
    pub async fn messages(
        &self,
        conversation: Id,
        before: Option<Id>,
        limit: Option<u32>,
    ) -> Result<Vec<Message>> {
        self.require_session()?;
        let mut req = self.request(
            Method::GET,
            &format!("/api/conversations/{conversation}/messages"),
        )?;
        if let Some(before) = before {
            req = req.query(&[("before", before.to_string())]);
        }
        if let Some(limit) = limit {
            req = req.query(&[("limit", limit.to_string())]);
        }
        self.send(req).await
    }

    /// Sends a plain text message. (Encrypted chats refuse plain messages; see the roadmap.)
    pub async fn send_message(&self, conversation: Id, body: &str) -> Result<Message> {
        self.require_session()?;
        let req = self
            .request(
                Method::POST,
                &format!("/api/conversations/{conversation}/messages"),
            )?
            .json(&json!({ "body": body }));
        self.send(req).await
    }

    /// Opens a DM with one person, or a group chat with several. A DM that already exists is
    /// returned as is.
    pub async fn start_conversation(
        &self,
        people: &[Id],
        name: Option<&str>,
    ) -> Result<Conversation> {
        self.require_session()?;
        let body = match people {
            [one] if name.is_none() => json!({ "userId": one }),
            _ => json!({ "userIds": people, "name": name }),
        };
        self.send(
            self.request(Method::POST, "/api/conversations")?
                .json(&body),
        )
        .await
    }

    /// Marks a conversation read up to `message`.
    pub async fn mark_read(&self, conversation: Id, message: Id) -> Result<()> {
        self.require_session()?;
        let req = self
            .request(
                Method::POST,
                &format!("/api/conversations/{conversation}/read"),
            )?
            .json(&json!({ "messageId": message }));
        let _: serde_json::Value = self.send(req).await?;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LoginBody {
    TwoFactor {
        #[serde(rename = "twoFactor")]
        two_factor: TwoFactorChallenge,
    },
    Me(Box<Me>),
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

/// Turns a non-2xx answer into [`Error::Api`] with the server's message.
async fn check(res: reqwest::Response) -> Result<reqwest::Response> {
    let status = res.status();
    if status.is_success() {
        return Ok(res);
    }
    let bytes = res.bytes().await.unwrap_or_default();
    let message = serde_json::from_slice::<ErrorBody>(&bytes)
        .map(|b| b.error)
        .unwrap_or_else(|_| {
            status
                .canonical_reason()
                .unwrap_or("Request failed")
                .to_owned()
        });
    Err(Error::Api { status, message })
}

/// The session token from a response's `Set-Cookie` headers, if one was set.
pub(crate) fn session_from(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|cookie| {
            let first = cookie.split(';').next()?.trim();
            let (name, value) = first.split_once('=')?;
            (name.trim() == SESSION_COOKIE && !value.is_empty()).then(|| value.trim().to_owned())
        })
}

/// `chat.example.com` → `https://chat.example.com/`, and `192.168.1.5:8080` →
/// `http://192.168.1.5:8080/` (a server on your own network, like an Unraid box, usually has no
/// HTTPS). Keeps any path, so a server behind a reverse proxy at `/dendrop` works too.
pub(crate) fn normalize_base(address: &str) -> Result<Url> {
    let trimmed = address.trim();
    if trimmed.is_empty() {
        return Err(Error::BadUrl(address.to_owned()));
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_owned()
    } else if is_home_network(trimmed) {
        format!("http://{trimmed}")
    } else {
        format!("https://{trimmed}")
    };
    let mut url = Url::parse(&with_scheme).map_err(|_| Error::BadUrl(address.to_owned()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(Error::BadUrl(address.to_owned()));
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// Whether an address without a scheme is on this machine or the home network: `localhost`,
/// a private or loopback IP, a `.local` name, or a bare machine name like `tower`.
fn is_home_network(address: &str) -> bool {
    let Ok(url) = Url::parse(&format!("http://{address}")) else {
        return false;
    };
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        Some(url::Host::Domain(name)) => {
            name == "localhost" || name.ends_with(".local") || !name.contains('.')
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderMap;

    #[test]
    fn normalizes_addresses() {
        assert_eq!(
            normalize_base("chat.example.com").unwrap().as_str(),
            "https://chat.example.com/"
        );
        assert_eq!(
            normalize_base(" http://10.0.0.5:8080 ").unwrap().as_str(),
            "http://10.0.0.5:8080/"
        );
        assert_eq!(
            normalize_base("https://example.com/dendrop")
                .unwrap()
                .as_str(),
            "https://example.com/dendrop/"
        );
        assert!(normalize_base("").is_err());
        assert!(normalize_base("ftp://example.com").is_err());
    }

    #[test]
    fn guesses_http_on_the_home_network() {
        let base = |a: &str| normalize_base(a).unwrap().to_string();
        assert_eq!(base("192.168.1.5:8080"), "http://192.168.1.5:8080/");
        assert_eq!(base("localhost:8080"), "http://localhost:8080/");
        assert_eq!(base("tower:8080"), "http://tower:8080/");
        assert_eq!(base("tower.local"), "http://tower.local/");
        assert_eq!(base("8.8.8.8"), "https://8.8.8.8/");
        assert_eq!(base("https://192.168.1.5"), "https://192.168.1.5/");
    }

    #[test]
    fn joins_paths_under_a_prefix() {
        let c = Client::new("https://example.com/dendrop").unwrap();
        assert_eq!(
            c.url("/api/me").unwrap().as_str(),
            "https://example.com/dendrop/api/me"
        );
    }

    #[test]
    fn reads_the_session_cookie() {
        let mut h = HeaderMap::new();
        h.append(
            SET_COOKIE,
            "dendrop_signin=; Path=/api/auth; Max-Age=0"
                .parse()
                .unwrap(),
        );
        h.append(
            SET_COOKIE,
            "dendrop_session=dds_abc123; Path=/; HttpOnly; SameSite=Lax"
                .parse()
                .unwrap(),
        );
        assert_eq!(session_from(&h).as_deref(), Some("dds_abc123"));
        assert_eq!(session_from(&HeaderMap::new()), None);
    }

    #[test]
    fn debug_hides_the_session() {
        let c = Client::new("example.com")
            .unwrap()
            .with_session("dds_secret");
        assert!(!format!("{c:?}").contains("dds_secret"));
    }
}
