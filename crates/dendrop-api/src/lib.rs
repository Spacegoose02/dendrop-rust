//! A client for a DenDrop server: its HTTP API ([`Client`]) and its live event gateway
//! ([`gateway`]). The server is the TypeScript one in the main DenDrop repository; this crate
//! only talks to it.

pub mod client;
pub mod gateway;
pub mod types;

pub use client::{Client, Error, LoginOutcome, Result, SESSION_COOKIE};
pub use types::*;
