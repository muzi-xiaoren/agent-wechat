//! WeChat ClawBot (`@weclaw`) chats: receiving their sync stream (`bypsync`),
//! sending messages and status updates (`bypsend`), and reading or changing
//! their contact records (`bypgetcontact`, `bypoplog`).
//!
//! Message sync, sending, and read/unread notices are methods on
//! [`NativeClient`](crate::NativeClient); contact lookups and pin/mute
//! settings return a [`crate::ContactRpc`] for
//! [`NativeClient::contact_rpc_raw`](crate::NativeClient::contact_rpc_raw).

#[path = "byp_contact.rs"]
pub(crate) mod contact;
#[path = "byp_send.rs"]
pub(crate) mod send;
#[path = "byp_sync.rs"]
pub(crate) mod sync;

pub use contact::{
    contacts_request, decode_contacts_response, setting_request, ClawBotChatSetting, CONTACT_LIMIT,
};
pub use send::ClawBotMessage;
pub use sync::{is_clawbot_chat, ClawBotSyncPage};
