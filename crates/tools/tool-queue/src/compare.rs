//! A broker's queues, topics and streams and how they are set up, for
//! Compare Environments (docs/04, FEAT-0233). No message is read.

use hs_core::Services;
use hs_core::compare::{Comparer, Item, Read, Reading};
use hs_core::connections::{ConnectionProfile, is_queue_kind};

use crate::driver::Listing;
use crate::profile::QueueFields;

pub struct Destinations;

impl Comparer for Destinations {
    fn id(&self) -> &str {
        "queue"
    }

    fn handles(&self, kind: &str) -> bool {
        is_queue_kind(kind)
    }

    fn read(&self, s: &Services, c: &ConnectionProfile) -> Result<Read, String> {
        let envs = s.environments.read().clone();
        let env = c.environment.clone();
        let cfg = QueueFields::from_table(&c.kind, &c.fields)
            .resolve(&c.kind, true, s.secrets.as_ref(), &|v: &str| {
                envs.substitute(v, env.as_deref(), &[])
            })
            .map_err(|e| e.to_string())?;
        Ok(Box::pin(async move {
            let mut driver = crate::driver::connect(&cfg).await?;
            Ok(reading(&cfg.kind, driver.destinations().await?))
        }))
    }
}

fn reading(kind: &str, list: Listing) -> Reading {
    Reading {
        // A note says the list stops short, except Kafka's, which is about
        // the offsets.
        whole: list.note.is_none() || kind == "kafka",
        items: list
            .destinations
            .into_iter()
            .map(|d| Item {
                name: match d.scope.as_str() {
                    "" | "/" => d.name,
                    vhost => format!("{vhost}/{}", d.name),
                },
                facts: d.settings,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Destination;

    #[test]
    fn a_list_that_stops_short_is_not_the_whole() {
        let list = |note: Option<&str>| Listing {
            destinations: vec![Destination {
                name: "orders".into(),
                scope: "shop".into(),
                depth: Some(4),
                ..Default::default()
            }],
            note: note.map(str::to_string),
        };
        let r = reading("rabbitmq", list(None));
        assert!(r.whole);
        assert_eq!(r.items[0].name, "shop/orders");
        assert!(
            r.items[0].facts.is_empty(),
            "how full it is is not compared"
        );
        assert!(!reading("nats", list(Some("the first 500"))).whole);
        assert!(reading("kafka", list(Some("offsets"))).whole);
    }
}
