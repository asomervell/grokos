//! The native vibeOS Grok client: no embedded browser, JavaScript, or Linux ABI.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod account;
mod activity;
pub mod auth;
mod avatar;
pub mod control;
mod conversations;
pub mod demo;
mod details;
mod feed;
mod gateway;
pub mod model;
mod navigation;
mod preferences;
mod roster;
mod roster_settings;
pub mod transport;
pub mod ui;
mod watch;
pub mod worker;

pub use model::{Attachment, Conversation, Message};
