//! The keys a server holds and their types, for Compare Environments
//! (docs/04, FEAT-0233). Never a value: `SCAN` and `TYPE` only.

use std::collections::BTreeMap;

use hs_core::Services;
use hs_core::compare::{Comparer, Item, Read, Reading};
use hs_core::connections::{ConnectionProfile, is_redis_kind};

use crate::client::{KeyType, Session};
use crate::profile::RedisFields;

/// The most keys read of one server, and how many one step asks for.
const CAP: usize = 20_000;
const STEP: usize = 1_000;

pub struct Keys;

impl Comparer for Keys {
    fn id(&self) -> &str {
        "redis"
    }

    fn handles(&self, kind: &str) -> bool {
        is_redis_kind(kind)
    }

    fn read(&self, s: &Services, c: &ConnectionProfile) -> Result<Read, String> {
        let envs = s.environments.read().clone();
        let env = c.environment.clone();
        let cfg = RedisFields::from_table(&c.fields)
            .resolve(true, s.secrets.as_ref(), &|v: &str| {
                envs.substitute(v, env.as_deref(), &[])
            })
            .map_err(|e| e.to_string())?;
        Ok(Box::pin(async move {
            let mut session = Session::connect(&cfg).await.map_err(|e| e.to_string())?;
            let (mut found, mut cursor) = (BTreeMap::new(), 0);
            loop {
                let page = session
                    .scan(cursor, "", STEP)
                    .await
                    .map_err(|e| e.to_string())?;
                let types = session.types(&page.keys).await.map_err(|e| e.to_string())?;
                // One that went away since the scan is not there.
                found.extend(
                    page.keys
                        .into_iter()
                        .zip(types)
                        .filter(|(_, t)| *t != KeyType::None),
                );
                cursor = page.cursor;
                if cursor == 0 || found.len() >= CAP {
                    break;
                }
            }
            Ok(Reading {
                items: found
                    .into_iter()
                    .map(|(name, t)| Item {
                        name,
                        facts: vec![("redis-col-type", t.badge().to_string())],
                    })
                    .collect(),
                whole: cursor == 0,
            })
        }))
    }
}
