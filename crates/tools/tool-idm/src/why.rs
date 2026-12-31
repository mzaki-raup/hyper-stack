//! Why a user has a role (docs/tools/idm.md, FEAT-0246): assigned to the
//! user, to a group they are in or to a group above it, and from there
//! through the composite roles that hold it. Read-only.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::provider::{Group, IdmError, IdmProvider, PAGE_MAX, Page, Role, Subject};

/// The most requests one reading makes; past it what was not read is said
/// to be missing.
pub const MOST_READS: usize = 500;
/// The most ways to one role that are listed.
pub const MOST_PATHS: usize = 50;
/// The most steps the search for them takes, in a realm whose composites
/// hold each other many times over.
const MOST_STEPS: usize = 20_000;

/// Where a role was assigned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    User,
    /// By the group's path. `member` is whether the user is in this very
    /// group and not in one below it.
    Group {
        path: String,
        member: bool,
    },
}

/// Everything a user's roles come from, read once for all of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Grants {
    /// Each assigned role, by its id.
    pub sources: Vec<(Source, String)>,
    /// Every role seen, by its id.
    pub roles: HashMap<String, Role>,
    /// What each composite role holds, by ids.
    pub parts: HashMap<String, Vec<String>>,
    /// Client ids by the clients' internal ids, for a client role's name.
    pub clients: HashMap<String, String>,
    /// [`MOST_READS`] ended the reading.
    pub cut: bool,
    /// Groups and roles this account may not read.
    pub refused: usize,
}

/// One way to a role: where the first of `roles` was assigned, and each
/// role holding the next, the last being the one asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    pub source: Source,
    pub roles: Vec<String>,
}

/// What an account may not see does not end the reading; anything else
/// does.
fn allowed<T>(r: Result<T, IdmError>, refused: &mut usize) -> Result<Option<T>, String> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(IdmError::Forbidden { .. } | IdmError::NotFound { .. }) => {
            *refused += 1;
            Ok(None)
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Read what `user` holds and through what. `cancelled` is asked before
/// each request.
pub async fn read(
    p: &dyn IdmProvider,
    realm: &str,
    user: &str,
    cancelled: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Grants, String> {
    let mut g = Grants::default();
    let mut reads = 0;
    let stop = || Err("cancelled".to_string());

    // The groups they are in, then those above, each once.
    let mut groups: VecDeque<(Group, bool)> = VecDeque::new();
    let mut page = Page::of(PAGE_MAX);
    loop {
        if cancelled() {
            return stop();
        }
        reads += 1;
        let Some(got) = allowed(p.user_groups(realm, user, page).await, &mut g.refused)? else {
            break;
        };
        groups.extend(got.rows.into_iter().map(|x| (x, true)));
        if !got.more {
            break;
        }
        page = page.next();
    }
    let mut todo: VecDeque<String> = VecDeque::new();
    let mut seen: HashSet<String> = groups.iter().map(|(x, _)| x.id.clone()).collect();
    let mut who = Some((Source::User, Subject::User(user.to_string())));
    loop {
        // The user first, then a group at a time.
        let (source, subject) = match who.take() {
            Some(w) => w,
            None => {
                let Some((mut group, member)) = groups.pop_front() else {
                    break;
                };
                if reads >= MOST_READS {
                    g.cut = true;
                    break;
                }
                // A user's groups come without their parent before
                // Keycloak 23, and the group itself has it.
                if group.parent_id.is_none() && group.path.matches('/').count() > 1 {
                    if cancelled() {
                        return stop();
                    }
                    reads += 1;
                    if let Some(whole) = allowed(p.group(realm, &group.id).await, &mut g.refused)? {
                        group = whole;
                    }
                }
                if let Some(id) = &group.parent_id
                    && !seen.contains(id)
                {
                    if cancelled() {
                        return stop();
                    }
                    seen.insert(id.clone());
                    reads += 1;
                    if let Some(up) = allowed(p.group(realm, id).await, &mut g.refused)? {
                        groups.push_back((up, false));
                    }
                }
                let id = group.id.clone();
                let path = group.path;
                (Source::Group { path, member }, Subject::Group(id))
            }
        };
        if cancelled() {
            return stop();
        }
        reads += 1;
        let Some(m) = allowed(p.role_mappings(realm, &subject).await, &mut g.refused)? else {
            continue;
        };
        for c in &m.clients {
            g.clients.insert(c.id.clone(), c.client.clone());
        }
        for r in m
            .realm
            .into_iter()
            .chain(m.clients.into_iter().flat_map(|c| c.roles))
        {
            g.sources.push((source.clone(), r.id.clone()));
            if !g.roles.contains_key(&r.id) {
                todo.push_back(r.id.clone());
                g.roles.insert(r.id.clone(), r);
            }
        }
    }

    // What each composite holds, all the way down.
    while let Some(id) = todo.pop_front() {
        if !g.roles.get(&id).is_some_and(|r| r.composite) {
            continue;
        }
        if reads >= MOST_READS {
            g.cut = true;
            break;
        }
        if cancelled() {
            return stop();
        }
        reads += 1;
        let Some(held) = allowed(p.role_composites(realm, &id).await, &mut g.refused)? else {
            continue;
        };
        g.parts
            .insert(id, held.iter().map(|r| r.id.clone()).collect());
        for r in held {
            if !g.roles.contains_key(&r.id) {
                todo.push_back(r.id.clone());
                g.roles.insert(r.id.clone(), r);
            }
        }
    }

    // A client role found inside a composite has only its client's
    // internal id.
    let unnamed: HashSet<String> = g
        .roles
        .values()
        .filter(|r| r.client_role && !g.clients.contains_key(&r.container_id))
        .map(|r| r.container_id.clone())
        .collect();
    for id in unnamed {
        if reads >= MOST_READS {
            break;
        }
        if cancelled() {
            return stop();
        }
        reads += 1;
        // A name that cannot be read is only left out.
        if let Some(c) = allowed(p.client(realm, &id).await, &mut 0)? {
            g.clients.insert(id, c.client_id);
        }
    }
    Ok(g)
}

/// Every way to the role `id`, the shortest first, and whether there are
/// more than are listed.
pub fn paths(g: &Grants, id: &str) -> (Vec<Path>, bool) {
    // Only roles that lead to it are walked through.
    let mut holders: HashMap<&str, Vec<&str>> = HashMap::new();
    for (whole, parts) in &g.parts {
        for part in parts {
            holders.entry(part).or_default().push(whole);
        }
    }
    let mut leads: HashSet<&str> = HashSet::from([id]);
    let mut todo = vec![id];
    while let Some(r) = todo.pop() {
        for h in holders.get(r).into_iter().flatten() {
            if leads.insert(h) {
                todo.push(h);
            }
        }
    }
    // Breadth first, so that the shortest come first and the bounds cut
    // the longest. A role is on a way once, which ends a circle.
    let mut found = Vec::new();
    let mut open: VecDeque<(usize, Vec<&str>)> = g
        .sources
        .iter()
        .enumerate()
        .filter(|(_, (_, r))| leads.contains(r.as_str()))
        .map(|(i, (_, r))| (i, vec![r.as_str()]))
        .collect();
    let mut steps = 0;
    while let Some((source, way)) = open.pop_front() {
        steps += 1;
        if found.len() == MOST_PATHS || steps > MOST_STEPS {
            return (found, true);
        }
        let last = way[way.len() - 1];
        if last == id {
            found.push(Path {
                source: g.sources[source].0.clone(),
                roles: way.iter().map(|r| r.to_string()).collect(),
            });
            continue;
        }
        for part in g.parts.get(last).into_iter().flatten() {
            if leads.contains(part.as_str())
                && !way.contains(&part.as_str())
                && open.len() < MOST_STEPS
            {
                let mut on = way.clone();
                on.push(part);
                open.push_back((source, on));
            }
        }
    }
    (found, false)
}

impl Grants {
    /// A role as it is written on a way: a client's with its client.
    pub fn name(&self, id: &str) -> String {
        let Some(r) = self.roles.get(id) else {
            return id.to_string();
        };
        match self.clients.get(&r.container_id) {
            Some(client) if r.client_role => format!("{client}: {}", r.name),
            _ => r.name.clone(),
        }
    }
}

#[cfg(test)]
#[path = "why_tests.rs"]
mod tests;
