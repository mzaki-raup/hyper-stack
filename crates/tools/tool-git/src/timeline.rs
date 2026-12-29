//! The commits of the saved repositories, for the incident timeline
//! (docs/04, FEAT-0235). Only what is on this machine: nothing is fetched.

use hs_core::Services;
use hs_core::search::Jump;
use hs_core::timeline::{Found, Goto, Mark, PLACE_MAX, Place, Source, Weight, Window, at_ms};
use hs_core::tool::OpenRequest;

pub struct Commits;

impl Source for Commits {
    fn id(&self) -> &str {
        "git"
    }

    fn label_key(&self) -> &str {
        "timeline-commits"
    }

    fn places(&self, s: &Services, w: Window) -> Vec<Place> {
        let repos = s.git_repos.read().all().to_vec();
        repos
            .into_iter()
            .map(|r| {
                let handle = s.runtime.handle();
                let (path, name) = (r.path, r.name.clone());
                let read = async move {
                    let root = path.clone();
                    let (from, to) = (w.from.timestamp(), w.to.timestamp());
                    // One more than is kept, to know whether there were more.
                    let list = handle
                        .spawn_blocking(move || {
                            hs_git::commits_between(&root, from, to, PLACE_MAX + 1)
                        })
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())?;
                    let marks = list.into_iter().filter_map(|c| {
                        Some(Mark {
                            at: at_ms(c.time * 1000)?,
                            weight: Weight::Info,
                            title: format!("{} {}", c.short, c.subject),
                            detail: format!("{name} · {}", c.author),
                            goto: Goto::Tool(Jump {
                                tool: "git".into(),
                                request: OpenRequest::File {
                                    uri: path.to_string_lossy().into_owned(),
                                    line: None,
                                },
                            }),
                        })
                    });
                    Ok(Found {
                        marks: marks.collect(),
                        whole: true,
                    })
                };
                Place {
                    name: r.name,
                    signs_in: false,
                    read: Ok(Box::pin(read)),
                }
            })
            .collect()
    }
}
