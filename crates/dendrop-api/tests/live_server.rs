//! Checks the client against a real DenDrop server. Skipped unless `DENDROP_TEST_URL` points at
//! one with password sign-in and sign-up on, for example a local dev server:
//!
//! ```sh
//! # in the main dendrop repo
//! DENDROP_LOCAL_LOGIN=true DENDROP_SIGNUP=true npm run dev:server
//! # here
//! DENDROP_TEST_URL=http://localhost:8080 cargo test -p dendrop-api --test live_server
//! ```
//!
//! It signs up two throwaway accounts and has them DM each other. When `DENDROP_TEST_ADMIN` and
//! `DENDROP_TEST_ADMIN_PASSWORD` are set, it also makes a chat server and posts in a channel.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dendrop_api::gateway::{self, GatewayEvent};
use dendrop_api::{ChannelKind, Client, Error, LoginOutcome, Me, ServerEvent};
use futures::StreamExt;
use serde_json::json;

const PASSWORD: &str = "raccoons-at-midnight";

fn server() -> Option<String> {
    std::env::var("DENDROP_TEST_URL")
        .ok()
        .filter(|s| !s.is_empty())
}

async fn sign_up(base: &str, username: &str) {
    let res = reqwest::Client::new()
        .post(format!("{}/api/auth/signup", base.trim_end_matches('/')))
        .json(&json!({ "username": username, "displayName": username, "password": PASSWORD }))
        .send()
        .await
        .unwrap();
    assert!(
        res.status().is_success(),
        "sign-up failed: {}",
        res.text().await.unwrap()
    );
}

async fn signed_in(base: &str, username: &str, password: &str) -> (Client, Me) {
    let mut client = Client::new(base).unwrap();
    match client.login(username, password).await.unwrap() {
        LoginOutcome::SignedIn { me, session } => {
            assert!(session.starts_with("dds"), "session tokens start with dds");
            assert_eq!(client.session(), Some(session.as_str()));
            (client, *me)
        }
        LoginOutcome::TwoFactor(_) => {
            panic!("{username} has two-step sign-in on; use an account without it")
        }
    }
}

/// Waits for the first gateway event that `pick` accepts.
async fn wait_for<T>(
    events: &mut (impl futures::Stream<Item = GatewayEvent> + Unpin),
    mut pick: impl FnMut(&GatewayEvent) -> Option<T>,
) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(e) = events.next().await {
            if let Some(found) = pick(&e) {
                return found;
            }
        }
        panic!("the gateway ended");
    })
    .await
    .expect("no matching gateway event within 10s")
}

#[tokio::test]
async fn talks_to_a_real_server() {
    let Some(base) = server() else {
        eprintln!("DENDROP_TEST_URL isn't set: skipping");
        return;
    };
    let info = Client::new(&base).unwrap().auth_info().await.unwrap();
    assert!(
        info.local_login && info.signup,
        "the test server needs password sign-in and sign-up on"
    );

    let tag = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        % 1_000_000_000;
    let (a_name, b_name) = (format!("rust_a{tag}"), format!("rust_b{tag}"));
    sign_up(&base, &a_name).await;
    sign_up(&base, &b_name).await;

    // A wrong password gets the server's own words.
    let err = Client::new(&base)
        .unwrap()
        .login(&a_name, "not-the-password")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, Error::Api { status, .. } if status.as_u16() == 401),
        "{err:?}"
    );
    assert_eq!(err.to_string(), "Wrong username or password");

    let (alice, a) = signed_in(&base, &a_name, PASSWORD).await;
    let (bob, b) = signed_in(&base, &b_name, PASSWORD).await;
    assert_eq!(alice.me().await.unwrap().user.id, a.user.id);

    // Bob listens on the gateway.
    let mut events = Box::pin(gateway::connect(
        bob.base().clone(),
        bob.session().unwrap().to_owned(),
    ));
    let sender = wait_for(&mut events, |e| match e {
        GatewayEvent::Connected(s) => Some(s.clone()),
        _ => None,
    })
    .await;

    // Only friends can DM: Alice asks, Bob accepts.
    raw_post(&alice, "/api/friends", json!({ "username": b_name })).await;
    raw_post(
        &bob,
        &format!("/api/friends/{}/accept", a.user.id),
        json!({}),
    )
    .await;

    // Alice opens a DM and writes.
    let dm = alice.start_conversation(&[b.user.id], None).await.unwrap();
    assert!(!dm.is_group);
    assert_eq!(dm.title(a.user.id), b_name);
    let sent = alice
        .send_message(dm.id, "hello from Rust 🦀")
        .await
        .unwrap();

    let got = wait_for(&mut events, |e| match e {
        GatewayEvent::Event(ev) => match ev.as_ref() {
            ServerEvent::MessageCreated { message, .. } if message.id == sent.id => {
                Some(message.clone())
            }
            _ => None,
        },
        _ => None,
    })
    .await;
    assert_eq!(got.body, "hello from Rust 🦀");
    assert_eq!(got.author_id, a.user.id);

    // Bob sees the DM and its history, and marks it read.
    let convos = bob.conversations().await.unwrap();
    assert!(convos.iter().any(|c| c.id == dm.id));
    let history = bob.messages(dm.id, None, Some(10)).await.unwrap();
    assert_eq!(history.last().map(|m| m.id), Some(sent.id));
    bob.mark_read(dm.id, sent.id).await.unwrap();

    // Typing goes the other way: Alice listens while Bob types.
    let mut a_events = Box::pin(gateway::connect(
        alice.base().clone(),
        alice.session().unwrap().to_owned(),
    ));
    let a_sender = wait_for(&mut a_events, |e| match e {
        GatewayEvent::Connected(s) => Some(s.clone()),
        _ => None,
    })
    .await;
    sender.send(dendrop_api::ClientEvent::Typing {
        conversation_id: dm.id,
    });
    let who = wait_for(&mut a_events, |e| match e {
        GatewayEvent::Event(ev) => match ev.as_ref() {
            ServerEvent::Typing {
                conversation_id,
                user_id,
            } if *conversation_id == dm.id => Some(*user_id),
            _ => None,
        },
        _ => None,
    })
    .await;
    assert_eq!(who, b.user.id);
    drop(a_sender);

    // Signing out ends the session for good.
    let mut bob = bob;
    bob.logout().await.unwrap();
    assert!(bob.me().await.unwrap_err().is_signed_out());

    if let (Ok(admin), Ok(password)) = (
        std::env::var("DENDROP_TEST_ADMIN"),
        std::env::var("DENDROP_TEST_ADMIN_PASSWORD"),
    ) {
        server_channels(&base, &admin, &password).await;
    }
}

/// A request this client has no method for yet, signed in as `client`.
async fn raw_post(client: &Client, path: &str, body: serde_json::Value) {
    let res = reqwest::Client::new()
        .post(client.url(path).unwrap())
        .header(
            "cookie",
            format!("dendrop_session={}", client.session().unwrap()),
        )
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(
        res.status().is_success(),
        "POST {path} failed: {}",
        res.text().await.unwrap()
    );
}

async fn server_channels(base: &str, admin: &str, password: &str) {
    let (client, _) = signed_in(base, admin, password).await;
    raw_post(&client, "/api/servers", json!({ "name": "Rust test den" })).await;

    let servers = client.servers().await.unwrap();
    let den = servers
        .iter()
        .rev()
        .find(|s| s.name == "Rust test den")
        .expect("the new server is listed");
    let (_, general) = den
        .ordered_channels()
        .into_iter()
        .find(|(_, c)| c.kind == ChannelKind::Text)
        .expect("a new server has a text channel");
    let m = client
        .send_message(general.conversation_id, "posted from Rust")
        .await
        .unwrap();
    let history = client
        .messages(general.conversation_id, None, None)
        .await
        .unwrap();
    assert!(history.iter().any(|h| h.id == m.id));
}
