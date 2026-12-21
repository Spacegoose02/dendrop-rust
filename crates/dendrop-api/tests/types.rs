//! JSON shaped like the TypeScript server's answers parses into the Rust types.

use dendrop_api::{ChannelKind, ChatServer, ClientEvent, Conversation, Message, ServerEvent};
use serde_json::json;

fn user(id: i64, name: &str) -> serde_json::Value {
    json!({
        "id": id, "username": name.to_lowercase(), "displayName": name, "publicKey": null,
        "nameColor": null, "textColor": null, "avatar": null, "status": null
    })
}

fn message() -> serde_json::Value {
    json!({
        "id": 42, "conversationId": 7, "authorId": 1, "body": "hi there",
        "createdAt": "2026-12-20T10:00:00.000Z", "editedAt": null, "deleted": false,
        "attachments": [], "keyVersion": null, "webhook": null, "buttons": null,
        "reactions": [{ "emoji": "🦝", "count": 2, "userIds": [1, 2] }],
        "pinned": false, "poll": null, "replyTo": null, "mentions": [], "forwarded": null
    })
}

#[test]
fn parses_a_message() {
    let m: Message = serde_json::from_value(message()).unwrap();
    assert_eq!(m.id, 42);
    assert_eq!(m.body, "hi there");
    assert!(!m.is_encrypted());
    assert_eq!(m.reactions[0].count, 2);
}

#[test]
fn names_conversations() {
    let mut c: Conversation = serde_json::from_value(json!({
        "id": 7, "isGroup": false, "isNotes": false, "name": null,
        "members": [user(1, "Me"), user(2, "Ada")], "lastMessageAt": null,
        "createdAt": "2026-12-01T00:00:00.000Z", "reads": [], "e2ee": null, "guardians": []
    }))
    .unwrap();
    assert_eq!(c.title(1), "Ada");
    c.name = Some("Raccoon gang".into());
    assert_eq!(c.title(1), "Raccoon gang");
    c.is_notes = true;
    assert_eq!(c.title(1), "Notes to self");
}

#[test]
fn orders_channels_like_the_sidebar() {
    let chan = |id: i64, cat: Option<i64>, pos: i64| {
        json!({ "id": id, "serverId": 1, "kind": "text", "conversationId": 100 + id, "name": format!("c{id}"),
                "topic": "", "position": pos, "locked": false, "memberIds": [], "roleIds": [], "tags": [],
                "categoryId": cat, "slowmode": 0, "readOnly": false, "postRoleIds": [], "canPost": true })
    };
    let s: ChatServer = serde_json::from_value(json!({
        "id": 1, "name": "Den", "description": "", "iconUrl": null, "bannerUrl": null, "isPublic": false, "memberCount": 1,
        "channels": [chan(1, Some(20), 0), chan(2, None, 1), chan(3, Some(10), 0), chan(4, None, 0)],
        "categories": [{ "id": 20, "name": "Games", "position": 1 }, { "id": 10, "name": "General", "position": 0 }],
        "members": [{ "user": user(1, "Me"), "role": "owner", "roleIds": [], "color": null, "nickname": "Boss", "joinedAt": "", "xp": null }],
        "somethingNew": { "the client": "ignores this" }
    }))
    .unwrap();
    let order: Vec<i64> = s.ordered_channels().iter().map(|(_, c)| c.id).collect();
    assert_eq!(order, vec![4, 2, 3, 1]);
    assert_eq!(s.member_name(1), Some("Boss"));
    assert_eq!(s.channels[0].kind, ChannelKind::Text);
}

#[test]
fn parses_gateway_events() {
    let e: ServerEvent = serde_json::from_value(
        json!({ "type": "message.created", "message": message(), "notify": true }),
    )
    .unwrap();
    assert!(
        matches!(e, ServerEvent::MessageCreated { ref message, notify: Some(true), .. } if message.id == 42)
    );

    let e: ServerEvent =
        serde_json::from_value(json!({ "type": "typing", "conversationId": 7, "userId": 2 }))
            .unwrap();
    assert_eq!(
        e,
        ServerEvent::Typing {
            conversation_id: 7,
            user_id: 2
        }
    );

    // Kinds this client doesn't handle yet still parse.
    let e: ServerEvent =
        serde_json::from_value(json!({ "type": "level.up", "serverId": 1, "level": 3 })).unwrap();
    assert_eq!(e, ServerEvent::Other);
}

#[test]
fn writes_client_events() {
    assert_eq!(
        serde_json::to_value(ClientEvent::Typing { conversation_id: 7 }).unwrap(),
        json!({ "type": "typing", "conversationId": 7 })
    );
    assert_eq!(
        serde_json::to_value(ClientEvent::Ping).unwrap(),
        json!({ "type": "ping" })
    );
}
