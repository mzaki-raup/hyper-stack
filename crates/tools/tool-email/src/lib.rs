//! The Email activity (`docs/tools/email.md`): the test mail a local SMTP
//! catcher holds, read through one provider trait - Mailpit first. A tab
//! per server; nothing of a message is written to disk or to a log.

pub mod context;
pub mod error;
pub mod guard;
pub mod mime;
pub mod profile;
pub mod provider;
pub mod runner;
mod ui;
pub mod width;

pub use ui::{DESCRIPTOR, EmailFactory};
