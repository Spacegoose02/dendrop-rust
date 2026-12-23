//! DenDrop for the desktop, in Rust with iced. Talks to an existing DenDrop server.

mod store;
mod theme;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use dendrop_api::gateway::{self, GatewayEvent};
use dendrop_api::{
    ChannelKind, ChatServer, Client, ClientEvent, Conversation, Id, LoginOutcome, Me, Message,
    ServerEvent,
};
use iced::widget::{Space, button, column, container, row, scrollable, text, text_input};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Subscription, Task, Theme, font,
};

use theme::*;

const PAGE: u32 = 50;
/// How long someone shows as typing after their last ping.
const TYPING_SHOWS_FOR: Duration = Duration::from_secs(6);
/// How often to tell others you're typing.
const TYPING_EVERY: Duration = Duration::from_secs(3);

fn main() -> iced::Result {
    iced::application(App::boot, App::update, App::view)
        .title(App::title)
        .subscription(App::subscription)
        .theme(App::theme)
        .window_size((1100.0, 720.0))
        .run()
}

struct App {
    screen: Screen,
}

enum Screen {
    SignIn(SignIn),
    /// Checking a saved session.
    Restoring {
        client: Client,
        server: String,
    },
    Chat(Box<Chat>),
}

#[derive(Default)]
struct SignIn {
    server: String,
    username: String,
    password: String,
    code: String,
    /// Set while waiting for the second step of two-step sign-in.
    ticket: Option<String>,
    client: Option<Client>,
    busy: bool,
    error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Home,
    Server(Id),
}

enum Connection {
    Connecting,
    Online,
    Offline(String),
}

struct Open {
    conversation: Id,
    messages: Vec<Message>,
    loading: bool,
    loading_older: bool,
    at_start: bool,
}

struct Chat {
    client: Client,
    /// The server address as typed: the key its session is saved under.
    server: String,
    me: Me,
    conversations: Vec<Conversation>,
    servers: Vec<ChatServer>,
    place: Place,
    open: Option<Open>,
    draft: String,
    sending: bool,
    /// The draft as it was when the message being sent went off.
    sent_draft: String,
    gateway: Option<gateway::Sender>,
    connection: Connection,
    /// Who's typing where, and when they last said so.
    typing: HashMap<Id, HashMap<Id, Instant>>,
    unread: HashSet<Id>,
    last_typing_sent: Option<Instant>,
    error: Option<String>,
}

#[derive(Debug, Clone)]
enum Msg {
    // Signing in
    ServerChanged(String),
    UsernameChanged(String),
    PasswordChanged(String),
    CodeChanged(String),
    SubmitSignIn,
    LoggedIn(Result<(Client, LoginOutcome), String>),
    TwoFactorDone(Result<(Client, Me, String), String>),
    Restored(Result<Me, String>),
    // Chatting
    Loaded(Result<(Vec<Conversation>, Vec<ChatServer>), String>),
    Pick(Place),
    Open(Id),
    History {
        conversation: Id,
        older: bool,
        result: Result<Vec<Message>, String>,
    },
    LoadOlder,
    DraftChanged(String),
    Send,
    Sent(Result<Message, String>),
    Gateway(GatewayEvent),
    Tick,
    DismissError,
    SignOut,
    Ignore,
}

impl App {
    fn boot() -> (Self, Task<Msg>) {
        let settings = store::load_settings();
        let restore = store::load_session(&settings.server).and_then(|session| {
            Client::new(&settings.server)
                .ok()
                .map(|c| c.with_session(session))
        });
        match restore {
            Some(client) => {
                let c = client.clone();
                let task = Task::perform(
                    async move { c.me().await.map_err(|e| e.to_string()) },
                    Msg::Restored,
                );
                (
                    Self {
                        screen: Screen::Restoring {
                            client,
                            server: settings.server,
                        },
                    },
                    task,
                )
            }
            None => {
                let form = SignIn {
                    server: settings.server,
                    username: settings.username,
                    ..Default::default()
                };
                (
                    Self {
                        screen: Screen::SignIn(form),
                    },
                    Task::none(),
                )
            }
        }
    }

    fn title(&self) -> String {
        match &self.screen {
            Screen::Chat(chat) => match chat.open_title() {
                Some(t) => format!("{t} · DenDrop"),
                None => "DenDrop".to_owned(),
            },
            _ => "DenDrop".to_owned(),
        }
    }

    fn theme(&self) -> Theme {
        theme::den()
    }

    fn subscription(&self) -> Subscription<Msg> {
        let Screen::Chat(chat) = &self.screen else {
            return Subscription::none();
        };
        let Some(session) = chat.client.session() else {
            return Subscription::none();
        };
        let key = (chat.client.base().to_string(), session.to_owned());
        let live = Subscription::run_with(key, |(base, session)| {
            use futures::StreamExt;
            let base = url::Url::parse(base).expect("the client's base is a valid URL");
            gateway::connect(base, session.clone()).map(Msg::Gateway)
        });
        if chat.typing.values().any(|m| !m.is_empty()) {
            Subscription::batch([
                live,
                iced::time::every(Duration::from_secs(1)).map(|_| Msg::Tick),
            ])
        } else {
            live
        }
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match &mut self.screen {
            Screen::SignIn(form) => {
                return update_sign_in(form, msg).unwrap_or_else(|done| {
                    let (client, me, server) = *done;
                    self.enter_chat(client, me, server)
                });
            }
            Screen::Restoring { client, server } => {
                if let Msg::Restored(result) = msg {
                    let (client, server) = (client.clone(), server.clone());
                    return match result {
                        Ok(me) => self.enter_chat(client, me, server),
                        Err(error) => {
                            store::forget_session(&server);
                            let settings = store::load_settings();
                            self.screen = Screen::SignIn(SignIn {
                                server,
                                username: settings.username,
                                error: Some(format!("Please sign in again ({error})")),
                                ..Default::default()
                            });
                            Task::none()
                        }
                    };
                }
            }
            Screen::Chat(chat) => {
                if matches!(msg, Msg::SignOut) {
                    let mut client = chat.client.clone();
                    store::forget_session(&chat.server);
                    let form = SignIn {
                        server: chat.server.clone(),
                        username: chat.me.user.username.clone(),
                        ..Default::default()
                    };
                    self.screen = Screen::SignIn(form);
                    return Task::perform(async move { client.logout().await.ok() }, |_| {
                        Msg::Ignore
                    });
                }
                if let Msg::Gateway(GatewayEvent::SignedOut) = msg {
                    store::forget_session(&chat.server);
                    let form = SignIn {
                        server: chat.server.clone(),
                        username: chat.me.user.username.clone(),
                        error: Some("You were signed out. Please sign in again.".into()),
                        ..Default::default()
                    };
                    self.screen = Screen::SignIn(form);
                    return Task::none();
                }
                return chat.update(msg);
            }
        }
        Task::none()
    }

    fn enter_chat(&mut self, client: Client, me: Me, server: String) -> Task<Msg> {
        let chat = Chat {
            client,
            server,
            me,
            conversations: Vec::new(),
            servers: Vec::new(),
            place: Place::Home,
            open: None,
            draft: String::new(),
            sending: false,
            sent_draft: String::new(),
            gateway: None,
            connection: Connection::Connecting,
            typing: HashMap::new(),
            unread: HashSet::new(),
            last_typing_sent: None,
            error: None,
        };
        let task = chat.load_lists();
        self.screen = Screen::Chat(Box::new(chat));
        task
    }

    fn view(&self) -> Element<'_, Msg> {
        match &self.screen {
            Screen::SignIn(form) => view_sign_in(form),
            Screen::Restoring { .. } => centered(text("Signing in…").color(TEXT_MUTED)),
            Screen::Chat(chat) => chat.view(),
        }
    }
}

// ---- Signing in -----------------------------------------------------------------------------

/// Handles a sign-in screen message. `Err` carries a finished sign-in, to switch to the chat.
fn update_sign_in(form: &mut SignIn, msg: Msg) -> Result<Task<Msg>, Box<(Client, Me, String)>> {
    match msg {
        Msg::ServerChanged(v) => form.server = v,
        Msg::UsernameChanged(v) => form.username = v,
        Msg::PasswordChanged(v) => form.password = v,
        Msg::CodeChanged(v) => form.code = v,
        Msg::SubmitSignIn if !form.busy => {
            form.error = None;
            if let (Some(ticket), Some(client)) = (form.ticket.clone(), form.client.clone()) {
                form.busy = true;
                let code = form.code.clone();
                return Ok(Task::perform(
                    async move {
                        let mut client = client;
                        let (me, session) = client
                            .login_two_factor(&ticket, &code)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok((client, me, session))
                    },
                    Msg::TwoFactorDone,
                ));
            }
            let client = match Client::new(&form.server) {
                Ok(c) => c,
                Err(e) => {
                    form.error = Some(e.to_string());
                    return Ok(Task::none());
                }
            };
            form.busy = true;
            let (username, password) = (form.username.trim().to_owned(), form.password.clone());
            return Ok(Task::perform(
                async move {
                    let mut client = client;
                    let outcome = client
                        .login(&username, &password)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok((client, outcome))
                },
                Msg::LoggedIn,
            ));
        }
        Msg::LoggedIn(result) => {
            form.busy = false;
            match result {
                Ok((client, LoginOutcome::SignedIn { me, session })) => {
                    return Err(Box::new(finish(form, client, *me, &session)));
                }
                Ok((client, LoginOutcome::TwoFactor(challenge))) => {
                    form.client = Some(client);
                    form.ticket = Some(challenge.ticket);
                    form.code.clear();
                    if !challenge.totp {
                        form.error = Some(
                            "This account signs in with a passkey, which this app can't do yet."
                                .into(),
                        );
                    }
                }
                Err(e) => form.error = Some(e),
            }
        }
        Msg::TwoFactorDone(result) => {
            form.busy = false;
            match result {
                Ok((client, me, session)) => {
                    return Err(Box::new(finish(form, client, me, &session)));
                }
                Err(e) => form.error = Some(e),
            }
        }
        _ => {}
    }
    Ok(Task::none())
}

fn finish(form: &mut SignIn, client: Client, me: Me, session: &str) -> (Client, Me, String) {
    let server = form.server.trim().to_owned();
    store::save_settings(&store::Settings {
        server: server.clone(),
        username: me.user.username.clone(),
    });
    store::save_session(&server, session);
    form.password.clear();
    (client, me, server)
}

fn view_sign_in(form: &SignIn) -> Element<'_, Msg> {
    let busy = form.busy;
    let input = |placeholder: &'static str, value: &str, on: fn(String) -> Msg| {
        let i = text_input(placeholder, value).padding(10).size(15);
        if busy {
            i
        } else {
            i.on_input(on).on_submit(Msg::SubmitSignIn)
        }
    };

    let mut fields = column![
        text("🦝").size(48),
        text("DenDrop").size(28).font(bold()),
        text("Sign in to your DenDrop server").color(TEXT_MUTED),
        Space::new().height(8),
    ]
    .spacing(10)
    .align_x(Alignment::Center);

    if form.ticket.is_some() {
        fields = fields
            .push(
                text("Type the code from your authenticator app, or a recovery code.")
                    .color(TEXT_MUTED),
            )
            .push(input("123456", &form.code, Msg::CodeChanged));
    } else {
        fields = fields
            .push(input(
                "Server address, like chat.example.com",
                &form.server,
                Msg::ServerChanged,
            ))
            .push(input("Username", &form.username, Msg::UsernameChanged))
            .push(input("Password", &form.password, Msg::PasswordChanged).secure(true));
    }

    let label = if busy {
        "Signing in…"
    } else if form.ticket.is_some() {
        "Continue"
    } else {
        "Sign in"
    };
    let submit = button(container(text(label).font(bold())).center_x(Length::Fill))
        .width(Length::Fill)
        .padding(10)
        .style(accent_button)
        .on_press_maybe((!busy).then_some(Msg::SubmitSignIn));
    fields = fields.push(submit);
    if let Some(error) = &form.error {
        fields = fields.push(text(error).color(DANGER));
    }
    fields = fields.push(
        text("Single sign-on (TinyAuth, Google) and passkeys aren't in this app yet: use a password for now.")
            .size(12)
            .color(TEXT_FAINT),
    );

    let card = container(fields.width(340))
        .padding(32)
        .style(|_| panel(BG_SIDEBAR).border(Border::default().rounded(12).color(BORDER).width(1)));
    centered(card)
}

// ---- Chatting -------------------------------------------------------------------------------

impl Chat {
    fn load_lists(&self) -> Task<Msg> {
        let client = self.client.clone();
        Task::perform(
            async move {
                let (convos, servers) = futures::join!(client.conversations(), client.servers());
                Ok((
                    convos.map_err(|e| e.to_string())?,
                    servers.map_err(|e| e.to_string())?,
                ))
            },
            Msg::Loaded,
        )
    }

    fn load_history(&self, conversation: Id, before: Option<Id>) -> Task<Msg> {
        let client = self.client.clone();
        Task::perform(
            async move {
                client
                    .messages(conversation, before, Some(PAGE))
                    .await
                    .map_err(|e| e.to_string())
            },
            move |result| Msg::History {
                conversation,
                older: before.is_some(),
                result,
            },
        )
    }

    fn mark_read(&self, conversation: Id, message: Id) -> Task<Msg> {
        let client = self.client.clone();
        Task::perform(
            async move { client.mark_read(conversation, message).await.ok() },
            |_| Msg::Ignore,
        )
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Loaded(Ok((conversations, servers))) => {
                self.conversations = conversations;
                sort_conversations(&mut self.conversations);
                self.servers = servers;
                if let Place::Server(id) = self.place
                    && !self.servers.iter().any(|s| s.id == id)
                {
                    self.place = Place::Home;
                }
            }
            Msg::Loaded(Err(e)) => self.error = Some(e),
            Msg::Pick(place) => {
                self.place = place;
                // Open the server's first text channel, like the web app.
                if let Place::Server(id) = place
                    && let Some(server) = self.servers.iter().find(|s| s.id == id)
                    && let Some((_, ch)) = server
                        .ordered_channels()
                        .into_iter()
                        .find(|(_, c)| c.kind == ChannelKind::Text)
                {
                    return self.update(Msg::Open(ch.conversation_id));
                }
            }
            Msg::Open(conversation) => {
                if self
                    .open
                    .as_ref()
                    .is_some_and(|o| o.conversation == conversation)
                {
                    return Task::none();
                }
                self.unread.remove(&conversation);
                self.draft.clear();
                self.open = Some(Open {
                    conversation,
                    messages: Vec::new(),
                    loading: true,
                    loading_older: false,
                    at_start: false,
                });
                return self.load_history(conversation, None);
            }
            Msg::History {
                conversation,
                older,
                result,
            } => {
                let Some(open) = self
                    .open
                    .as_mut()
                    .filter(|o| o.conversation == conversation)
                else {
                    return Task::none();
                };
                open.loading = false;
                open.loading_older = false;
                match result {
                    Ok(page) => {
                        let full = page.len() >= PAGE as usize;
                        if older {
                            open.at_start = !full;
                            let mut page = page;
                            page.append(&mut open.messages);
                            open.messages = page;
                        } else {
                            // After a reconnect this is a refresh: keep the earlier messages
                            // already scrolled back to, unless messages were missed in between.
                            if !merge_latest(&mut open.messages, page) {
                                open.at_start = !full;
                            }
                            if let Some(last) = open.messages.last().map(|m| m.id) {
                                return self.mark_read(conversation, last);
                            }
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Msg::LoadOlder => {
                if let Some(open) = self.open.as_mut()
                    && !open.loading_older
                    && !open.at_start
                    && let Some(first) = open.messages.first().map(|m| m.id)
                {
                    open.loading_older = true;
                    let conversation = open.conversation;
                    return self.load_history(conversation, Some(first));
                }
            }
            Msg::DraftChanged(draft) => {
                self.draft = draft;
                if let (Some(open), Some(gw)) = (&self.open, &self.gateway)
                    && !self.draft.is_empty()
                    && self
                        .last_typing_sent
                        .is_none_or(|t| t.elapsed() >= TYPING_EVERY)
                {
                    gw.send(ClientEvent::Typing {
                        conversation_id: open.conversation,
                    });
                    self.last_typing_sent = Some(Instant::now());
                }
            }
            Msg::Send => {
                let body = self.draft.trim().to_owned();
                let Some(open) = &self.open else {
                    return Task::none();
                };
                if body.is_empty() || self.sending {
                    return Task::none();
                }
                self.sending = true;
                self.sent_draft = self.draft.clone();
                let (client, conversation) = (self.client.clone(), open.conversation);
                return Task::perform(
                    async move {
                        client
                            .send_message(conversation, &body)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Msg::Sent,
                );
            }
            Msg::Sent(result) => {
                self.sending = false;
                match result {
                    Ok(message) => {
                        // Only clear the box if it still holds what was sent: opening another
                        // chat while it was sending starts a new draft, which is kept.
                        if self.draft == self.sent_draft {
                            self.draft.clear();
                        }
                        self.last_typing_sent = None;
                        self.add_message(message);
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Msg::Gateway(event) => return self.on_gateway(event),
            Msg::Tick => {
                let now = Instant::now();
                for who in self.typing.values_mut() {
                    who.retain(|_, at| now.duration_since(*at) < TYPING_SHOWS_FOR);
                }
                self.typing.retain(|_, who| !who.is_empty());
            }
            Msg::DismissError => self.error = None,
            _ => {}
        }
        Task::none()
    }

    fn on_gateway(&mut self, event: GatewayEvent) -> Task<Msg> {
        match event {
            GatewayEvent::Connected(sender) => {
                sender.send(ClientEvent::Active { active: true });
                self.gateway = Some(sender);
                self.connection = Connection::Online;
                // Anything could have happened while away: refresh lists and the open chat.
                let mut tasks = vec![self.load_lists()];
                if let Some(open) = &self.open {
                    tasks.push(self.load_history(open.conversation, None));
                }
                return Task::batch(tasks);
            }
            GatewayEvent::Disconnected { reason, retry_in } => {
                self.gateway = None;
                self.connection = Connection::Offline(format!(
                    "{reason}. Trying again in {}s",
                    retry_in.as_secs()
                ));
            }
            GatewayEvent::SignedOut => {}
            GatewayEvent::Event(event) => match *event {
                ServerEvent::MessageCreated { message, muted, .. } => {
                    let conversation = message.conversation_id;
                    let mine = message.author_id == self.me.user.id;
                    if let Some(who) = self.typing.get_mut(&conversation) {
                        who.remove(&message.author_id);
                    }
                    if let Some(c) = self.conversations.iter_mut().find(|c| c.id == conversation) {
                        c.last_message_at = Some(message.created_at.clone());
                        sort_conversations(&mut self.conversations);
                    }
                    let is_open = self
                        .open
                        .as_ref()
                        .is_some_and(|o| o.conversation == conversation);
                    let id = message.id;
                    self.add_message(message);
                    if is_open && !mine {
                        return self.mark_read(conversation, id);
                    }
                    if !is_open && !mine && muted != Some(true) {
                        self.unread.insert(conversation);
                    }
                }
                ServerEvent::MessageUpdated { message } => {
                    if let Some(open) = self
                        .open
                        .as_mut()
                        .filter(|o| o.conversation == message.conversation_id)
                        && let Some(m) = open.messages.iter_mut().find(|m| m.id == message.id)
                    {
                        *m = message;
                    }
                }
                ServerEvent::MessageReactions {
                    conversation_id,
                    message_id,
                    reactions,
                } => {
                    if let Some(open) = self
                        .open
                        .as_mut()
                        .filter(|o| o.conversation == conversation_id)
                        && let Some(m) = open.messages.iter_mut().find(|m| m.id == message_id)
                    {
                        m.reactions = reactions;
                    }
                }
                ServerEvent::ConversationCreated { conversation }
                | ServerEvent::ConversationUpdated { conversation } => {
                    // Server channels and threads have conversations too; only DMs go in the list.
                    if self.is_channel(conversation.id) {
                        return Task::none();
                    }
                    match self
                        .conversations
                        .iter_mut()
                        .find(|c| c.id == conversation.id)
                    {
                        Some(c) => *c = conversation,
                        None => self.conversations.push(conversation),
                    }
                    sort_conversations(&mut self.conversations);
                }
                ServerEvent::Typing {
                    conversation_id,
                    user_id,
                } if user_id != self.me.user.id => {
                    self.typing
                        .entry(conversation_id)
                        .or_default()
                        .insert(user_id, Instant::now());
                }
                ServerEvent::ServerUpdated { server } => {
                    match self.servers.iter_mut().find(|s| s.id == server.id) {
                        Some(s) => *s = server,
                        None => self.servers.push(server),
                    }
                }
                ServerEvent::ServerRemoved { server_id } => {
                    self.servers.retain(|s| s.id != server_id);
                    if self.place == Place::Server(server_id) {
                        self.place = Place::Home;
                        self.open = None;
                    }
                }
                ServerEvent::UserUpdated { user } => {
                    for c in &mut self.conversations {
                        for m in c.members.iter_mut().filter(|m| m.id == user.id) {
                            *m = user.clone();
                        }
                    }
                    for s in &mut self.servers {
                        for m in s.members.iter_mut().filter(|m| m.user.id == user.id) {
                            m.user = user.clone();
                        }
                    }
                }
                ServerEvent::MeUpdated { user } => self.me = user,
                _ => {}
            },
        }
        Task::none()
    }

    fn add_message(&mut self, message: Message) {
        if let Some(open) = self
            .open
            .as_mut()
            .filter(|o| o.conversation == message.conversation_id)
        {
            match open.messages.iter_mut().find(|m| m.id == message.id) {
                Some(m) => *m = message,
                None => {
                    let at = open.messages.partition_point(|m| m.id < message.id);
                    open.messages.insert(at, message);
                }
            }
        }
    }

    // ---- Lookups ----

    fn is_channel(&self, conversation: Id) -> bool {
        self.channel_of(conversation).is_some()
    }

    fn channel_of(&self, conversation: Id) -> Option<(&ChatServer, &dendrop_api::Channel)> {
        self.servers.iter().find_map(|s| {
            s.channels
                .iter()
                .find(|c| c.conversation_id == conversation)
                .map(|c| (s, c))
        })
    }

    fn open_title(&self) -> Option<String> {
        let open = self.open.as_ref()?;
        if let Some((_, ch)) = self.channel_of(open.conversation) {
            return Some(format!("#{}", ch.name));
        }
        self.conversations
            .iter()
            .find(|c| c.id == open.conversation)
            .map(|c| c.title(self.me.user.id))
    }

    /// The name and color to show for someone in a conversation.
    fn author(&self, conversation: Id, user: Id) -> (String, Color) {
        if let Some((server, _)) = self.channel_of(conversation)
            && let Some(m) = server.members.iter().find(|m| m.user.id == user)
        {
            let name = m
                .nickname
                .clone()
                .unwrap_or_else(|| m.user.display_name.clone());
            let color = person_color(m.color.as_deref().or(m.user.name_color.as_deref()), TEXT);
            return (name, color);
        }
        let people = self
            .conversations
            .iter()
            .flat_map(|c| c.members.iter())
            .chain(
                self.servers
                    .iter()
                    .flat_map(|s| s.members.iter().map(|m| &m.user)),
            );
        if user == self.me.user.id {
            return (
                self.me.user.display_name.clone(),
                person_color(self.me.user.name_color.as_deref(), TEXT),
            );
        }
        people
            .into_iter()
            .find(|u| u.id == user)
            .map(|u| {
                (
                    u.display_name.clone(),
                    person_color(u.name_color.as_deref(), TEXT),
                )
            })
            .unwrap_or_else(|| ("Someone".to_owned(), TEXT_MUTED))
    }

    // ---- Views ----

    fn view(&self) -> Element<'_, Msg> {
        row![self.view_rail(), self.view_sidebar(), self.view_chat()]
            .height(Length::Fill)
            .into()
    }

    fn view_rail(&self) -> Element<'_, Msg> {
        let dms_unread = self.unread.iter().any(|c| !self.is_channel(*c));
        let mut items = column![rail_button(
            "🦝".to_owned(),
            self.place == Place::Home,
            dms_unread,
            Msg::Pick(Place::Home)
        )]
        .spacing(8)
        .align_x(Alignment::Center);
        for s in &self.servers {
            let unread = s
                .channels
                .iter()
                .any(|c| self.unread.contains(&c.conversation_id));
            items = items.push(rail_button(
                initials(&s.name),
                self.place == Place::Server(s.id),
                unread,
                Msg::Pick(Place::Server(s.id)),
            ));
        }
        container(scrollable(items).height(Length::Fill))
            .padding([12, 10])
            .width(72)
            .height(Length::Fill)
            .style(|_| panel(BG_RAIL))
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Msg> {
        let open = self.open.as_ref().map(|o| o.conversation);
        let me = self.me.user.id;
        let (heading, list): (String, Element<'_, Msg>) = match self.place {
            Place::Home => {
                let mut list = column![].spacing(2);
                if self.conversations.is_empty() {
                    list = list.push(text("No chats yet.").color(TEXT_FAINT));
                }
                for c in &self.conversations {
                    let icon = if c.is_notes {
                        "📝"
                    } else if c.is_group {
                        "👥"
                    } else {
                        "💬"
                    };
                    let lock = if c.e2ee.is_some() { " 🔒" } else { "" };
                    list = list.push(side_item(
                        format!("{icon}  {}{lock}", c.title(me)),
                        open == Some(c.id),
                        self.unread.contains(&c.id),
                        Msg::Open(c.id),
                    ));
                }
                ("Direct messages".to_owned(), list.into())
            }
            Place::Server(id) => match self.servers.iter().find(|s| s.id == id) {
                None => ("".to_owned(), column![].into()),
                Some(server) => {
                    let mut list = column![].spacing(2);
                    let mut last_cat: Option<Id> = None;
                    for (cat, ch) in server.ordered_channels() {
                        if let Some(cat) = cat
                            && last_cat != Some(cat.id)
                        {
                            last_cat = Some(cat.id);
                            list = list.push(Space::new().height(8)).push(
                                text(cat.name.to_uppercase())
                                    .size(11)
                                    .font(bold())
                                    .color(TEXT_FAINT),
                            );
                        }
                        let (icon, opens) = match ch.kind {
                            ChannelKind::Text => ("#", true),
                            ChannelKind::Voice | ChannelKind::Stage => ("🔊", true),
                            ChannelKind::Forum => ("🗂", false),
                            ChannelKind::Other => ("·", false),
                        };
                        let label = format!("{icon}  {}", ch.name);
                        let item = if opens {
                            side_item(
                                label,
                                open == Some(ch.conversation_id),
                                self.unread.contains(&ch.conversation_id),
                                Msg::Open(ch.conversation_id),
                            )
                        } else {
                            container(text(label).color(TEXT_FAINT))
                                .padding([6, 10])
                                .into()
                        };
                        list = list.push(item);
                    }
                    (server.name.clone(), list.into())
                }
            },
        };

        let (dot, status) = match &self.connection {
            Connection::Online => (ONLINE, "Connected".to_owned()),
            Connection::Connecting => (TEXT_FAINT, "Connecting…".to_owned()),
            Connection::Offline(why) => (DANGER, why.clone()),
        };
        let footer = column![
            row![
                text("●").color(dot).size(12),
                text(&self.me.user.display_name).font(bold())
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text(status).size(11).color(TEXT_FAINT),
            button(text("Sign out").size(12))
                .style(quiet_button)
                .padding([4, 8])
                .on_press(Msg::SignOut),
        ]
        .spacing(4);

        container(
            column![
                text(heading).size(16).font(bold()),
                scrollable(list).height(Length::Fill),
                footer
            ]
            .spacing(12),
        )
        .padding(12)
        .width(250)
        .height(Length::Fill)
        .style(|_| panel(BG_SIDEBAR))
        .into()
    }

    fn view_chat(&self) -> Element<'_, Msg> {
        let Some(open) = &self.open else {
            return container(centered(text("Pick a chat to start.").color(TEXT_MUTED)))
                .style(|_| panel(BG_MAIN))
                .into();
        };
        let channel = self.channel_of(open.conversation);
        let convo = self
            .conversations
            .iter()
            .find(|c| c.id == open.conversation);

        let mut header = row![
            text(self.open_title().unwrap_or_default())
                .size(18)
                .font(bold())
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        if let Some((_, ch)) = channel
            && !ch.topic.is_empty()
        {
            header = header.push(text(&ch.topic).color(TEXT_MUTED).size(13));
        }

        let mut lines = column![].spacing(2).padding([8, 16]);
        if open.loading {
            lines = lines.push(text("Loading…").color(TEXT_MUTED));
        } else if open.at_start {
            lines = lines.push(
                text("This is the start of the chat.")
                    .color(TEXT_FAINT)
                    .size(12),
            );
        } else {
            let label = if open.loading_older {
                "Loading…"
            } else {
                "Load earlier messages"
            };
            lines = lines.push(
                button(text(label).size(12))
                    .style(quiet_button)
                    .on_press(Msg::LoadOlder),
            );
        }
        let mut prev: Option<&Message> = None;
        for m in &open.messages {
            // Group messages from the same person within five minutes under one name.
            let grouped = prev.is_some_and(|p| {
                p.author_id == m.author_id
                    && p.webhook.is_none()
                    && m.webhook.is_none()
                    && minutes_between(&p.created_at, &m.created_at) < 5
            });
            lines = lines.push(self.view_message(m, grouped));
            prev = Some(m);
        }

        let typing = self.typing_line(open.conversation);
        let composer: Element<'_, Msg> = if convo.is_some_and(|c| c.e2ee.is_some()) {
            notice(
                "🔒 This chat is end-to-end encrypted. Encrypted chats come in a later version of this app.",
            )
        } else if channel.is_some_and(|(_, ch)| !ch.can_post) {
            notice("You can read this channel but not post in it.")
        } else {
            let placeholder = format!("Message {}", self.open_title().unwrap_or_default());
            let input = text_input(&placeholder, &self.draft).padding(12).size(15);
            let input = if self.sending {
                input
            } else {
                input.on_input(Msg::DraftChanged).on_submit(Msg::Send)
            };
            input.into()
        };

        let mut body = column![
            container(header)
                .padding([12, 16])
                .width(Length::Fill)
                .style(|_| panel(BG_MAIN).border(Border::default().color(BORDER).width(0))),
        ];
        if let Some(error) = &self.error {
            body = body.push(
                container(
                    row![
                        text(error).color(DANGER),
                        Space::new().width(Length::Fill),
                        button(text("Dismiss").size(12))
                            .style(quiet_button)
                            .on_press(Msg::DismissError)
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([6, 16]),
            );
        }
        body = body
            .push(
                scrollable(lines)
                    .anchor_bottom()
                    .height(Length::Fill)
                    .width(Length::Fill),
            )
            .push(
                container(text(typing).size(12).color(TEXT_MUTED))
                    .padding([0, 16])
                    .height(18),
            )
            .push(container(composer).padding([4, 16]).padding(iced::Padding {
                top: 4.0,
                right: 16.0,
                bottom: 16.0,
                left: 16.0,
            }));

        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| panel(BG_MAIN))
            .into()
    }

    fn view_message<'a>(&'a self, m: &'a Message, grouped: bool) -> Element<'a, Msg> {
        let body: Element<'a, Msg> = if m.deleted {
            text("This message was deleted.")
                .color(TEXT_FAINT)
                .font(italic())
                .into()
        } else if m.is_encrypted() {
            text("🔒 Encrypted message. This app can't open encrypted chats yet.")
                .color(TEXT_FAINT)
                .font(italic())
                .into()
        } else {
            let mut col = column![].spacing(2);
            if !m.body.is_empty() {
                col = col.push(text(&m.body));
            }
            for a in &m.attachments {
                col = col.push(
                    text(format!("📎 {} ({})", a.name, human_size(a.size))).color(TEXT_MUTED),
                );
            }
            if !m.reactions.is_empty() {
                let r = m
                    .reactions
                    .iter()
                    .map(|r| format!("{} {}", r.emoji, r.count.max(r.user_ids.len() as u32)))
                    .collect::<Vec<_>>()
                    .join("   ");
                col = col.push(text(r).size(13).color(TEXT_MUTED));
            }
            col.into()
        };
        if grouped {
            return container(body)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .into();
        }
        let (name, color) = match &m.webhook {
            Some(hook) => (hook.name.clone(), ACCENT),
            None => self.author(m.conversation_id, m.author_id),
        };
        let edited = if m.edited_at.is_some() {
            "  (edited)"
        } else {
            ""
        };
        column![
            Space::new().height(8),
            row![
                text(name).font(bold()).color(color),
                text(format!("{}{edited}", local_time(&m.created_at)))
                    .size(11)
                    .color(TEXT_FAINT)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            body
        ]
        .spacing(2)
        .into()
    }

    fn typing_line(&self, conversation: Id) -> String {
        let Some(who) = self.typing.get(&conversation) else {
            return String::new();
        };
        let names: Vec<String> = who
            .keys()
            .map(|u| self.author(conversation, *u).0)
            .collect();
        match names.len() {
            0 => String::new(),
            1 => format!("{} is typing…", names[0]),
            2 => format!("{} and {} are typing…", names[0], names[1]),
            _ => "Several people are typing…".to_owned(),
        }
    }
}

/// Newest chats first.
fn sort_conversations(list: &mut [Conversation]) {
    list.sort_by(|a, b| {
        let at = |c: &Conversation| {
            c.last_message_at
                .clone()
                .unwrap_or_else(|| c.created_at.clone())
        };
        at(b).cmp(&at(a))
    });
}

// ---- Little helpers ---------------------------------------------------------------------------

fn bold() -> Font {
    Font {
        weight: font::Weight::Bold,
        ..Font::DEFAULT
    }
}

fn italic() -> Font {
    Font {
        style: font::Style::Italic,
        ..Font::DEFAULT
    }
}

fn panel(bg: Color) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg)),
        text_color: Some(TEXT),
        ..Default::default()
    }
}

fn centered<'a>(content: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    container(content).center(Length::Fill).into()
}

fn notice(words: &str) -> Element<'_, Msg> {
    container(text(words).color(TEXT_MUTED))
        .padding(12)
        .width(Length::Fill)
        .style(|_| panel(BG_RAISED).border(Border::default().rounded(8)))
        .into()
}

fn accent_button(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => color_mix(ACCENT, Color::WHITE, 0.15),
        button::Status::Disabled => color_mix(ACCENT, BG_MAIN, 0.5),
        button::Status::Active => ACCENT,
    };
    button::Style {
        background: Some(bg.into()),
        text_color: ACCENT_TEXT,
        border: Border::default().rounded(8),
        ..Default::default()
    }
}

fn quiet_button(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => BG_HOVER,
        _ => BG_RAISED,
    };
    button::Style {
        background: Some(bg.into()),
        text_color: TEXT,
        border: Border::default().rounded(6),
        ..Default::default()
    }
}

fn rail_button<'a>(label: String, selected: bool, unread: bool, on: Msg) -> Element<'a, Msg> {
    let b = button(container(text(label).size(18).font(bold())).center(Length::Fill))
        .width(48)
        .height(48)
        .padding(0)
        .on_press(on)
        .style(move |_, status| {
            let bg = if selected {
                ACCENT
            } else if matches!(status, button::Status::Hovered) {
                BG_HOVER
            } else {
                BG_RAISED
            };
            button::Style {
                background: Some(bg.into()),
                text_color: if selected { ACCENT_TEXT } else { TEXT },
                border: Border::default().rounded(if selected { 16 } else { 24 }),
                ..Default::default()
            }
        });
    let dot = text(if unread { "●" } else { " " }).size(10).color(TEXT);
    row![dot, b].spacing(2).align_y(Alignment::Center).into()
}

fn side_item<'a>(label: String, selected: bool, unread: bool, on: Msg) -> Element<'a, Msg> {
    let t = if unread {
        text(label).font(bold()).color(TEXT)
    } else {
        text(label).color(if selected { TEXT } else { TEXT_MUTED })
    };
    button(t)
        .width(Length::Fill)
        .padding([6, 10])
        .on_press(on)
        .style(move |_, status| button::Style {
            background: (selected || matches!(status, button::Status::Hovered)).then_some(
                Background::Color(if selected { BG_RAISED } else { BG_HOVER }),
            ),
            text_color: TEXT,
            border: Border::default().rounded(6),
            ..Default::default()
        })
        .into()
}

fn color_mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgb(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
    )
}

/// "Raccoon Gang" → "RG", "den" → "D".
fn initials(name: &str) -> String {
    let s: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    if s.is_empty() { "?".to_owned() } else { s }
}

fn human_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{} KB", b >> 10),
        b => format!("{b} B"),
    }
}

fn parse_time(iso: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|t| t.with_timezone(&chrono::Utc))
}

/// A message's time in your time zone: "14:05" today, "Dec 19 14:05" before that.
fn local_time(iso: &str) -> String {
    let Some(t) = parse_time(iso) else {
        return String::new();
    };
    let local = t.with_timezone(&chrono::Local);
    if local.date_naive() == chrono::Local::now().date_naive() {
        local.format("%H:%M").to_string()
    } else {
        local.format("%b %-d %H:%M").to_string()
    }
}

fn minutes_between(a: &str, b: &str) -> i64 {
    match (parse_time(a), parse_time(b)) {
        (Some(a), Some(b)) => (b - a).num_minutes().abs(),
        _ => i64::MAX,
    }
}

/// Puts the newest page of a chat in place of the messages it covers, keeping the earlier ones
/// before it. Returns whether earlier ones were kept. When the page doesn't reach back to what was
/// shown (more was missed than one page), it replaces everything, so no gap is left in between.
fn merge_latest(shown: &mut Vec<Message>, page: Vec<Message>) -> bool {
    let overlaps = match (page.first(), shown.last()) {
        (Some(first), Some(newest)) => first.id <= newest.id,
        _ => false,
    };
    if !overlaps {
        *shown = page;
        return false;
    }
    let first = page[0].id;
    shown.retain(|m| m.id < first);
    let kept = !shown.is_empty();
    shown.extend(page);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_initials() {
        assert_eq!(initials("Raccoon Gang"), "RG");
        assert_eq!(initials("den"), "D");
        assert_eq!(initials("  "), "?");
    }

    #[test]
    fn sizes_files() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2 KB");
        assert_eq!(human_size(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn measures_gaps() {
        assert_eq!(
            minutes_between("2026-12-20T10:00:00.000Z", "2026-12-20T10:04:59.000Z"),
            4
        );
        assert_eq!(minutes_between("bad", "2026-12-20T10:00:00.000Z"), i64::MAX);
    }

    fn messages(ids: impl IntoIterator<Item = Id>, body: &str) -> Vec<Message> {
        ids.into_iter()
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "conversationId": 1, "authorId": 1, "body": body,
                    "createdAt": "2026-12-20T10:00:00.000Z",
                }))
                .unwrap()
            })
            .collect()
    }

    fn ids(shown: &[Message]) -> Vec<Id> {
        shown.iter().map(|m| m.id).collect()
    }

    #[test]
    fn refresh_keeps_earlier_messages() {
        // Scrolled back to 1..=10; while offline 11 and 12 came and 9 was edited.
        let mut shown = messages(1..=10, "old");
        let mut page = messages(8..=12, "new");
        page[1].body = "edited".into();
        assert!(merge_latest(&mut shown, page));
        assert_eq!(ids(&shown), (1..=12).collect::<Vec<_>>());
        assert_eq!(shown[8].body, "edited", "the page's copy wins");
        assert_eq!(shown[0].body, "old");
    }

    #[test]
    fn refresh_replaces_when_too_much_was_missed() {
        let mut shown = messages(1..=10, "old");
        assert!(!merge_latest(&mut shown, messages(20..=24, "new")));
        assert_eq!(ids(&shown), (20..=24).collect::<Vec<_>>());
    }

    #[test]
    fn first_load_takes_the_page() {
        let mut shown = Vec::new();
        assert!(!merge_latest(&mut shown, messages(1..=3, "new")));
        assert_eq!(ids(&shown), vec![1, 2, 3]);
    }
}
