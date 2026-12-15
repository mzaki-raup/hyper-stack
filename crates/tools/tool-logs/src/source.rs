//! Where a log comes from, and the saved sources in the workspace
//! (`<workspace>/logs/<slug>.toml`, docs/tools/logs.md §12).

use std::path::{Path, PathBuf};

use hs_core::storage;
use serde::{Deserialize, Serialize};

use crate::parse::Format;

pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceSpec {
    /// A file on this machine, followed like `tail -F`.
    LocalFile { path: String },
    /// A file on an SSH host (`tail -n <lines> -F <path>` on an exec
    /// channel), through a saved `ssh` connection profile.
    SshFile { conn_id: String, path: String },
    /// Any command's stdout, local or on an SSH host.
    Command {
        #[serde(default)]
        conn_id: Option<String>,
        command: String,
        /// A `secret:<ulid>` written to the command's standard input when
        /// it starts: the sudo password of a container engine reached over
        /// SSH (FEAT-0177). Set by the Containers activity, never typed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin_secret: Option<String>,
    },
    /// One pod's log, streamed from the Kubernetes API through a
    /// saved `k8s` connection profile.
    ///
    /// Not a `Command`: there is no `kubectl` to run - the API server
    /// streams it, which is what keeps the portable promise (§10.3).
    /// `container` is empty for a single-container pod.
    K8sPod {
        conn_id: String,
        namespace: String,
        pod: String,
        #[serde(default)]
        container: String,
    },
    /// One Grafana data source's log lines (Loki, Elasticsearch), read
    /// through the server's query API (docs/tools/logs.md §21). The
    /// connection is the Analytics activity's `grafana` profile, read
    /// through `hs_core::grafana`; tools never depend on each other.
    Grafana {
        conn_id: String,
        /// The data source's uid.
        datasource: String,
        /// Its type as the server names it (`loki`, `elasticsearch`).
        #[serde(default)]
        datasource_type: String,
        /// The LogQL or Lucene query.
        query: String,
        /// Seconds between Follow reads; 0 reads once.
        #[serde(default = "default_follow")]
        follow_secs: u32,
    },
    /// The log files a web server serves (docs/tools/logs.md §22): a
    /// static file server with a directory listing, browsed as a browser
    /// does and read by byte ranges. It has no connection profile.
    Http {
        /// The folder the browse column starts at; ends with `/`.
        url: String,
        /// The file being read, as its path below `url`; empty for none.
        #[serde(default)]
        file: String,
        /// Seconds between Follow reads; 0 reads once.
        #[serde(default = "default_follow")]
        follow_secs: u32,
    },
    /// One Elasticsearch or OpenSearch index pattern's documents, read
    /// through `_search` (docs/tools/elk.md §5). The connection is a saved
    /// `elasticsearch` profile, read through `hs_core::elastic`.
    Elasticsearch {
        conn_id: String,
        /// A name, a pattern or a data stream.
        index: String,
        /// A Lucene query string, or a Query DSL object when it starts
        /// with `{`; empty matches everything.
        #[serde(default)]
        query: String,
        /// The date field the documents are read and sorted by.
        #[serde(default = "default_time_field")]
        time_field: String,
        /// Seconds between Follow reads; 0 reads once.
        #[serde(default = "default_follow")]
        follow_secs: u32,
    },
    /// Text pasted from the clipboard, kept with the tab.
    Text { title: String },
    /// Several sources in one view, merged by timestamp with a source
    /// tag on every record (docs/tools/logs.md §9).
    Merge { parts: Vec<MergePart> },
}

/// One source of a merged view, with the settings it is read with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergePart {
    /// What the record's `source` field says; the saved source's name.
    pub label: String,
    pub spec: SourceSpec,
    #[serde(default)]
    pub format: Format,
    #[serde(default = "default_tail")]
    pub tail_lines: u32,
}

fn default_tail() -> u32 {
    2000
}

fn default_follow() -> u32 {
    5
}

fn default_time_field() -> String {
    crate::elastic::DEFAULT_TIME_FIELD.to_string()
}

impl SourceSpec {
    /// Whether reading the source measures bytes: a file, a command, a
    /// pod, an HTTP server's file and pasted text do; a Grafana or an
    /// Elasticsearch source is handed records, never bytes, so its size
    /// would read "0 B". A merge measures them when one of its parts does.
    pub fn counts_bytes(&self) -> bool {
        match self {
            SourceSpec::Grafana { .. } | SourceSpec::Elasticsearch { .. } => false,
            SourceSpec::Merge { parts } => parts.iter().any(|p| p.spec.counts_bytes()),
            _ => true,
        }
    }

    /// What the tab and the sidebar call it.
    pub fn label(&self) -> String {
        match self {
            SourceSpec::LocalFile { path } => Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone()),
            SourceSpec::SshFile { path, .. } => Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone()),
            SourceSpec::Command { command, .. } => command
                .split_whitespace()
                .take(3)
                .collect::<Vec<_>>()
                .join(" "),
            SourceSpec::K8sPod { pod, .. } => pod.clone(),
            SourceSpec::Grafana { query, .. } => query.chars().take(48).collect(),
            // The server, not the file: a tab moves from file to file.
            SourceSpec::Http { url, .. } => crate::http::host_port(url),
            SourceSpec::Elasticsearch { index, .. } => index.chars().take(48).collect(),
            SourceSpec::Text { title } => title.clone(),
            SourceSpec::Merge { parts } => parts
                .iter()
                .map(|p| p.label.as_str())
                .collect::<Vec<_>>()
                .join(" + "),
        }
    }

    /// The whole location, for tooltips and the header.
    pub fn describe(&self) -> String {
        match self {
            SourceSpec::LocalFile { path } => path.clone(),
            SourceSpec::SshFile { path, .. } => path.clone(),
            SourceSpec::Command { command, .. } => command.clone(),
            SourceSpec::K8sPod {
                namespace,
                pod,
                container,
                ..
            } => {
                if container.is_empty() {
                    format!("{namespace}/{pod}")
                } else {
                    format!("{namespace}/{pod} [{container}]")
                }
            }
            SourceSpec::Grafana {
                datasource,
                datasource_type,
                query,
                ..
            } => {
                if datasource_type.is_empty() {
                    format!("Grafana · {datasource} · {query}")
                } else {
                    format!("Grafana · {datasource_type} · {datasource} · {query}")
                }
            }
            SourceSpec::Http { url, file, .. } => format!("{url}{file}"),
            SourceSpec::Elasticsearch { index, query, .. } => {
                if query.is_empty() {
                    format!("Elasticsearch · {index}")
                } else {
                    format!("Elasticsearch · {index} · {query}")
                }
            }
            SourceSpec::Text { title } => title.clone(),
            SourceSpec::Merge { parts } => parts
                .iter()
                .map(|p| format!("{}: {}", p.label, p.spec.describe()))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    /// The glyph the sidebar and the dashboard draw for this kind of
    /// source, so the two never disagree about what a command looks like.
    pub fn icon(&self) -> &'static str {
        use hs_ui::icons::ph;
        match self {
            SourceSpec::LocalFile { .. } => ph::FILE_TEXT,
            SourceSpec::SshFile { .. } => ph::HARD_DRIVES,
            SourceSpec::Command { .. } => ph::TERMINAL,
            SourceSpec::K8sPod { .. } => ph::SHIPPING_CONTAINER,
            SourceSpec::Grafana { .. } => ph::CHART_LINE,
            SourceSpec::Http { .. } => ph::GLOBE,
            // The glyph the `elasticsearch` connection kind wears.
            SourceSpec::Elasticsearch { .. } => ph::MAGNIFYING_GLASS,
            SourceSpec::Text { .. } => ph::CLIPBOARD_TEXT,
            SourceSpec::Merge { .. } => ph::ROWS,
        }
    }

    pub fn conn_id(&self) -> Option<&str> {
        match self {
            SourceSpec::SshFile { conn_id, .. } => Some(conn_id),
            SourceSpec::Command { conn_id, .. } => conn_id.as_deref(),
            SourceSpec::K8sPod { conn_id, .. } => Some(conn_id),
            SourceSpec::Grafana { conn_id, .. } => Some(conn_id),
            SourceSpec::Elasticsearch { conn_id, .. } => Some(conn_id),
            _ => None,
        }
    }

    /// A stable id for `current_uri`, so opening the same source twice
    /// focuses the tab that has it.
    pub fn uri(&self) -> String {
        match self {
            SourceSpec::LocalFile { path } => format!("logs://file/{path}"),
            SourceSpec::SshFile { conn_id, path } => format!("logs://ssh/{conn_id}{path}"),
            SourceSpec::Command {
                conn_id, command, ..
            } => {
                format!(
                    "logs://cmd/{}/{command}",
                    conn_id.as_deref().unwrap_or("local")
                )
            }
            SourceSpec::K8sPod {
                conn_id,
                namespace,
                pod,
                container,
            } => format!("logs://k8s/{conn_id}/{namespace}/{pod}/{container}"),
            SourceSpec::Grafana {
                conn_id,
                datasource,
                query,
                ..
            } => format!("logs://grafana/{conn_id}/{datasource}/{query}"),
            SourceSpec::Http { url, file, .. } => format!("logs://http/{url}{file}"),
            SourceSpec::Elasticsearch {
                conn_id,
                index,
                query,
                time_field,
                ..
            } => format!("logs://elasticsearch/{conn_id}/{index}/{time_field}/{query}"),
            SourceSpec::Text { title } => format!("logs://text/{title}"),
            SourceSpec::Merge { parts } => format!(
                "logs://merge/{}",
                parts
                    .iter()
                    .map(|p| p.spec.uri())
                    .collect::<Vec<_>>()
                    .join("+")
            ),
        }
    }

    /// What a saved source is recognised by while its tab is open. An
    /// HTTP server's tab moves from file to file and is still that
    /// server's tab, so its file is left out; every other source is its
    /// [`SourceSpec::uri`].
    pub fn saved_uri(&self) -> String {
        match self {
            SourceSpec::Http { url, .. } => format!("logs://http/{url}"),
            other => other.uri(),
        }
    }
}

/// A source kept in the workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSource {
    pub schema: u32,
    pub name: String,
    pub spec: SourceSpec,
    /// Parser override; `Auto` detects.
    pub format: Format,
    /// Lines of history a tail starts with (SSH and command sources).
    pub tail_lines: u32,
    /// Where this sits in the sidebar. The list is the user's to arrange,
    /// so it is dragged rather than sorted by name (owner's request,
    /// 2026-10-23); sources saved before this all read 0 and keep their
    /// alphabetical order until one is moved.
    #[serde(default)]
    pub order: u32,
}

impl Default for SavedSource {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            name: String::new(),
            spec: SourceSpec::Text {
                title: String::new(),
            },
            format: Format::Auto,
            tail_lines: 2000,
            order: 0,
        }
    }
}

impl SavedSource {
    pub fn file_for(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}.toml", storage::slug(&self.name)))
    }

    pub fn load_all(dir: &Path) -> Vec<SavedSource> {
        let mut out = Vec::new();
        if let Ok(files) = std::fs::read_dir(dir) {
            for f in files.flatten() {
                let p = f.path();
                if p.extension().is_some_and(|e| e == "toml") {
                    match storage::read_toml::<SavedSource>(&p) {
                        Ok(s) if s.schema <= SCHEMA => out.push(s),
                        Ok(_) => {
                            tracing::warn!("skipping log source {}: newer schema", p.display())
                        }
                        Err(e) => tracing::warn!("skipping log source {}: {e}", p.display()),
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            a.order
                .cmp(&b.order)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    pub fn save(&self, dir: &Path) -> storage::Result<()> {
        let _ = std::fs::create_dir_all(dir);
        storage::write_toml(&self.file_for(dir), self)
    }

    pub fn delete(&self, dir: &Path) -> std::io::Result<()> {
        let p = self.file_for(dir);
        if p.exists() {
            std::fs::remove_file(p)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_sources_round_trip_through_toml() {
        let dir = tempfile::tempdir().unwrap();
        let s = SavedSource {
            name: "web-01 app.log".into(),
            spec: SourceSpec::SshFile {
                conn_id: "c1".into(),
                path: "/var/log/app/app.log".into(),
            },
            format: Format::Json,
            tail_lines: 500,
            ..Default::default()
        };
        s.save(dir.path()).unwrap();
        let all = SavedSource::load_all(dir.path());
        assert_eq!(all, vec![s.clone()]);
        assert_eq!(s.spec.label(), "app.log");
        assert_eq!(s.spec.uri(), "logs://ssh/c1/var/log/app/app.log");
        s.delete(dir.path()).unwrap();
        assert!(SavedSource::load_all(dir.path()).is_empty());
    }

    /// **The contract with the Containers activity.** It writes this
    /// JSON and hands it over as a MIME body (ADR-004: no crate
    /// dependency either way), so the tag and the field names here are
    /// published, not private. A rename on one side and not the other
    /// shows up as View Logs doing nothing at all.
    #[test]
    fn a_pod_source_is_read_from_the_json_the_container_pane_writes() {
        let body = serde_json::json!({
            "schema": 1,
            "name": "Local k3s · web-cc75c7c74-bsdq4",
            "spec": {
                "kind": "k8s_pod",
                "conn_id": "k3s-1",
                "namespace": "shop",
                "pod": "web-cc75c7c74-bsdq4",
                "container": "",
            },
            "format": "auto",
            "tail_lines": 2000,
            "order": 0,
        });
        let saved: SavedSource = serde_json::from_value(body).expect("the published shape");
        assert_eq!(
            saved.spec,
            SourceSpec::K8sPod {
                conn_id: "k3s-1".into(),
                namespace: "shop".into(),
                pod: "web-cc75c7c74-bsdq4".into(),
                container: String::new(),
            }
        );
        assert_eq!(saved.spec.label(), "web-cc75c7c74-bsdq4");
        assert_eq!(saved.spec.describe(), "shop/web-cc75c7c74-bsdq4");
        assert_eq!(saved.spec.conn_id(), Some("k3s-1"));

        // Two tabs following two containers of one pod are two
        // different sources, or opening the second would focus the
        // first.
        let one = SourceSpec::K8sPod {
            conn_id: "k3s-1".into(),
            namespace: "shop".into(),
            pod: "web".into(),
            container: "app".into(),
        };
        let two = SourceSpec::K8sPod {
            conn_id: "k3s-1".into(),
            namespace: "shop".into(),
            pod: "web".into(),
            container: "sidecar".into(),
        };
        assert_ne!(one.uri(), two.uri());
        assert_eq!(one.describe(), "shop/web [app]");
    }

    /// A Grafana source keeps its server, data source, query and Follow
    /// interval through the workspace file, and its uri tells two queries
    /// on one server apart.
    #[test]
    fn a_grafana_source_round_trips_and_names_its_query() {
        let dir = tempfile::tempdir().unwrap();
        let s = SavedSource {
            name: "Loki errors".into(),
            spec: SourceSpec::Grafana {
                conn_id: "g1".into(),
                datasource: "loki".into(),
                datasource_type: "loki".into(),
                query: "{app=\"orders\"} |= \"error\"".into(),
                follow_secs: 5,
            },
            ..Default::default()
        };
        s.save(dir.path()).unwrap();
        assert_eq!(SavedSource::load_all(dir.path()), vec![s.clone()]);
        assert_eq!(s.spec.conn_id(), Some("g1"));
        assert!(s.spec.describe().contains("loki"));
        let other = SourceSpec::Grafana {
            conn_id: "g1".into(),
            datasource: "loki".into(),
            datasource_type: "loki".into(),
            query: "{app=\"payments\"}".into(),
            follow_secs: 5,
        };
        assert_ne!(s.spec.uri(), other.uri());
        // A source written before Follow existed reads as five seconds.
        let old: SourceSpec = serde_json::from_value(serde_json::json!({
            "kind": "grafana", "conn_id": "g1", "datasource": "loki",
            "datasource_type": "loki", "query": "{}"
        }))
        .expect("the saved shape");
        assert!(matches!(old, SourceSpec::Grafana { follow_secs: 5, .. }));
    }

    /// An HTTP server source keeps its folder, its file and its Follow
    /// interval through the workspace file; it is named by its host and
    /// port, and two servers - or two files of one - are two sources.
    #[test]
    fn an_http_source_round_trips_and_is_named_by_its_server() {
        let dir = tempfile::tempdir().unwrap();
        let s = SavedSource {
            name: "Orders".into(),
            spec: SourceSpec::Http {
                url: "http://10.0.0.5:9000/app/".into(),
                file: "logs/app.log".into(),
                follow_secs: 5,
            },
            tail_lines: 10_000,
            ..Default::default()
        };
        s.save(dir.path()).unwrap();
        assert_eq!(SavedSource::load_all(dir.path()), vec![s.clone()]);
        assert_eq!(s.spec.label(), "10.0.0.5:9000");
        assert_eq!(s.spec.describe(), "http://10.0.0.5:9000/app/logs/app.log");
        assert_eq!(s.spec.conn_id(), None);
        let other_file = SourceSpec::Http {
            url: "http://10.0.0.5:9000/app/".into(),
            file: "logs/gc.log".into(),
            follow_secs: 5,
        };
        let other_server = SourceSpec::Http {
            url: "http://10.0.0.6:8080/app/".into(),
            file: "logs/app.log".into(),
            follow_secs: 5,
        };
        assert_ne!(s.spec.uri(), other_file.uri());
        assert_ne!(s.spec.uri(), other_server.uri());
        // Another file of the same server is still that saved server.
        assert_eq!(s.spec.saved_uri(), other_file.saved_uri());
        assert_ne!(s.spec.saved_uri(), other_server.saved_uri());
        // A server saved with no file picked, and before Follow was set.
        let bare: SourceSpec = serde_json::from_value(serde_json::json!({
            "kind": "http", "url": "http://10.0.0.5:9000/"
        }))
        .expect("the saved shape");
        assert_eq!(
            bare,
            SourceSpec::Http {
                url: "http://10.0.0.5:9000/".into(),
                file: String::new(),
                follow_secs: 5,
            }
        );
    }

    /// An Elasticsearch source keeps its connection, pattern, query, time
    /// field and Follow interval through the workspace file; it is named
    /// by its pattern, and two queries on one pattern are two sources.
    #[test]
    fn an_elasticsearch_source_round_trips_and_is_named_by_its_pattern() {
        let dir = tempfile::tempdir().unwrap();
        let s = SavedSource {
            name: "Payment errors".into(),
            spec: SourceSpec::Elasticsearch {
                conn_id: "es1".into(),
                index: "hs-logs".into(),
                query: "level:ERROR AND app:payments".into(),
                time_field: "@timestamp".into(),
                follow_secs: 10,
            },
            tail_lines: 10_000,
            ..Default::default()
        };
        s.save(dir.path()).unwrap();
        assert_eq!(SavedSource::load_all(dir.path()), vec![s.clone()]);
        // The file says `kind = "elasticsearch"`, as the spec names it.
        let text = std::fs::read_to_string(s.file_for(dir.path())).unwrap();
        assert!(text.contains("kind = \"elasticsearch\""), "{text}");
        assert_eq!(s.spec.label(), "hs-logs");
        assert_eq!(
            s.spec.describe(),
            "Elasticsearch · hs-logs · level:ERROR AND app:payments"
        );
        assert_eq!(s.spec.conn_id(), Some("es1"));
        assert_eq!(s.spec.icon(), hs_ui::icons::ph::MAGNIFYING_GLASS);
        let with = |query: &str, time_field: &str| SourceSpec::Elasticsearch {
            conn_id: "es1".into(),
            index: "hs-logs".into(),
            query: query.into(),
            time_field: time_field.into(),
            follow_secs: 10,
        };
        assert_ne!(s.spec.uri(), with("level:WARN", "@timestamp").uri());
        assert_ne!(
            s.spec.uri(),
            with("level:ERROR AND app:payments", "event.created").uri()
        );
        assert_eq!(s.spec.saved_uri(), s.spec.uri());
        // No query matches everything, and says so in no words.
        assert_eq!(with("", "@timestamp").describe(), "Elasticsearch · hs-logs");
        // A source written with only its connection and pattern reads
        // `@timestamp` and follows every five seconds.
        let bare: SourceSpec = serde_json::from_value(serde_json::json!({
            "kind": "elasticsearch", "conn_id": "es1", "index": "logs-*"
        }))
        .expect("the saved shape");
        assert_eq!(
            bare,
            SourceSpec::Elasticsearch {
                conn_id: "es1".into(),
                index: "logs-*".into(),
                query: String::new(),
                time_field: "@timestamp".into(),
                follow_secs: 5,
            }
        );
    }
}
