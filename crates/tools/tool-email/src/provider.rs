//! The provider model (`docs/tools/email.md` §4.1, ADR-038): one trait
//! every mail catcher answers to, one module per product. What only some
//! products have is a capability ([`Caps`]), asked of the provider and
//! drawn from it - a verb a server cannot do is drawn disabled with the
//! reason, never left out.
//!
//! The trait holds what the screens built so far ask: the server's facts,
//! a page of the list, one message with its headers, its raw source and
//! its parts, and the server's own rendering of it. Delete and the read
//! flag are added by the item that draws them (FEAT-0150); a trait object
//! grows by a method without a change to any caller.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hs_core::service_http::Http;
use serde_json::Value;

mod common;
pub mod inbucket;
pub mod mailcatcher;
pub mod mailhog;
pub mod mailpit;
pub mod smtp4dev;

use crate::profile::ConnectConfig;

/// A failure is a kind the tab words from Fluent ([`MailError`]); none of
/// them holds a URL, a message's subject, a recipient or a body.
pub type Result<T> = std::result::Result<T, MailError>;

pub use crate::error::MailError;

/// The five products of §10, each behind its own provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Product {
    Mailpit,
    MailCatcher,
    MailHog,
    Smtp4dev,
    Inbucket,
}

impl Product {
    pub const ALL: [Product; 5] = [
        Product::Mailpit,
        Product::MailCatcher,
        Product::MailHog,
        Product::Smtp4dev,
        Product::Inbucket,
    ];

    /// The connection kind that opens it.
    pub fn kind(self) -> &'static str {
        match self {
            Product::Mailpit => "mailpit",
            Product::MailCatcher => "mailcatcher",
            Product::MailHog => "mailhog",
            Product::Smtp4dev => "smtp4dev",
            Product::Inbucket => "inbucket",
        }
    }

    pub fn of_kind(kind: &str) -> Option<Product> {
        Product::ALL.into_iter().find(|p| p.kind() == kind)
    }

    /// The product's own name.
    pub fn name(self) -> &'static str {
        match self {
            Product::Mailpit => "Mailpit",
            Product::MailCatcher => "MailCatcher",
            Product::MailHog => "MailHog",
            Product::Smtp4dev => "smtp4dev",
            Product::Inbucket => "Inbucket",
        }
    }

    /// The capability table of §4.1, read from each product's own
    /// documentation and source on 2026-12-01.
    pub fn caps(self) -> Caps {
        match self {
            Product::Mailpit => Caps {
                server_paging: true,
                search: Search::Syntax,
                read_flag: ReadFlag::ReadAndUnread,
                parsed_cc_bcc: true,
                tags: true,
                mailboxes: Mailboxes::None,
                version_api: true,
                rendered_html: true,
            },
            Product::MailCatcher => Caps {
                server_paging: false,
                search: Search::Local,
                read_flag: ReadFlag::None,
                parsed_cc_bcc: false,
                tags: false,
                mailboxes: Mailboxes::None,
                version_api: false,
                rendered_html: true,
            },
            Product::MailHog => Caps {
                server_paging: true,
                search: Search::FromToContaining,
                read_flag: ReadFlag::None,
                parsed_cc_bcc: false,
                tags: false,
                mailboxes: Mailboxes::None,
                version_api: false,
                rendered_html: false,
            },
            // smtp4dev 3.16 serves `/api/Messages/{id}/html` as
            // `text/plain`, which a browser shows as source: no rendered
            // address (seen on the bench, FEAT-0152).
            Product::Smtp4dev => Caps {
                server_paging: true,
                search: Search::Terms,
                read_flag: ReadFlag::ReadOnly,
                parsed_cc_bcc: true,
                tags: false,
                mailboxes: Mailboxes::Listed,
                version_api: true,
                rendered_html: false,
            },
            // Confirmed on the bench (Inbucket 3.2.0, FEAT-0152): the
            // rendered HTML is `/serve/mailbox/{name}/{id}/html`, and
            // `/serve/status` says the version.
            Product::Inbucket => Caps {
                server_paging: false,
                search: Search::Local,
                read_flag: ReadFlag::SeenOnly,
                parsed_cc_bcc: false,
                tags: false,
                mailboxes: Mailboxes::Named,
                version_api: true,
                rendered_html: true,
            },
        }
    }
}

/// How the list is searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    /// The server cannot search: the tab matches sender, recipients and
    /// subject over what it listed, and says the search is local.
    Local,
    /// The server's own query language, passed through as typed
    /// (Mailpit's `from:`, `is:unread` …).
    Syntax,
    /// From, To or Containing (MailHog's v2 search).
    FromToContaining,
    /// Plain search terms (smtp4dev).
    Terms,
}

/// What a product keeps of "has this been read".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFlag {
    /// Nothing: the unread column is left out and the mark verbs are
    /// disabled with one reason.
    None,
    /// Read and unread, both settable.
    ReadAndUnread,
    /// Read, set only: Mark Unread is disabled with the reason.
    ReadOnly,
    /// Inbucket's `seen`, set only.
    SeenOnly,
}

impl ReadFlag {
    /// Whether the list has an unread column.
    pub fn shown(self) -> bool {
        self != ReadFlag::None
    }
}

/// Whether a server holds several mailboxes, and who names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mailboxes {
    None,
    /// The server lists them (smtp4dev).
    Listed,
    /// The connection names them; the server cannot list them (Inbucket).
    Named,
}

/// What a product can do, for the screens to draw or disable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// The server pages the list; otherwise it is paged here, capped.
    pub server_paging: bool,
    pub search: Search,
    pub read_flag: ReadFlag,
    /// Cc and Bcc come parsed; otherwise they are read from the headers.
    pub parsed_cc_bcc: bool,
    pub tags: bool,
    pub mailboxes: Mailboxes,
    /// The server says its version over its API.
    pub version_api: bool,
    /// The server renders a message's HTML at an address of its own.
    pub rendered_html: bool,
}

/// What a session learned when it connected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerInfo {
    /// The product's name ("Mailpit").
    pub product: String,
    /// Its version without the leading `v` ("1.34.1"); empty where the
    /// server does not say (a version fact, not an error, §4.1).
    pub version: String,
    /// What the server holds in all, where it says.
    pub messages: Option<u64>,
    pub unread: Option<u64>,
}

impl ServerInfo {
    /// "Mailpit 1.34.1", or the product alone.
    pub fn label(&self) -> String {
        format!("{} {}", self.product, self.version)
            .trim()
            .to_string()
    }
}

/// A sender or recipient as the server parsed it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Address {
    pub name: String,
    pub address: String,
}

impl Address {
    /// The address, or the name where there is no address.
    pub fn shown(&self) -> &str {
        if self.address.is_empty() {
            &self.name
        } else {
            &self.address
        }
    }
}

/// One row of the list: what every product's list gives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// The server's own id, which every later call is made with.
    pub id: String,
    /// The `Message-ID` header.
    pub message_id: String,
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub received: Option<DateTime<Utc>>,
    pub size: u64,
    pub attachments: u32,
    /// `None` on a server that keeps no read flag.
    pub read: Option<bool>,
    pub tags: Vec<String>,
}

/// What the list asks for: a page, and the search's text as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListQuery {
    pub start: u64,
    pub limit: u64,
    pub search: String,
    /// The mailbox, on a server that has several (§4.2); empty for its
    /// first, or a server with none.
    pub mailbox: String,
}

/// A page of the list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// Newest first.
    pub messages: Vec<Summary>,
    /// The offset of the first.
    pub start: u64,
    /// How many match the query (all of them with no search).
    pub matched: u64,
    /// How many of those are unread, where the server keeps the flag.
    pub unread: Option<u64>,
    /// How many the server holds in all.
    pub total: u64,
    /// How many of all it holds are unread, where it keeps the flag: the
    /// dashboard's figure, which a search does not change.
    pub total_unread: Option<u64>,
    /// A server that cannot page listed more than the 5,000 kept here.
    pub capped: bool,
    /// The mailbox this page is of, on a server that has several.
    pub mailbox: String,
}

/// A part of a message that is not its text or HTML body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attachment {
    /// The server's id for the part, which [`MailProvider::part`] takes.
    pub part_id: String,
    pub file_name: String,
    pub content_type: String,
    /// `Content-ID`, by which an inline part is named in the HTML.
    pub content_id: String,
    pub size: u64,
    /// Shown in the body (an inline image) rather than attached.
    pub inline: bool,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.content_type.to_ascii_lowercase().starts_with("image/")
    }
}

/// One message, read (§4.4): what every product's reading gives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub message_id: String,
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub reply_to: Vec<Address>,
    pub subject: String,
    pub date: Option<DateTime<Utc>>,
    pub size: u64,
    pub tags: Vec<String>,
    /// The text part; empty where there is none.
    pub text: String,
    /// The HTML part; empty where there is none.
    pub html: String,
    /// Inline parts first, then the attached ones.
    pub attachments: Vec<Attachment>,
    /// Why the source would not decode, where it would not (§4.4): the
    /// message is then shown by its headers and its raw source.
    pub undecoded: Option<String>,
}

/// Every product answers to this.
#[async_trait]
pub trait MailProvider: Send + Sync {
    fn product(&self) -> Product;

    fn caps(&self) -> Caps {
        self.product().caps()
    }

    /// The product, its version and its counts. A server that does not
    /// say its version is not an error.
    async fn info(&self) -> Result<ServerInfo>;

    /// A page of the list, newest first, searched where `q.search` says.
    async fn list(&self, q: &ListQuery) -> Result<Listing>;

    /// One message, by the list's id. Mailpit marks it read when it is
    /// read this way (§4.3).
    async fn message(&self, id: &str) -> Result<Message>;

    /// The message's headers, name and value, in the server's order.
    async fn headers(&self, id: &str) -> Result<Vec<(String, String)>>;

    /// The message's source, the `.eml`.
    async fn raw(&self, id: &str) -> Result<Vec<u8>>;

    /// One part's bytes (an attachment or an inline image).
    async fn part(&self, id: &str, part_id: &str) -> Result<Vec<u8>>;

    /// The server's own rendering of the message's HTML, for Open in
    /// Browser; `None` where the product has none (§4.1). Never carries a
    /// credential: a server with basic auth asks the Browser to sign in.
    fn rendered_url(&self, id: &str) -> Option<String>;

    /// Delete these messages. An empty list deletes nothing and sends
    /// nothing: on Mailpit an empty list means every message.
    async fn delete(&self, ids: &[String]) -> Result<()>;

    /// Delete every message the server holds.
    async fn delete_all(&self, mailbox: &str) -> Result<()>;

    /// The mailboxes to pick from (§4.2): listed by the server (smtp4dev),
    /// named on the connection (Inbucket), none elsewhere.
    async fn mailboxes(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Set these messages read or unread, where [`Caps::read_flag`] allows
    /// it. An empty list changes nothing and sends nothing.
    async fn mark(&self, ids: &[String], read: bool) -> Result<()>;
}

/// The provider for a resolved profile. Builds the HTTP client, which
/// reads the CA file: call it on the runtime.
pub fn open(cfg: &ConnectConfig) -> Result<Arc<dyn MailProvider>> {
    match Product::of_kind(&cfg.kind) {
        Some(Product::Mailpit) => Ok(Arc::new(mailpit::Mailpit::new(
            cfg.http().map_err(MailError::Other)?,
        ))),
        Some(Product::MailCatcher) => Ok(Arc::new(mailcatcher::MailCatcher::new(
            cfg.http().map_err(MailError::Other)?,
        ))),
        Some(Product::MailHog) => Ok(Arc::new(mailhog::MailHog::new(
            cfg.http().map_err(MailError::Other)?,
        ))),
        Some(Product::Smtp4dev) => Ok(Arc::new(smtp4dev::Smtp4dev::new(
            cfg.http().map_err(MailError::Other)?,
        ))),
        Some(Product::Inbucket) => Ok(Arc::new(inbucket::Inbucket::new(
            cfg.http().map_err(MailError::Other)?,
            cfg.mailboxes.clone(),
        ))),
        _ => Err(MailError::Other(format!(
            "{} is not a mail catcher this version can read",
            hs_core::connections::kind_label(&cfg.kind)
        ))),
    }
}

/// Test Connection (§5): the product and its version where the server
/// tells it. A server that is not the product chosen says which one it
/// looks like.
pub async fn test(cfg: &ConnectConfig) -> Result<String> {
    let provider = open(cfg)?;
    let http = cfg.http().map_err(MailError::Other)?;
    let info = provider.info().await?;
    let wanted = provider.product();
    if !info.version.is_empty() {
        return Ok(info.label());
    }
    // No version: a list is the proof it is the product.
    match provider
        .list(&ListQuery {
            start: 0,
            limit: 1,
            search: String::new(),
            mailbox: String::new(),
        })
        .await
    {
        Ok(_) => Ok(info.label()),
        Err(e) => match looks_like(&http).await {
            Some(other) if other != wanted => Err(MailError::LooksLike(other)),
            _ => Err(e),
        },
    }
}

/// Which product a server answers as, from the shape of a few cheap
/// reads; `None` when none fits. Only Test Connection asks, after the
/// chosen product's own reads failed.
pub async fn looks_like(http: &Http) -> Option<Product> {
    let get = |path: &'static str| async move {
        let resp = http.request(reqwest::Method::GET, path).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        serde_json::from_str::<Value>(&resp.text().await.ok()?).ok()
    };
    if let Some(v) = get("/api/v1/info").await
        && v.get("Version").is_some()
        && v.get("Messages").is_some()
    {
        return Some(Product::Mailpit);
    }
    if let Some(v) = get("/api/v2/messages?limit=1").await
        && v.get("items").is_some()
        && v.get("total").is_some()
    {
        return Some(Product::MailHog);
    }
    if let Some(v) = get("/api/Version").await
        && v.as_object()
            .is_some_and(|o| o.keys().any(|k| k.eq_ignore_ascii_case("version")))
    {
        return Some(Product::Smtp4dev);
    }
    if let Some(v) = get("/messages").await
        && v.is_array()
    {
        return Some(Product::MailCatcher);
    }
    if let Some(v) = get("/api/v1/mailbox/hyperstack-probe").await
        && v.is_array()
    {
        return Some(Product::Inbucket);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §4.1's table, row by row.
    #[test]
    fn the_capability_table_is_the_specs() {
        use Product::*;
        let c = |p: Product| p.caps();
        // Server-side paging.
        assert_eq!(
            Product::ALL.map(|p| c(p).server_paging),
            [true, false, true, true, false]
        );
        // Server-side search.
        assert_eq!(c(Mailpit).search, Search::Syntax);
        assert_eq!(c(MailCatcher).search, Search::Local);
        assert_eq!(c(MailHog).search, Search::FromToContaining);
        assert_eq!(c(Smtp4dev).search, Search::Terms);
        assert_eq!(c(Inbucket).search, Search::Local);
        // Read flag.
        assert_eq!(c(Mailpit).read_flag, ReadFlag::ReadAndUnread);
        assert_eq!(c(MailCatcher).read_flag, ReadFlag::None);
        assert_eq!(c(MailHog).read_flag, ReadFlag::None);
        assert_eq!(c(Smtp4dev).read_flag, ReadFlag::ReadOnly);
        assert_eq!(c(Inbucket).read_flag, ReadFlag::SeenOnly);
        assert!(!c(MailHog).read_flag.shown());
        assert!(c(Inbucket).read_flag.shown());
        // Parsed Cc and Bcc; tags.
        assert_eq!(
            Product::ALL.map(|p| c(p).parsed_cc_bcc),
            [true, false, false, true, false]
        );
        assert_eq!(
            Product::ALL.map(|p| c(p).tags),
            [true, false, false, false, false]
        );
        // Mailboxes.
        assert_eq!(c(Smtp4dev).mailboxes, Mailboxes::Listed);
        assert_eq!(c(Inbucket).mailboxes, Mailboxes::Named);
        assert_eq!(c(Mailpit).mailboxes, Mailboxes::None);
        // Version from the API; a rendered-HTML address.
        // As confirmed on the bench (FEAT-0152): Inbucket says its version
        // and renders a message's HTML; smtp4dev's HTML comes as text.
        assert_eq!(
            Product::ALL.map(|p| c(p).version_api),
            [true, false, false, true, true]
        );
        assert_eq!(
            Product::ALL.map(|p| c(p).rendered_html),
            [true, true, false, false, true]
        );
    }

    #[test]
    fn every_product_has_its_kind_and_name() {
        for p in Product::ALL {
            assert_eq!(Product::of_kind(p.kind()), Some(p));
            assert!(!p.name().is_empty());
        }
        assert_eq!(Product::of_kind("smtp"), None);
        // Each kind that exists today opens in this activity.
        for k in hs_core::connections::EMAIL_KINDS {
            assert!(Product::of_kind(k).is_some(), "{k}");
        }
    }

    #[test]
    fn a_label_without_a_version_is_the_product() {
        let mut i = ServerInfo {
            product: "Mailpit".into(),
            ..Default::default()
        };
        assert_eq!(i.label(), "Mailpit");
        i.version = "1.34.1".into();
        assert_eq!(i.label(), "Mailpit 1.34.1");
    }
}
