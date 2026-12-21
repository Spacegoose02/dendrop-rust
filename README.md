# DenDrop-Rust

A native desktop app for [DenDrop](https://github.com/Spacegoose02/dendrop), written in Rust
with [iced](https://iced.rs). It talks to your existing DenDrop server over the same HTTP API and
live gateway the web app uses, so the server needs no changes.

![Sign-in](docs/sign-in.png)
![A server channel](docs/channel.png)

## What works

- Signing in with a username and password, including two-step sign-in with an authenticator
  app code or a recovery code. The session is kept in your OS keychain (Keychain on Mac,
  Credential Manager on Windows, Secret Service on Linux), so you stay signed in.
- Your DMs, group chats and notes to self, newest first.
- Your chat servers in the rail, with their channels grouped by category.
- Reading messages, loading earlier ones, and sending text messages.
- Live updates: new and edited messages, reactions, typing ("Ada is typing…"), unread dots,
  servers and chats appearing or changing, people renaming themselves. It reconnects by itself
  and refreshes what you missed.
- The Den theme from the web app.

Server addresses without `https://` are tried as https, except ones on your own network
(`192.168.x.x`, `localhost`, `tower`, `tower.local`), which use http, since a DenDrop on an
Unraid box usually has no HTTPS.

## Not yet

These are on the roadmap below. Until then, use the web app for them.

- **Encrypted chats.** Encrypted messages show as "🔒 Encrypted message" and you can't post in an
  encrypted chat yet.
- **Single sign-on** (TinyAuth, Google) and passkeys. Use a password account for now.
- Files, pictures, replies, reactions, editing and deleting, notifications, calls, and
  everything else beyond plain text chat.

## Running it

You need Rust 1.88 or newer ([rustup.rs](https://rustup.rs)).

```sh
cargo run --release -p dendrop-app
```

On Linux you may also need `libxkbcommon-x11` and a Vulkan or OpenGL driver; most desktops have
them already.

Release builds for Windows, Mac and Linux are attached to each
[GitHub release](../../releases). Push a tag like `v0.1.0` to make one.

## How it's built

```
crates/
  dendrop-api/   The client library: HTTP API (client.rs), live gateway (gateway.rs), and the
                 API's types (types.rs), mirrored from packages/shared/src/index.ts in the main repo.
  dendrop-app/   The iced desktop app.
```

`dendrop-api` has no UI code, so it can be reused for a bot, a CLI or a different UI.

## Tests

```sh
cargo test
```

`crates/dendrop-api/tests/live_server.rs` also checks the client against a real DenDrop server:
it signs up two accounts, has them become friends and DM each other, and checks the message and
typing arrive live. It's skipped unless `DENDROP_TEST_URL` is set:

```sh
# in the main dendrop repo
DENDROP_LOCAL_LOGIN=true DENDROP_SIGNUP=true npm run dev:server
# here
DENDROP_TEST_URL=http://localhost:8080 cargo test -p dendrop-api --test live_server
```

Set `DENDROP_TEST_ADMIN` and `DENDROP_TEST_ADMIN_PASSWORD` to an account that can make servers,
and it also makes a server and posts in a channel. CI does all of this against the latest
DenDrop server on every push.

## Roadmap

1. **Text chat** (this version): sign-in, DMs, servers and channels, messages, live updates.
2. **Everyday chatting:** desktop notifications, unread counts from the server, files and
   pictures, replies, reactions, editing and deleting, mentions.
3. **Encryption and sign-in:** end-to-end encrypted chats compatible with the web app (P-256
   ECDH, AES-256-GCM, the passphrase backup), and single sign-on through the browser.
4. **Calls:** voice and video through LiveKit's Rust SDK, push-to-talk.
5. **The rest:** threads, events, kids and family, the couples kit, LootDen, bots, settings.

## License

MIT
