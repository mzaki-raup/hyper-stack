//! A session opened from a saved profile: the tab's own, and the second one
//! a Job reads or writes with.

use hs_core::Services;

use crate::profile::{NoSqlFields, ProfileError};
use crate::store::{DocStore, Opening, StoreKind};

/// Resolve the profile's secrets and variables now, on the calling thread,
/// and give what connects.
pub fn opening(
    s: &Services,
    fields: &NoSqlFields,
    kind: StoreKind,
    read_only: bool,
    env_id: Option<String>,
) -> Result<Opening, ProfileError> {
    let lookup = {
        let envs = s.environments.read().clone();
        move |v: &str| envs.substitute(v, env_id.as_deref(), &[])
    };
    // The tunnel, when the profile names one, moves the host to a local
    // port before the driver ever sees it.
    let tunnel_id = fields.tunnel_ssh.clone();
    let opening: Opening = match kind {
        StoreKind::Mongo => {
            let cfg = fields.resolve_mongo(read_only, s.secrets.as_ref(), &lookup)?;
            let tunnel = (!tunnel_id.is_empty()).then(|| {
                s.tunnels
                    .ensure_local_forward(&tunnel_id, &cfg.host, cfg.port)
            });
            Box::pin(async move {
                let mut cfg = cfg;
                if let Some(rx) = tunnel {
                    let port = rx
                        .await
                        .map_err(|_| "the SSH tunnel stopped".to_string())?
                        .map_err(|e| format!("SSH tunnel: {e}"))?;
                    cfg.host = "127.0.0.1".into();
                    cfg.port = port;
                }
                crate::mongo::MongoStore::connect(&cfg)
                    .await
                    .map(|s| Box::new(s) as Box<dyn DocStore>)
                    .map_err(|e| e.to_string())
            })
        }
        StoreKind::Couch => {
            let cfg = fields.resolve_couch(read_only, s.secrets.as_ref(), &lookup)?;
            Box::pin(async move {
                crate::couch::CouchStore::connect(&cfg)
                    .await
                    .map(|s| Box::new(s) as Box<dyn DocStore>)
                    .map_err(|e| e.to_string())
            })
        }
        StoreKind::Qdrant => {
            let cfg = fields.resolve_qdrant(read_only, s.secrets.as_ref(), &lookup)?;
            Box::pin(async move {
                crate::qdrant::QdrantStore::connect(&cfg)
                    .await
                    .map(|s| Box::new(s) as Box<dyn DocStore>)
                    .map_err(|e| e.to_string())
            })
        }
        // No SSH tunnel for this store (nosql.md, Cassandra): the
        // driver reaches every node it discovers. The session, and
        // its TLS configuration with the CA file, are built inside
        // the future, on the runtime.
        StoreKind::Cassandra => {
            let cfg = fields.resolve_cassandra(read_only, s.secrets.as_ref(), &lookup)?;
            Box::pin(async move {
                crate::cassandra::CassandraStore::connect(&cfg)
                    .await
                    .map(|s| Box::new(s) as Box<dyn DocStore>)
                    .map_err(|e| e.to_string())
            })
        }
        StoreKind::Dynamo => {
            let cfg = fields.resolve_dynamo(read_only, s.secrets.as_ref(), &lookup)?;
            Box::pin(async move {
                crate::dynamo::DynamoStore::connect(&cfg)
                    .await
                    .map(|s| Box::new(s) as Box<dyn DocStore>)
                    .map_err(|e| e.to_string())
            })
        }
    };
    Ok(opening)
}

/// Why a profile cannot be opened, in words.
pub fn words(s: &Services, e: ProfileError) -> String {
    match e {
        ProfileError::VaultLocked => s.t("nosql-vault-locked"),
        ProfileError::MissingVariables(v) => s
            .i18n
            .t_args("nosql-missing-vars", &[("names", &v.join(", "))]),
        ProfileError::Secret(e) | ProfileError::Invalid(e) => e,
        ProfileError::UnknownKind(k) => s.i18n.t_args("nosql-unknown-kind", &[("kind", &k)]),
    }
}
