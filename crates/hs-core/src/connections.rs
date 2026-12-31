//! Connection profiles shared by every tool (docs/05 §2.2). One TOML file per
//! profile under `<workspace>/connections/<kind>/<slug>.toml`; kind-specific
//! fields stay a free-form table the owning tool interprets.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::storage;

pub const SCHEMA: u32 = 1;

/// The connection kinds the app knows, in the order they appear in pickers.
/// The id (lowercase) is what is stored; [`kind_label`] gives the display text.
pub const KINDS: &[&str] = &[
    "db",
    "ssh",
    "s3",
    "api",
    "docker",
    "podman",
    "k8s",
    "wincontainer",
    "redis",
    "valkey",
    "mongodb",
    "couchdb",
    "qdrant",
    "elasticsearch",
    "dynamodb",
    "cassandra",
    "webdav",
    "nexus",
    "rabbitmq",
    "kafka",
    "redis-streams",
    "nats",
    "mqtt",
    "jenkins",
    "teamcity",
    "github-actions",
    "gitlab-ci",
    "forgejo-actions",
    "awx",
    "puppet",
    "jira",
    "redmine",
    "github-issues",
    "gitlab-issues",
    "forgejo-issues",
    "confluence",
    "keycloak",
    "ldap",
    "active-directory",
    "metabase",
    "tableau",
    "sasviya",
    "superset",
    "powerbi",
    "grafana",
    "mailpit",
    "mailcatcher",
    "mailhog",
    "smtp4dev",
    "inbucket",
    "hop-server",
];

/// The kinds the Container activity owns (ADR-026,
/// `docs/tools/containers.md` §10.1). A container host is an ordinary
/// connection profile, so the vault, per-environment hosts, read-only
/// handling, folders, tags, pinning and ordering are inherited rather
/// than rewritten - and Settings → Containers is a filtered view of this
/// one store, which is why it can never disagree with Settings →
/// Connections about the same host.
pub const CONTAINER_KINDS: &[&str] = &["docker", "podman", "k8s", "wincontainer"];

/// The kinds the **S3** tool opens.
///
/// All three are file-shaped stores the one browser can show, behind
/// `hs_core::objstore::ObjectStore`: S3 buckets, a WebDAV share and a
/// Nexus Repository's assets. What each can actually do differs, and
/// the store's `caps()` is what the pane asks before it offers a
/// control (`docs/tools/s3.md` §11).
pub const OBJECT_KINDS: &[&str] = &["s3", "webdav", "nexus"];

/// Whether a kind is opened by the S3 (object browser) tool.
pub fn is_object_kind(kind: &str) -> bool {
    OBJECT_KINDS.contains(&kind)
}

/// The kinds the **Redis** tool opens.
///
/// Valkey is a fork of Redis that speaks the same protocol, so the one
/// driver serves both and the client already tells them apart from
/// `INFO` (it reports `valkey_version` instead). The kind exists so
/// that someone running Valkey finds it by name when adding a
/// connection, rather than having to know it is "a Redis".
pub const REDIS_KINDS: &[&str] = &["redis", "valkey"];

/// Whether a kind is opened by the Redis tool.
pub fn is_redis_kind(kind: &str) -> bool {
    REDIS_KINDS.contains(&kind)
}

/// The kinds the **Queue** activity opens (`docs/tools/queue.md` §5).
///
/// `redis-streams` is a kind of its own rather than a reuse of `redis`:
/// the Redis activity opens a `redis` profile, and one profile cannot
/// belong to two activities without the sidebar of each listing the
/// other's servers.
pub const QUEUE_KINDS: &[&str] = &["rabbitmq", "kafka", "redis-streams", "nats", "mqtt"];

/// The kinds the **Automation** activity opens (`docs/tools/automation.md`
/// §5).
pub const AUTOMATION_KINDS: &[&str] = &[
    "jenkins",
    "teamcity",
    "github-actions",
    "gitlab-ci",
    "forgejo-actions",
    "awx",
    "puppet",
];

/// The kinds the **Tracker** activity opens (`docs/tools/tracker.md` §5).
/// The forges' kinds are their own (`github-issues`, not `github`): one
/// repository may be a CI source and an issue tracker, two profiles in
/// two activities.
pub const TRACKER_KINDS: &[&str] = &[
    "jira",
    "redmine",
    "github-issues",
    "gitlab-issues",
    "forgejo-issues",
    "confluence",
];

/// The kinds the **Identity** activity opens (`docs/tools/idm.md` §5.1):
/// Keycloak first; Authentik, Zitadel, Okta, Entra ID and LDAP later.
pub const IDM_KINDS: &[&str] = &["keycloak", "ldap", "active-directory"];

/// Whether a kind is opened by the Identity (IDM) activity.
pub fn is_idm_kind(kind: &str) -> bool {
    IDM_KINDS.contains(&kind)
}

/// The kinds the **Analytics** activity opens (`docs/tools/analytics.md`
/// §5.1): Metabase first, Tableau Server next, Grafana last. Grafana is also
/// the kind Logs reads its Grafana source through (`docs/tools/logs.md` §21).
pub const ANALYTICS_KINDS: &[&str] = &[
    "metabase", "tableau", "sasviya", "superset", "powerbi", "grafana",
];

/// The kinds the **Email** activity opens (`docs/tools/email.md` §5):
/// the local SMTP catchers. Mailpit first; MailCatcher, MailHog, smtp4dev
/// and Inbucket join with their providers (FEAT-0151, FEAT-0152).
pub const EMAIL_KINDS: &[&str] = &["mailpit", "mailcatcher", "mailhog", "smtp4dev", "inbucket"];

/// The kinds the **ETL** activity opens (`docs/tools/etl.md` §4.9): a Hop
/// Server. The activity's projects are folders, not connections.
pub const ETL_KINDS: &[&str] = &["hop-server"];

/// Whether a kind is opened by the ETL activity.
pub fn is_etl_kind(kind: &str) -> bool {
    ETL_KINDS.contains(&kind)
}

/// Whether a kind is opened by the Email activity.
pub fn is_email_kind(kind: &str) -> bool {
    EMAIL_KINDS.contains(&kind)
}

/// Whether a kind is opened by the Analytics (BI) activity.
pub fn is_analytics_kind(kind: &str) -> bool {
    ANALYTICS_KINDS.contains(&kind)
}

/// Whether a kind is opened by the Tracker activity.
pub fn is_tracker_kind(kind: &str) -> bool {
    TRACKER_KINDS.contains(&kind)
}

/// Whether a kind is opened by the Automation activity.
pub fn is_automation_kind(kind: &str) -> bool {
    AUTOMATION_KINDS.contains(&kind)
}

/// Whether a kind is opened by the Queue activity.
pub fn is_queue_kind(kind: &str) -> bool {
    QUEUE_KINDS.contains(&kind)
}

/// Whether a kind belongs to the Container activity.
pub fn is_container_kind(kind: &str) -> bool {
    CONTAINER_KINDS.contains(&kind)
}

/// Whether a kind is a Kubernetes cluster rather than a container
/// engine. The two take different forms and different panes, and the
/// difference is asked for often enough to belong here.
pub fn is_cluster_kind(kind: &str) -> bool {
    kind == "k8s"
}

/// Display label for a connection kind id ("db" → "DB", "mongodb" → "MongoDB").
/// Unknown kinds are returned unchanged so custom ids still show.
pub fn kind_label(kind: &str) -> &str {
    known_kind_label(kind).unwrap_or(kind)
}

/// The label a known kind has of its own, `None` for an id it does not
/// know. Kept apart from `kind_label` so a test can tell a kind whose label
/// is spelt like its id (smtp4dev) from one that has no label at all.
fn known_kind_label(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "db" => "DB",
        "ssh" => "SSH",
        "s3" => "S3",
        "api" => "API",
        "docker" => "Docker",
        "podman" => "Podman",
        "k8s" => "Kubernetes",
        "wincontainer" => "Windows Container",
        "redis" => "Redis",
        "valkey" => "Valkey",
        "mongodb" => "MongoDB",
        "couchdb" => "CouchDB",
        "qdrant" => "Qdrant",
        "elasticsearch" => "Elasticsearch",
        "dynamodb" => "DynamoDB",
        "cassandra" => "Cassandra",
        "webdav" => "WebDAV",
        "nexus" => "Nexus",
        "rabbitmq" => "RabbitMQ",
        "kafka" => "Kafka",
        "redis-streams" => "Redis Streams",
        "nats" => "NATS",
        "mqtt" => "MQTT",
        "jenkins" => "Jenkins",
        "teamcity" => "TeamCity",
        "github-actions" => "GitHub Actions",
        "gitlab-ci" => "GitLab CI",
        "forgejo-actions" => "Forgejo Actions",
        "awx" => "AWX",
        "puppet" => "Puppet",
        "jira" => "Jira",
        "redmine" => "Redmine",
        "github-issues" => "GitHub Issues",
        "gitlab-issues" => "GitLab Issues",
        "forgejo-issues" => "Forgejo Issues",
        "confluence" => "Confluence",
        "keycloak" => "Keycloak",
        "ldap" => "LDAP",
        "active-directory" => "Active Directory",
        "metabase" => "Metabase",
        "tableau" => "Tableau",
        "sasviya" => "SAS Viya",
        "superset" => "Superset",
        "powerbi" => "Power BI",
        "grafana" => "Grafana",
        "mailpit" => "Mailpit",
        "mailcatcher" => "MailCatcher",
        "mailhog" => "MailHog",
        "smtp4dev" => "smtp4dev",
        "inbucket" => "Inbucket",
        "hop-server" => "Hop Server",
        _ => return None,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ConnectionProfile {
    pub schema: u32,
    pub id: String,
    pub name: String,
    /// db | ssh | s3 | api | docker | k8s | redis | mongodb | couchdb | elasticsearch | dynamodb | cassandra
    pub kind: String,
    pub folder: String,
    pub tags: Vec<String>,
    pub colour: Option<String>,
    pub environment: Option<String>,
    pub read_only: bool,
    /// Pinned to Home, so the connections someone actually uses are one
    /// click away. Home used to list every profile, which is not a pin.
    #[serde(default)]
    pub pinned: bool,
    /// Where this profile sits in the lists. Written by dragging a row;
    /// profiles that have never been dragged share 0 and fall back to
    /// sorting by name, which is what every list did before.
    #[serde(default)]
    pub order: i32,
    /// Kind-specific fields (`[db]`, `[ssh]`, …) plus optional `[tunnel]`.
    #[serde(flatten)]
    pub fields: toml::Table,
}

impl Default for ConnectionProfile {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            id: crate::new_id(),
            name: String::new(),
            kind: String::new(),
            folder: String::new(),
            tags: Vec::new(),
            colour: None,
            environment: None,
            read_only: false,
            order: 0,
            pinned: false,
            fields: toml::Table::new(),
        }
    }
}

/// Whether a profile belongs to the view being reordered. No kinds means
/// the whole list, as Settings → Connections shows it.
fn in_view(kinds: &[&str], kind: &str) -> bool {
    kinds.is_empty() || kinds.contains(&kind)
}

#[derive(Debug, Default, Clone)]
pub struct Connections {
    dir: PathBuf,
    profiles: Vec<ConnectionProfile>,
}

impl Connections {
    pub fn load(dir: &Path) -> Self {
        let mut profiles = Vec::new();
        if let Ok(kinds) = std::fs::read_dir(dir) {
            for kind in kinds.flatten().filter(|e| e.path().is_dir()) {
                if let Ok(files) = std::fs::read_dir(kind.path()) {
                    for f in files.flatten() {
                        let p = f.path();
                        if p.extension().is_some_and(|e| e == "toml") {
                            match storage::read_toml_versioned::<ConnectionProfile>(&p, SCHEMA) {
                                Ok(c) => profiles.push(c),
                                Err(e) => {
                                    tracing::warn!("skipping connection {}: {e}", p.display())
                                }
                            }
                        }
                    }
                }
            }
        }
        profiles.sort_by_key(|a| (a.order, a.name.to_lowercase()));
        Self {
            dir: dir.to_path_buf(),
            profiles,
        }
    }

    pub fn all(&self) -> &[ConnectionProfile] {
        &self.profiles
    }

    pub fn by_id(&self, id: &str) -> Option<&ConnectionProfile> {
        self.profiles.iter().find(|c| c.id == id)
    }

    pub fn of_kind<'a>(
        &'a self,
        kind: &'a str,
    ) -> impl Iterator<Item = &'a ConnectionProfile> + 'a {
        self.profiles.iter().filter(move |c| c.kind == kind)
    }

    /// Every profile the object browser opens, in order.
    pub fn of_object_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_object_kind(&c.kind))
    }

    /// Every profile the Redis tool opens, in order. A helper rather
    /// than two `of_kind` calls at each site, so adding a third
    /// Redis-compatible server later is one list and not a hunt.
    pub fn of_redis_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_redis_kind(&c.kind))
    }

    /// Every server the Automation activity opens, in order.
    pub fn of_automation_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_automation_kind(&c.kind))
    }

    /// Every tracker the Tracker activity opens, in order.
    pub fn of_tracker_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_tracker_kind(&c.kind))
    }

    /// Every identity server the Identity activity opens, in order.
    pub fn of_idm_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_idm_kind(&c.kind))
    }

    /// Every BI server the Analytics activity opens, in order.
    pub fn of_analytics_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_analytics_kind(&c.kind))
    }

    /// Every mail catcher the Email activity opens, in order.
    pub fn of_email_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_email_kind(&c.kind))
    }

    /// Every Hop Server the ETL activity opens, in order.
    pub fn of_etl_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_etl_kind(&c.kind))
    }

    /// Every broker the Queue activity opens, in order.
    pub fn of_queue_kinds(&self) -> impl Iterator<Item = &ConnectionProfile> + '_ {
        self.profiles.iter().filter(|c| is_queue_kind(&c.kind))
    }

    fn file_for(&self, c: &ConnectionProfile) -> PathBuf {
        self.dir
            .join(&c.kind)
            .join(format!("{}.toml", storage::slug(&c.name)))
    }

    /// Insert or replace by id and write the file. A renamed profile's old file
    /// is removed.
    pub fn upsert(&mut self, mut c: ConnectionProfile) -> storage::Result<()> {
        c.schema = SCHEMA;
        if let Some(old) = self.profiles.iter().find(|p| p.id == c.id) {
            let old_file = self.file_for(old);
            if old_file != self.file_for(&c) && old_file.exists() {
                let _ = std::fs::remove_file(old_file);
            }
        }
        storage::write_toml(&self.file_for(&c), &c)?;
        self.profiles.retain(|p| p.id != c.id);
        self.profiles.push(c);
        self.profiles
            .sort_by_key(|a| (a.order, a.name.to_lowercase()));
        Ok(())
    }

    /// Move a profile within the list a tool shows — the kinds it displays,
    /// or every kind when `kinds` is empty — from row `from` to boundary
    /// `to`, and write the files whose order changed.
    ///
    /// Only the profiles in that view are renumbered, over the positions
    /// they already occupy, so reordering the SSH hosts never disturbs
    /// where the Redis connections sit. `kinds` must be in the same order
    /// the list was built in, which is store order.
    pub fn reorder(&mut self, kinds: &[&str], from: usize, to: usize) -> storage::Result<()> {
        let mut ids: Vec<String> = self
            .profiles
            .iter()
            .filter(|c| in_view(kinds, &c.kind))
            .map(|c| c.id.clone())
            .collect();
        if from >= ids.len() || to > ids.len() || to == from || to == from + 1 {
            return Ok(());
        }
        let id = ids.remove(from);
        let at = if to > from { to - 1 } else { to };
        ids.insert(at, id);
        // The order values this view already uses, handed out in the new
        // sequence. Ties on 0 (nothing dragged yet) become 0, 1, 2, …
        let mut slots: Vec<i32> = self
            .profiles
            .iter()
            .filter(|c| in_view(kinds, &c.kind))
            .map(|c| c.order)
            .collect();
        if slots.windows(2).any(|w| w[0] == w[1]) {
            slots = (0..slots.len() as i32).collect();
        }
        let mut changed: Vec<ConnectionProfile> = Vec::new();
        for (slot, id) in slots.into_iter().zip(ids) {
            if let Some(c) = self.profiles.iter_mut().find(|c| c.id == id)
                && c.order != slot
            {
                c.order = slot;
                changed.push(c.clone());
            }
        }
        for c in &changed {
            storage::write_toml(&self.file_for(c), c)?;
        }
        self.profiles
            .sort_by_key(|a| (a.order, a.name.to_lowercase()));
        Ok(())
    }

    /// Pin or unpin a profile and write it back.
    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> storage::Result<()> {
        let Some(c) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Ok(());
        };
        if c.pinned == pinned {
            return Ok(());
        }
        c.pinned = pinned;
        let c = c.clone();
        storage::write_toml(&self.file_for(&c), &c)
    }

    /// The pinned profiles, in list order.
    pub fn pinned(&self) -> impl Iterator<Item = &ConnectionProfile> {
        self.profiles.iter().filter(|c| c.pinned)
    }

    pub fn remove(&mut self, id: &str) -> storage::Result<()> {
        if let Some(c) = self.profiles.iter().find(|p| p.id == id) {
            let f = self.file_for(c);
            if f.exists() {
                std::fs::remove_file(&f).map_err(|e| storage::StorageError::Io {
                    path: f.display().to_string(),
                    source: e,
                })?;
            }
        }
        self.profiles.retain(|p| p.id != id);
        Ok(())
    }

    /// Remove From List (FEAT-0094): delete the profile and the vault
    /// secrets it referenced. A secret another profile still references
    /// stays. A profile holding secrets is not removed while the vault is
    /// locked, so a credential is never left behind with nothing pointing
    /// at it.
    pub fn remove_with_secrets(
        &mut self,
        id: &str,
        secrets: &dyn crate::secrets::SecretStore,
    ) -> Result<(), RemoveError> {
        let Some(profile) = self.by_id(id) else {
            return Ok(());
        };
        let still_used: std::collections::HashSet<String> = self
            .profiles
            .iter()
            .filter(|p| p.id != id)
            .flat_map(|p| p.secret_refs())
            .map(|r| r.0)
            .collect();
        let doomed: Vec<crate::secrets::SecretRef> = profile
            .secret_refs()
            .into_iter()
            .filter(|r| !still_used.contains(&r.0))
            .collect();
        if !doomed.is_empty() && secrets.is_locked() {
            return Err(RemoveError::VaultLocked);
        }
        self.remove(id).map_err(RemoveError::Storage)?;
        for r in &doomed {
            match secrets.delete(r) {
                Ok(()) | Err(crate::secrets::SecretError::NotFound(_)) => {}
                Err(e) => return Err(RemoveError::Vault(e)),
            }
        }
        Ok(())
    }

    /// Remove a profile so that the delete can still be undone
    /// (FEAT-0262): its file goes now, its secrets stay in the vault
    /// until [`Connections::purge_removed`], and [`Connections::restore`]
    /// puts it back where it was. Refused while the vault is locked and
    /// the profile holds secrets, as [`Connections::remove_with_secrets`]
    /// is, so the purge that follows can be made.
    pub fn remove_held(
        &mut self,
        id: &str,
        secrets: &dyn crate::secrets::SecretStore,
    ) -> Result<Option<HeldRemoval>, RemoveError> {
        let Some(index) = self.profiles.iter().position(|p| p.id == id) else {
            return Ok(None);
        };
        let profile = self.profiles[index].clone();
        if !profile.secret_refs().is_empty() && secrets.is_locked() {
            return Err(RemoveError::VaultLocked);
        }
        self.remove(id).map_err(RemoveError::Storage)?;
        Ok(Some(HeldRemoval { profile, index }))
    }

    /// Undo [`Connections::remove_held`]: the profile is written again
    /// and takes its old row.
    pub fn restore(&mut self, held: HeldRemoval) -> storage::Result<()> {
        if self.by_id(&held.profile.id).is_some() {
            return Ok(());
        }
        storage::write_toml(&self.file_for(&held.profile), &held.profile)?;
        let at = held.index.min(self.profiles.len());
        self.profiles.insert(at, held.profile);
        Ok(())
    }

    /// The delete stays: take the removed profile's secrets out of the
    /// vault, but for those a profile still in the list refers to.
    pub fn purge_removed(
        &self,
        held: &HeldRemoval,
        secrets: &dyn crate::secrets::SecretStore,
    ) -> Result<(), crate::secrets::SecretError> {
        let still_used: std::collections::HashSet<String> = self
            .profiles
            .iter()
            .flat_map(|p| p.secret_refs())
            .map(|r| r.0)
            .collect();
        for r in held.profile.secret_refs() {
            if still_used.contains(&r.0) {
                continue;
            }
            match secrets.delete(&r) {
                Ok(()) | Err(crate::secrets::SecretError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// A profile [`Connections::remove_held`] took out of the list, and the
/// row it had.
#[derive(Debug, Clone)]
pub struct HeldRemoval {
    pub profile: ConnectionProfile,
    index: usize,
}

/// Why [`Connections::remove_with_secrets`] did not finish.
#[derive(Debug, thiserror::Error)]
pub enum RemoveError {
    #[error("the vault is locked")]
    VaultLocked,
    #[error(transparent)]
    Storage(storage::StorageError),
    #[error(transparent)]
    Vault(crate::secrets::SecretError),
}

/// Every `secret:<ulid>` string anywhere under `v`, nested tables and
/// arrays included.
fn collect_secret_refs(v: &toml::Value, out: &mut Vec<crate::secrets::SecretRef>) {
    match v {
        toml::Value::String(s) => {
            if let Some(r) = crate::secrets::SecretRef::parse(s) {
                out.push(r);
            }
        }
        toml::Value::Table(t) => t.values().for_each(|v| collect_secret_refs(v, out)),
        toml::Value::Array(a) => a.iter().for_each(|v| collect_secret_refs(v, out)),
        _ => {}
    }
}

impl ConnectionProfile {
    /// The vault secrets this profile's fields point at.
    pub fn secret_refs(&self) -> Vec<crate::secrets::SecretRef> {
        let mut out = Vec::new();
        self.fields
            .values()
            .for_each(|v| collect_secret_refs(v, &mut out));
        out
    }
}

/// A host written so that two names for this machine compare equal.
fn db_host_key(host: &str) -> String {
    let h = host.trim().to_lowercase();
    match h.as_str() {
        "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0" => "localhost".to_string(),
        _ => h,
    }
}

/// The ids of the saved `db` connections that are the database described,
/// in the order they are saved ("Open in Database" in Analytics and ETL).
/// A profile matches when its engine is one of `engines` (the Database
/// tool's own names), its host is the same machine (without case, the
/// machine's own names equal), its port equals `port` when both are known,
/// and its database name equals `database` when both are known. Identity
/// only: no credential is read or compared.
pub fn matching_db(
    engines: &[&str],
    host: &str,
    port: &str,
    database: &str,
    profiles: &[ConnectionProfile],
) -> Vec<String> {
    if engines.is_empty() || host.trim().is_empty() {
        return Vec::new();
    }
    let text = |t: &toml::Table, key: &str| {
        t.get(key)
            .and_then(toml::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    profiles
        .iter()
        .filter(|p| p.kind == "db")
        .filter(|p| {
            let Some(t) = p.fields.get("db").and_then(toml::Value::as_table) else {
                return false;
            };
            if !engines.contains(&text(t, "engine").as_str()) {
                return false;
            }
            if db_host_key(&text(t, "host")) != db_host_key(host) {
                return false;
            }
            let saved_port = t
                .get("port")
                .and_then(toml::Value::as_integer)
                .map(|p| p.to_string());
            if let Some(saved_port) = saved_port
                && !port.trim().is_empty()
                && saved_port != port.trim()
            {
                return false;
            }
            let name = text(t, "database");
            name.is_empty() || database.is_empty() || name.eq_ignore_ascii_case(database)
        })
        .map(|p| p.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kind a tool claims has to be offered when adding a
    /// connection, or the tool opens something nobody can create.
    #[test]
    fn every_claimed_kind_is_one_a_user_can_add() {
        for k in REDIS_KINDS
            .iter()
            .chain(CONTAINER_KINDS)
            .chain(QUEUE_KINDS)
            .chain(AUTOMATION_KINDS)
            .chain(TRACKER_KINDS)
            .chain(IDM_KINDS)
            .chain(ANALYTICS_KINDS)
            .chain(EMAIL_KINDS)
            .chain(ETL_KINDS)
        {
            assert!(KINDS.contains(k), "{k} is claimed but not offered");
            // A label of its own, even where it is spelt like the id
            // (smtp4dev writes its name in lower case).
            assert!(known_kind_label(k).is_some(), "{k} has no label of its own");
        }
        assert_eq!(kind_label("smtp4dev"), "smtp4dev");
        assert_eq!(kind_label("my-own-kind"), "my-own-kind");
        assert!(
            is_redis_kind("valkey"),
            "Valkey is opened by the Redis tool"
        );
        assert!(is_redis_kind("redis"));
        assert!(!is_redis_kind("mongodb"));
        // A Redis server used for streams is the Queue activity's, and
        // a plain Redis profile stays the Redis activity's.
        assert!(is_queue_kind("redis-streams"));
        assert!(!is_queue_kind("redis"));
        assert!(!is_redis_kind("redis-streams"));
    }

    fn vault(dir: &std::path::Path) -> crate::secrets::VaultStore {
        use crate::secrets::{KdfParams, VaultStore};
        let v = VaultStore::new(&dir.join("vault.bin"), KdfParams::FAST);
        v.initialize(&secrecy::SecretString::from("pw".to_string()))
            .unwrap();
        v
    }

    fn with_secret(name: &str, r: &crate::secrets::SecretRef) -> ConnectionProfile {
        let mut ssh = toml::Table::new();
        ssh.insert("password".into(), toml::Value::String(r.to_string_ref()));
        let mut fields = toml::Table::new();
        fields.insert("ssh".into(), toml::Value::Table(ssh));
        ConnectionProfile {
            name: name.into(),
            kind: "ssh".into(),
            fields,
            ..Default::default()
        }
    }

    /// Remove From List takes the profile's credential out of the vault,
    /// and nothing of the value is left anywhere in the data folder.
    #[test]
    fn removing_a_profile_deletes_its_secret_and_leaves_no_trace() {
        use crate::secrets::SecretStore;
        let tmp = tempfile::tempdir().unwrap();
        let v = vault(tmp.path());
        let r = v
            .create(
                "web",
                &secrecy::SecretString::from("hunter2-xyz".to_string()),
            )
            .unwrap();
        let mut conns = Connections::load(&tmp.path().join("connections"));
        let c = with_secret("web", &r);
        conns.upsert(c.clone()).unwrap();
        assert_eq!(c.secret_refs(), vec![r.clone()]);

        conns.remove_with_secrets(&c.id, &v).unwrap();
        assert!(conns.by_id(&c.id).is_none());
        assert!(matches!(
            v.get(&r),
            Err(crate::secrets::SecretError::NotFound(_))
        ));
        v.lock();
        for entry in walk(tmp.path()) {
            let bytes = std::fs::read(&entry).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("hunter2-xyz"), "{}", entry.display());
            assert!(
                !text.contains(&r.0),
                "{} still names the secret",
                entry.display()
            );
        }
    }

    /// A secret two profiles share stays until the last one goes, and a
    /// locked vault refuses rather than orphaning the credential.
    #[test]
    fn a_shared_secret_stays_and_a_locked_vault_refuses() {
        use crate::secrets::SecretStore;
        let tmp = tempfile::tempdir().unwrap();
        let v = vault(tmp.path());
        let r = v
            .create("shared", &secrecy::SecretString::from("pw".to_string()))
            .unwrap();
        let mut conns = Connections::load(&tmp.path().join("connections"));
        let a = with_secret("a", &r);
        let b = with_secret("b", &r);
        conns.upsert(a.clone()).unwrap();
        conns.upsert(b.clone()).unwrap();

        conns.remove_with_secrets(&a.id, &v).unwrap();
        assert!(v.get(&r).is_ok(), "b still uses it");

        v.lock();
        assert!(matches!(
            conns.remove_with_secrets(&b.id, &v),
            Err(RemoveError::VaultLocked)
        ));
        assert!(conns.by_id(&b.id).is_some(), "nothing changed");
    }

    /// FEAT-0262: a removed profile can be put back, in its row, with
    /// the secret it never lost; one that stays removed takes its
    /// secret out of the vault, and nothing of it is left on disk.
    #[test]
    fn an_undone_removal_is_back_in_its_row_and_a_kept_one_takes_its_secret() {
        use crate::secrets::SecretStore;
        let tmp = tempfile::tempdir().unwrap();
        let v = vault(tmp.path());
        let r = v
            .create(
                "web",
                &secrecy::SecretString::from("hunter2-held".to_string()),
            )
            .unwrap();
        let dir = tmp.path().join("connections");
        let mut conns = Connections::load(&dir);
        for name in ["alpha", "bravo", "charlie"] {
            let c = if name == "bravo" {
                with_secret(name, &r)
            } else {
                ConnectionProfile {
                    name: name.into(),
                    kind: "ssh".into(),
                    ..Default::default()
                }
            };
            conns.upsert(c).unwrap();
        }
        let names =
            |c: &Connections| -> Vec<String> { c.all().iter().map(|p| p.name.clone()).collect() };
        let before = names(&conns);
        let id = conns.all()[1].id.clone();

        // Removed, and held: out of the list and off the disk, the
        // secret still in the vault.
        let held = conns.remove_held(&id, &v).unwrap().expect("it was there");
        assert_eq!(names(&conns), ["alpha", "charlie"]);
        assert_eq!(names(&Connections::load(&dir)), ["alpha", "charlie"]);
        assert!(v.get(&r).is_ok(), "the secret waits for the undo");

        // Undo: the same row, the same file, the same secret.
        conns.restore(held).unwrap();
        assert_eq!(names(&conns), before);
        assert_eq!(names(&Connections::load(&dir)), before);
        assert_eq!(conns.by_id(&id).unwrap().secret_refs(), vec![r.clone()]);
        assert!(v.get(&r).is_ok());

        // Removed again, and this time it stays so.
        let held = conns.remove_held(&id, &v).unwrap().expect("it was there");
        conns.purge_removed(&held, &v).unwrap();
        assert!(matches!(
            v.get(&r),
            Err(crate::secrets::SecretError::NotFound(_))
        ));
        v.lock();
        for entry in walk(tmp.path()) {
            let bytes = std::fs::read(&entry).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("hunter2-held"), "{}", entry.display());
            assert!(
                !text.contains(&r.0),
                "{} still names the secret",
                entry.display()
            );
        }
    }

    /// A held removal is refused under a locked vault, as the plain one
    /// is; a secret another profile uses outlives the purge; and a
    /// vault that locks before the purge says so, for the caller to put
    /// the profile back.
    #[test]
    fn a_held_removal_never_orphans_a_secret() {
        use crate::secrets::SecretStore;
        let tmp = tempfile::tempdir().unwrap();
        let v = vault(tmp.path());
        let r = v
            .create("shared", &secrecy::SecretString::from("pw".to_string()))
            .unwrap();
        let mut conns = Connections::load(&tmp.path().join("connections"));
        let a = with_secret("a", &r);
        let b = with_secret("b", &r);
        conns.upsert(a.clone()).unwrap();
        conns.upsert(b.clone()).unwrap();

        let held = conns.remove_held(&a.id, &v).unwrap().unwrap();
        conns.purge_removed(&held, &v).unwrap();
        assert!(v.get(&r).is_ok(), "b still uses it");

        let held = conns.remove_held(&b.id, &v).unwrap().unwrap();
        v.lock();
        assert!(matches!(
            conns.purge_removed(&held, &v),
            Err(crate::secrets::SecretError::Locked)
        ));
        conns.restore(held).unwrap();
        assert!(conns.by_id(&b.id).is_some(), "put back, secret and all");
        assert!(matches!(
            conns.remove_held(&b.id, &v),
            Err(RemoveError::VaultLocked)
        ));
        assert!(conns.by_id(&b.id).is_some(), "nothing changed");
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn profiles_persist_one_file_per_kind_and_survive_rename() {
        let tmp = tempfile::tempdir().unwrap();
        let mut conns = Connections::load(tmp.path());
        let mut fields = toml::Table::new();
        let mut db = toml::Table::new();
        db.insert("engine".into(), toml::Value::String("postgres".into()));
        db.insert("host".into(), toml::Value::String("{{db_host}}".into()));
        fields.insert("db".into(), toml::Value::Table(db));
        let c = ConnectionProfile {
            name: "orders — staging".into(),
            kind: "db".into(),
            fields,
            ..Default::default()
        };
        let id = c.id.clone();
        conns.upsert(c).unwrap();
        assert!(tmp.path().join("db").join("orders-staging.toml").exists());

        let mut c2 = conns.by_id(&id).unwrap().clone();
        c2.name = "orders — prod".into();
        conns.upsert(c2).unwrap();
        assert!(!tmp.path().join("db").join("orders-staging.toml").exists());
        assert!(tmp.path().join("db").join("orders-prod.toml").exists());

        let reloaded = Connections::load(tmp.path());
        let back = reloaded.by_id(&id).unwrap();
        assert_eq!(back.fields["db"]["engine"].as_str(), Some("postgres"));
        assert_eq!(reloaded.of_kind("db").count(), 1);
    }

    fn named(name: &str, kind: &str) -> ConnectionProfile {
        ConnectionProfile {
            name: name.into(),
            kind: kind.into(),
            ..Default::default()
        }
    }

    fn names(c: &Connections, kinds: &[&str]) -> Vec<String> {
        c.all()
            .iter()
            .filter(|p| in_view(kinds, &p.kind))
            .map(|p| p.name.clone())
            .collect()
    }

    #[test]
    fn reordering_one_kind_leaves_the_others_where_they_were() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Connections::load(tmp.path());
        for (n, k) in [
            ("alpha", "ssh"),
            ("bravo", "ssh"),
            ("charlie", "ssh"),
            ("delta", "redis"),
            ("echo", "redis"),
        ] {
            c.upsert(named(n, k)).unwrap();
        }
        let redis_before = names(&c, &["redis"]);
        // charlie to the top of the SSH list.
        c.reorder(&["ssh"], 2, 0).unwrap();
        assert_eq!(names(&c, &["ssh"]), ["charlie", "alpha", "bravo"]);
        assert_eq!(names(&c, &["redis"]), redis_before, "redis was disturbed");

        // The order survives a reload, which is the point of writing it.
        let again = Connections::load(tmp.path());
        assert_eq!(names(&again, &["ssh"]), ["charlie", "alpha", "bravo"]);
    }

    #[test]
    fn a_view_of_several_kinds_reorders_across_them() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Connections::load(tmp.path());
        for (n, k) in [("m1", "mongodb"), ("c1", "couchdb"), ("m2", "mongodb")] {
            c.upsert(named(n, k)).unwrap();
        }
        let kinds = ["mongodb", "couchdb"];
        assert_eq!(names(&c, &kinds), ["c1", "m1", "m2"]);
        c.reorder(&kinds, 2, 0).unwrap();
        assert_eq!(names(&c, &kinds), ["m2", "c1", "m1"]);
    }

    #[test]
    fn an_untouched_store_still_sorts_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Connections::load(tmp.path());
        for n in ["zulu", "alpha", "mike"] {
            c.upsert(named(n, "ssh")).unwrap();
        }
        assert_eq!(names(&c, &["ssh"]), ["alpha", "mike", "zulu"]);
    }
}
