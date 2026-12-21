//! The DenDrop API's data shapes, mirrored from `packages/shared/src/index.ts` in the main
//! DenDrop repository. Only what this client uses is here; unknown fields are ignored, and
//! fields newer servers added are optional, so older and newer servers both parse.

use serde::{Deserialize, Serialize};

/// Ids are SQLite rowids on the server.
pub type Id = i64;

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicUser {
    pub id: Id,
    pub username: String,
    pub display_name: String,
    /// End-to-end encryption public key (P-256, raw, base64url), or null until set up.
    #[serde(default)]
    pub public_key: Option<String>,
    #[serde(default)]
    pub name_color: Option<String>,
    #[serde(default)]
    pub text_color: Option<String>,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub status: Option<CustomStatus>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomStatus {
    #[serde(default)]
    pub emoji: Option<String>,
    pub text: String,
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// The signed-in account (`GET /api/me`).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    #[serde(flatten)]
    pub user: PublicUser,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub is_super_admin: bool,
    #[serde(default)]
    pub is_kid: bool,
}

/// What sign-in methods a server offers (`GET /api/auth/info`).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthInfo {
    pub needs_setup: bool,
    pub oidc: ProviderInfo,
    #[serde(default)]
    pub google: Option<ProviderToggle>,
    pub local_login: bool,
    pub signup: bool,
    #[serde(default)]
    pub passkeys: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ProviderInfo {
    pub enabled: bool,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ProviderToggle {
    pub enabled: bool,
}

/// The second sign-in step, returned by `POST /api/auth/login` instead of [`Me`] when the
/// account has an authenticator app turned on.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TwoFactorChallenge {
    pub ticket: String,
    pub totp: bool,
    #[serde(default)]
    pub passkey: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadState {
    pub user_id: Id,
    #[serde(default)]
    pub message_id: Option<Id>,
}

/// A DM, group DM, notes to self, or the message store behind a server channel or thread.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: Id,
    pub is_group: bool,
    #[serde(default)]
    pub is_notes: bool,
    #[serde(default)]
    pub name: Option<String>,
    pub members: Vec<PublicUser>,
    #[serde(default)]
    pub last_message_at: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub reads: Vec<ReadState>,
    #[serde(default)]
    pub e2ee: Option<ConversationE2ee>,
}

impl Conversation {
    /// What to call this chat in a list, as seen by `me`.
    pub fn title(&self, me: Id) -> String {
        if self.is_notes {
            return "Notes to self".to_owned();
        }
        if let Some(name) = self.name.as_deref().filter(|n| !n.is_empty()) {
            return name.to_owned();
        }
        let others: Vec<&str> = self
            .members
            .iter()
            .filter(|m| m.id != me)
            .map(|m| m.display_name.as_str())
            .collect();
        if others.is_empty() {
            "Just you".to_owned()
        } else {
            others.join(", ")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationE2ee {
    pub version: i64,
    #[serde(default)]
    pub missing: Vec<Id>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub content_type: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub emoji: String,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub user_ids: Vec<Id>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookAuthor {
    #[serde(default)]
    pub id: Option<Id>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: Id,
    pub conversation_id: Id,
    pub author_id: Id,
    pub body: String,
    pub created_at: String,
    #[serde(default)]
    pub edited_at: Option<String>,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// Set when the message is end-to-end encrypted: `body` is then ciphertext.
    #[serde(default)]
    pub key_version: Option<i64>,
    #[serde(default)]
    pub webhook: Option<WebhookAuthor>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub mentions: Vec<Id>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

impl Message {
    pub fn is_encrypted(&self) -> bool {
        self.key_version.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelKind {
    Text,
    Voice,
    Stage,
    Forum,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: Id,
    pub server_id: Id,
    pub kind: ChannelKind,
    /// The conversation holding this channel's messages: they go through the same
    /// `/api/conversations/:id` endpoints as DMs.
    pub conversation_id: Id,
    pub name: String,
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub position: i64,
    #[serde(default)]
    pub category_id: Option<Id>,
    #[serde(default = "yes")]
    pub can_post: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelCategory {
    pub id: Id,
    pub name: String,
    pub position: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMember {
    pub user: PublicUser,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub nickname: Option<String>,
}

/// A chat server you're in, as you see it (`GET /api/servers`).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatServer {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub categories: Vec<ChannelCategory>,
    #[serde(default)]
    pub members: Vec<ServerMember>,
    #[serde(default)]
    pub timed_out_until: Option<String>,
}

impl ChatServer {
    /// Channels in sidebar order: uncategorized first, then each category in order, by position.
    pub fn ordered_channels(&self) -> Vec<(Option<&ChannelCategory>, &Channel)> {
        let mut cats: Vec<&ChannelCategory> = self.categories.iter().collect();
        cats.sort_by_key(|c| c.position);
        let groups = std::iter::once(None).chain(cats.into_iter().map(Some));
        let mut out = Vec::new();
        for cat in groups {
            let id = cat.map(|c| c.id);
            let mut chans: Vec<&Channel> = self
                .channels
                .iter()
                .filter(|c| c.category_id == id)
                .collect();
            chans.sort_by_key(|c| c.position);
            out.extend(chans.into_iter().map(|c| (cat, c)));
        }
        out
    }

    /// The name someone goes by in this server (their nickname, if they set one).
    pub fn member_name(&self, user: Id) -> Option<&str> {
        self.members
            .iter()
            .find(|m| m.user.id == user)
            .map(|m| m.nickname.as_deref().unwrap_or(&m.user.display_name))
    }
}

/// Events the server pushes over `/api/gateway`. Kinds this client doesn't handle yet parse as
/// [`ServerEvent::Other`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type")]
pub enum ServerEvent {
    #[serde(rename = "ready")]
    Ready { user: Me },
    #[serde(rename = "pong")]
    Pong,
    #[serde(rename = "message.created")]
    MessageCreated {
        message: Message,
        #[serde(default)]
        notify: Option<bool>,
        #[serde(default)]
        mentioned: Option<bool>,
        #[serde(default)]
        muted: Option<bool>,
    },
    #[serde(rename = "message.updated")]
    MessageUpdated { message: Message },
    #[serde(rename = "message.reactions", rename_all = "camelCase")]
    MessageReactions {
        conversation_id: Id,
        message_id: Id,
        reactions: Vec<Reaction>,
    },
    #[serde(rename = "conversation.created")]
    ConversationCreated { conversation: Conversation },
    #[serde(rename = "conversation.updated")]
    ConversationUpdated { conversation: Conversation },
    #[serde(rename = "typing", rename_all = "camelCase")]
    Typing { conversation_id: Id, user_id: Id },
    #[serde(rename = "read", rename_all = "camelCase")]
    Read {
        conversation_id: Id,
        user_id: Id,
        message_id: Id,
    },
    #[serde(rename = "presence", rename_all = "camelCase")]
    Presence {
        user_id: Id,
        online: bool,
        #[serde(default)]
        dnd: Option<bool>,
    },
    #[serde(rename = "server.updated")]
    ServerUpdated { server: ChatServer },
    #[serde(rename = "server.removed", rename_all = "camelCase")]
    ServerRemoved { server_id: Id },
    #[serde(rename = "user.updated")]
    UserUpdated { user: PublicUser },
    #[serde(rename = "me.updated")]
    MeUpdated { user: Me },
    #[serde(other)]
    Other,
}

/// Events the client sends over the gateway.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type")]
pub enum ClientEvent {
    #[serde(rename = "typing", rename_all = "camelCase")]
    Typing { conversation_id: Id },
    #[serde(rename = "ping")]
    Ping,
    #[serde(rename = "active")]
    Active { active: bool },
}
