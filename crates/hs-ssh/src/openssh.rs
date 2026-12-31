//! The hosts of an OpenSSH client config (`~/.ssh/config`), read into
//! [`SshFields`] so they can be saved as connections (FEAT-0261).
//!
//! Only text is read here: the caller picks the file. What is taken is
//! what a profile can hold - `HostName`, `User`, `Port` and the first
//! `IdentityFile` - with OpenSSH's own rule that the first value found
//! for a host wins, `Host *` defaults included. No password is ever in
//! such a file, so none is imported. Left out, and said so by
//! [`Host::skipped`]: `ProxyJump` and `ProxyCommand`, which a profile
//! has no field for. `Match` blocks are passed over and `Include` is
//! not followed: a file names other files, and this reads the one it
//! was given.

use crate::SshFields;

/// The most hosts taken from one file: a config is typed by hand, and a
/// file with more is not one.
pub const MAX_HOSTS: usize = 2000;

/// The largest file read, for the same reason.
pub const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    /// The name after `Host`: what the connection is called.
    pub alias: String,
    pub fields: SshFields,
    /// Options the host has that a profile cannot keep (`ProxyJump`).
    pub skipped: Vec<String>,
}

struct Block {
    patterns: Vec<String>,
    options: Vec<(String, String)>,
}

/// Every host the config names outright. A pattern (`*.example.com`) is
/// not a host; it only gives options to the hosts it matches.
pub fn parse(text: &str) -> Vec<Host> {
    let mut blocks: Vec<Block> = Vec::new();
    // Options before the first `Host` apply to every host.
    let mut current = Some(Block {
        patterns: vec!["*".into()],
        options: Vec::new(),
    });
    for line in text.lines() {
        let Some((key, value)) = split(line) else {
            continue;
        };
        match key.as_str() {
            "host" => {
                blocks.extend(current.take());
                current = Some(Block {
                    patterns: words(&value),
                    options: Vec::new(),
                });
            }
            // A `Match` block's options are conditional on what cannot
            // be told here; they are passed over until the next `Host`.
            "match" => blocks.extend(current.take()),
            _ => {
                if let Some(block) = &mut current {
                    block.options.push((key, value));
                }
            }
        }
    }
    blocks.extend(current);

    let mut hosts: Vec<Host> = Vec::new();
    for block in &blocks {
        for alias in &block.patterns {
            if is_pattern(alias) || hosts.iter().any(|h| h.alias == *alias) {
                continue;
            }
            if hosts.len() == MAX_HOSTS {
                return hosts;
            }
            hosts.push(resolve(alias, &blocks));
        }
    }
    hosts
}

/// One host's options: the first value of each, from every block whose
/// patterns match it, in the file's order.
fn resolve(alias: &str, blocks: &[Block]) -> Host {
    let mut fields = SshFields {
        auth: "agent".into(),
        ..SshFields::default()
    };
    let (mut host, mut user, mut port, mut key) = (None, None, None, None);
    let mut skipped: Vec<String> = Vec::new();
    for block in blocks.iter().filter(|b| applies(&b.patterns, alias)) {
        for (k, v) in &block.options {
            match k.as_str() {
                "hostname" if host.is_none() => host = Some(v.clone()),
                "user" if user.is_none() => user = Some(v.clone()),
                "port" if port.is_none() => port = v.parse::<u16>().ok().filter(|p| *p > 0),
                "identityfile" if key.is_none() => key = Some(v.clone()),
                "proxyjump" | "proxycommand" => {
                    let name = if k == "proxyjump" {
                        "ProxyJump"
                    } else {
                        "ProxyCommand"
                    };
                    if !v.eq_ignore_ascii_case("none") && !skipped.iter().any(|s| s == name) {
                        skipped.push(name.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    // `%h` in a HostName is the name given on the command line.
    fields.host = host
        .unwrap_or_else(|| alias.to_string())
        .replace("%h", alias);
    fields.user = user.unwrap_or_default();
    fields.port = port.unwrap_or(22);
    if let Some(key) = key {
        fields.auth = "key".into();
        fields.key_path = key;
    }
    Host {
        alias: alias.to_string(),
        fields,
        skipped,
    }
}

/// `Key value`, `Key=value` or `Key = value`, the key lowercased; a
/// comment or an empty line is nothing.
fn split(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = line[..end].to_ascii_lowercase();
    let value = line[end..]
        .trim_start_matches(|c: char| c.is_whitespace())
        .strip_prefix('=')
        .unwrap_or(&line[end..])
        .trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    (!value.is_empty()).then(|| (key, value.to_string()))
}

/// The patterns of a `Host` line, quotes taken off.
fn words(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .map(|w| w.trim_matches('"').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

fn is_pattern(word: &str) -> bool {
    word.contains(['*', '?', '!'])
}

/// OpenSSH's rule: a block applies when one of its patterns matches and
/// none of its negated patterns does.
fn applies(patterns: &[String], alias: &str) -> bool {
    let mut hit = false;
    for p in patterns {
        match p.strip_prefix('!') {
            Some(not) if glob(not, alias) => return false,
            Some(_) => {}
            None => hit |= glob(p, alias),
        }
    }
    hit
}

/// `*` is any run of characters and `?` any one.
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"
# Work
Host bastion
    HostName bastion.example.com
    User ops
    Port 2222
    IdentityFile ~/.ssh/id_work

Host web-1 web-2
    HostName %h.internal.example.com
    ProxyJump bastion

Host "db primary"
  HostName=10.0.0.5
  User = postgres

Host *.lab !skip.lab
    User lab

Match host special
    User never

Host plain

Host *
    User fallback
    IdentityFile ~/.ssh/id_default
    Port 22
"#;

    #[test]
    fn hosts_take_the_first_value_found_and_patterns_are_not_hosts() {
        let hosts = parse(CONFIG);
        let names: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(
            names,
            ["bastion", "web-1", "web-2", "db", "primary", "plain"]
        );

        let bastion = &hosts[0];
        assert_eq!(bastion.fields.host, "bastion.example.com");
        assert_eq!(bastion.fields.user, "ops");
        assert_eq!(bastion.fields.port, 2222);
        assert_eq!(bastion.fields.auth, "key");
        assert_eq!(
            bastion.fields.key_path, "~/.ssh/id_work",
            "its own key, not *'s"
        );
        assert!(bastion.skipped.is_empty());

        let web = &hosts[1];
        assert_eq!(web.fields.host, "web-1.internal.example.com");
        assert_eq!(web.fields.user, "fallback", "from Host *");
        assert_eq!(web.skipped, ["ProxyJump"]);

        // `Match` gives nothing, and what follows it until the next Host
        // is passed over.
        let plain = &hosts[5];
        assert_eq!(plain.fields.host, "plain");
        assert_eq!(plain.fields.user, "fallback");
        assert_eq!(plain.fields.key_path, "~/.ssh/id_default");
        // No password is ever imported.
        assert!(hosts.iter().all(|h| h.fields.password.is_empty()));
    }

    #[test]
    fn a_file_with_no_hosts_gives_none() {
        assert!(parse("").is_empty());
        assert!(parse("# nothing here\n\nHost *\n  User me\n").is_empty());
        assert!(parse("not a config at all { } ;").is_empty());
    }

    #[test]
    fn a_host_without_a_key_asks_the_agent() {
        let hosts = parse("Host a\n  HostName a.example\n  Port nonsense\n");
        assert_eq!(hosts[0].fields.auth, "agent");
        assert_eq!(hosts[0].fields.port, 22);
        assert!(hosts[0].fields.key_path.is_empty());
    }

    #[test]
    fn negated_and_wild_patterns_follow_openssh() {
        let text = "Host a.lab skip.lab\n\nHost *.lab !skip.lab\n  User lab\n";
        let hosts = parse(text);
        assert_eq!(hosts[0].fields.user, "lab");
        assert_eq!(hosts[1].fields.user, "", "skip.lab is negated");
        assert!(glob("web-?", "web-1") && !glob("web-?", "web-10"));
        assert!(glob("*", "") && glob("a*c*", "abcd") && !glob("a*c", "abcd"));
    }

    #[test]
    fn a_huge_file_stops_at_the_cap() {
        let text: String = (0..MAX_HOSTS + 50)
            .map(|i| format!("Host h{i}\n"))
            .collect();
        assert_eq!(parse(&text).len(), MAX_HOSTS);
    }
}
