//! What only Active Directory has (docs/tools/idm.md §4.12, FEAT-0118):
//! the account flags of `userAccountControl`, lockout, the password that
//! must change at next logon, account expiry, the `unicodePwd` encoding,
//! group type and scope, and nested membership through the in-chain
//! matching rule. The pure half, as [`super::map`] is for a plain
//! directory: no I/O here, so all of it is unit-tested.

use std::collections::BTreeMap;

use ldap3::ldap_escape;
use serde_json::{Value, json};

use super::map::{
    self, Entry, ModOp, UserEdit, and, generalized_time, invalid, list, mods_between, rdn,
    set_or_delete, text, wrap,
};
use crate::provider::{Change, Group, IdmError, Result, User, UserQuery, UserRow};

/// Every person's account, computers left out.
pub const DEFAULT_USER_FILTER: &str = "(&(objectCategory=person)(objectClass=user))";
pub const DEFAULT_GROUP_FILTER: &str = "(objectClass=group)";

/// `LDAP_MATCHING_RULE_IN_CHAIN`: follows `member` / `memberOf` through
/// every level of nesting on the server.
const IN_CHAIN: &str = "1.2.840.113556.1.4.1941";
/// `LDAP_MATCHING_RULE_BIT_AND`.
const BIT_AND: &str = "1.2.840.113556.1.4.803";

/// `userAccountControl`: the account is disabled.
pub const UAC_DISABLED: u32 = 0x2;
/// `userAccountControl`: an ordinary user account.
pub const UAC_NORMAL: u32 = 0x200;
/// `msDS-User-Account-Control-Computed`: locked out right now.
const UAC_LOCKOUT: u32 = 0x10;

/// The one required action a domain has: `pwdLastSet = 0`.
pub const MUST_CHANGE: &str = "Change Password at Next Logon";

/// `accountExpires` for an account that never expires (0 means the same).
const NEVER: i64 = i64::MAX;
/// 100 ns ticks between 1601-01-01 and 1970-01-01.
const EPOCH_TICKS: i64 = 116_444_736_000_000_000;
const TICKS_PER_SECOND: i64 = 10_000_000;

/// The attributes the shared user fields and the account state come
/// from; never shown as plain attributes.
const USER_FIELDS: [&str; 8] = [
    "sAMAccountName",
    "givenName",
    "sn",
    "mail",
    "userAccountControl",
    "pwdLastSet",
    "lockoutTime",
    "accountExpires",
];

/// Kept by the domain controller, or a secret: never shown as a plain
/// attribute, because an edit of one is refused or means nothing.
const SYSTEM: [&str; 31] = [
    "objectClass",
    "objectCategory",
    "objectGUID",
    "objectSid",
    "unicodePwd",
    "userPassword",
    "distinguishedName",
    "name",
    "cn",
    "instanceType",
    "whenCreated",
    "whenChanged",
    "uSNCreated",
    "uSNChanged",
    "memberOf",
    "member",
    "primaryGroupID",
    "sAMAccountType",
    "groupType",
    "badPwdCount",
    "badPasswordTime",
    "lastLogon",
    "lastLogoff",
    "lastLogonTimestamp",
    "logonCount",
    "codePage",
    "countryCode",
    "dSCorePropagationData",
    "msDS-User-Account-Control-Computed",
    "isCriticalSystemObject",
    "systemFlags",
];

/// What a list row needs.
pub const USER_ATTRS: [&str; 9] = [
    "objectClass",
    "sAMAccountName",
    "cn",
    "givenName",
    "sn",
    "mail",
    "userAccountControl",
    "whenCreated",
    "userPrincipalName",
];

/// What one entry is read with: everything, and the computed flags a
/// domain controller only gives when asked.
pub const READ_ATTRS: [&str; 2] = ["*", "msDS-User-Account-Control-Computed"];

// ---------------------------------------------------------------- filters

/// A user search: the profile's filter, every free-text word in a name,
/// the logon names or the mail, the enabled flag, and `attr:value` terms.
pub fn user_filter(base: &str, q: &UserQuery) -> String {
    let base = if base.trim().is_empty() {
        DEFAULT_USER_FILTER
    } else {
        base.trim()
    };
    let mut parts = vec![wrap(base)];
    let disabled = format!("(userAccountControl:{BIT_AND}:={UAC_DISABLED})");
    match q.enabled {
        Some(true) => parts.push(format!("(!{disabled})")),
        Some(false) => parts.push(disabled),
        None => {}
    }
    let (text, attrs) = q.terms();
    for word in text.split_whitespace() {
        let w = ldap_escape(word);
        parts.push(if q.exact {
            format!("(|(sAMAccountName={w})(userPrincipalName={w})(mail={w})(cn={w}))")
        } else {
            format!(
                "(|(sAMAccountName=*{w}*)(userPrincipalName=*{w}*)(cn=*{w}*)(mail=*{w}*)\
                 (givenName=*{w}*)(sn=*{w}*))"
            )
        });
    }
    for (k, v) in attrs {
        let v = ldap_escape(v.as_str());
        if map::is_attr_name(&k) {
            parts.push(format!("({k}={v})"));
        } else {
            parts.push(format!("(cn=*{v}*)"));
        }
    }
    and(parts)
}

/// A group search by name.
pub fn group_filter(base: &str, search: &str) -> String {
    let base = if base.trim().is_empty() {
        DEFAULT_GROUP_FILTER
    } else {
        base.trim()
    };
    let mut parts = vec![wrap(base)];
    for word in search.split_whitespace() {
        let w = ldap_escape(word);
        parts.push(format!("(|(cn=*{w}*)(sAMAccountName=*{w}*))"));
    }
    and(parts)
}

/// Every group `dn` is in, directly or through other groups: the
/// effective membership, answered by the server in one search.
pub fn groups_in_chain(base: &str, dn: &str) -> String {
    let base = if base.trim().is_empty() {
        DEFAULT_GROUP_FILTER
    } else {
        base.trim()
    };
    format!("(&{}(member:{IN_CHAIN}:={}))", wrap(base), ldap_escape(dn))
}

/// The entries matching `what` that list `group` in their own `memberOf`:
/// its direct members of that kind.
pub fn direct_members(what: &str, group: &str) -> String {
    format!("(&{}(memberOf={}))", wrap(what), ldap_escape(group))
}

/// The entries matching `what` that are direct members of any of
/// `groups`: one search for a whole page's child groups.
pub fn direct_members_of_any(what: &str, groups: &[&str]) -> String {
    let any: String = groups
        .iter()
        .map(|g| format!("(memberOf={})", ldap_escape(*g)))
        .collect();
    format!("(&{}(|{any}))", wrap(what))
}

// ------------------------------------------------------------ account state

fn number(e: &Entry, attr: &str) -> i64 {
    e.first(attr).trim().parse().unwrap_or(0)
}

/// `userAccountControl`, or an ordinary account when the entry was read
/// without it.
pub fn uac(e: &Entry) -> u32 {
    match e.first("userAccountControl").trim().parse::<i64>() {
        // Read as a signed number by some servers.
        Ok(n) => n as u32,
        Err(_) => UAC_NORMAL,
    }
}

pub fn is_enabled(e: &Entry) -> bool {
    uac(e) & UAC_DISABLED == 0
}

/// `flags` with the disabled bit set or cleared, every other bit kept.
pub fn with_enabled(flags: u32, enabled: bool) -> u32 {
    if enabled {
        flags & !UAC_DISABLED
    } else {
        flags | UAC_DISABLED
    }
}

/// Locked out: the computed flag where the server gave it (it knows the
/// lockout duration), else a `lockoutTime` that is set.
pub fn is_locked(e: &Entry) -> bool {
    let computed = e.first("msDS-User-Account-Control-Computed");
    match computed.trim().parse::<i64>() {
        Ok(n) => (n as u32) & UAC_LOCKOUT != 0,
        Err(_) => number(e, "lockoutTime") > 0,
    }
}

/// The password must change at next logon: `pwdLastSet` is 0.
pub fn must_change(e: &Entry) -> bool {
    e.first("pwdLastSet").trim() == "0"
}

/// `accountExpires` as the last day the account works (`YYYY-MM-DD`), or
/// "" for never. The directory keeps the instant after that day ends.
pub fn expires(e: &Entry) -> String {
    let ticks = number(e, "accountExpires");
    if ticks <= 0 || ticks == NEVER {
        return String::new();
    }
    let seconds = (ticks - EPOCH_TICKS) / TICKS_PER_SECOND - 1;
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|t| t.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// The `accountExpires` value for a last day (`YYYY-MM-DD`), or never
/// for "".
pub fn expires_value(day: &str) -> Result<String> {
    let day = day.trim();
    if day.is_empty() {
        return Ok(NEVER.to_string());
    }
    let date = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").map_err(|_| {
        invalid(
            "the expiry is a date such as 2027-01-31, or empty for never",
            "accountExpires",
        )
    })?;
    let end = date
        .succ_opt()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .ok_or_else(|| invalid("that date is out of range", "accountExpires"))?;
    let ticks = end.and_utc().timestamp() * TICKS_PER_SECOND + EPOCH_TICKS;
    Ok(ticks.to_string())
}

/// A new password as `unicodePwd` takes it: the text in double quotes,
/// UTF-16 little-endian. Sent only over TLS.
pub fn unicode_pwd(password: &str) -> Vec<u8> {
    format!("\"{password}\"")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect()
}

// ------------------------------------------------------------------ users

/// The logon name an entry is known by: `sAMAccountName`, else its RDN.
pub fn username(e: &Entry) -> String {
    let sam = e.first("sAMAccountName");
    if sam.is_empty() { rdn(&e.dn).1 } else { sam }
}

pub fn user_row(e: &Entry) -> UserRow {
    UserRow {
        id: e.dn.clone(),
        username: username(e),
        email: e.first("mail"),
        first_name: e.first("givenName"),
        last_name: e.first("sn"),
        enabled: is_enabled(e),
        email_verified: false,
        federation_link: None,
        created: generalized_time(&e.first("whenCreated")),
    }
}

/// The entry's plain attributes: everything but the shared fields, the
/// account state and what the domain controller keeps itself.
pub fn plain_attributes(e: &Entry) -> BTreeMap<String, Vec<String>> {
    e.attrs
        .iter()
        .filter(|(k, _)| {
            !USER_FIELDS
                .iter()
                .chain(SYSTEM.iter())
                .any(|f| f.eq_ignore_ascii_case(k))
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// A user, its `raw` in Keycloak's field names plus the two a domain
/// adds: `accountExpires` (a day, or "") and `locked`.
pub fn user(e: &Entry) -> User {
    let row = user_row(e);
    let attributes = plain_attributes(e);
    let required_actions: Vec<String> = if must_change(e) {
        vec![MUST_CHANGE.to_string()]
    } else {
        Vec::new()
    };
    let raw = json!({
        "id": row.id,
        "username": row.username,
        "email": row.email,
        "firstName": row.first_name,
        "lastName": row.last_name,
        "enabled": row.enabled,
        "emailVerified": false,
        "requiredActions": required_actions,
        "accountExpires": expires(e),
        "locked": is_locked(e),
        "attributes": attributes,
    });
    User {
        row,
        required_actions,
        attributes,
        profile: None,
        raw,
    }
}

/// A user page's [`Change`] turned into modifications of `e`. The logon
/// name is not the entry's name in a domain, so nothing is renamed.
pub fn user_mods(e: &Entry, change: &Change) -> Result<UserEdit> {
    let mut edit = UserEdit::default();
    let current = user(e).raw;
    for (field, value) in &change.fields {
        if current.get(field) == Some(value) {
            continue;
        }
        match field.as_str() {
            "username" => {
                let new = text(value);
                if new.is_empty() {
                    return Err(invalid("the logon name cannot be empty", "username"));
                }
                edit.mods
                    .push(ModOp::Replace("sAMAccountName".into(), vec![new]));
            }
            "firstName" => edit.mods.push(set_or_delete("givenName", text(value))),
            "lastName" => edit.mods.push(set_or_delete("sn", text(value))),
            "email" => edit.mods.push(set_or_delete("mail", text(value))),
            "enabled" => {
                let flags = with_enabled(uac(e), value.as_bool().unwrap_or(true));
                edit.mods.push(ModOp::Replace(
                    "userAccountControl".into(),
                    vec![flags.to_string()],
                ));
            }
            "requiredActions" => {
                let wanted = list(value);
                if let Some(other) = wanted.iter().find(|a| a.as_str() != MUST_CHANGE) {
                    return Err(invalid(
                        &format!("a domain has no “{other}” action"),
                        "requiredActions",
                    ));
                }
                // 0: must change at next logon; -1: the password counts as
                // set now.
                let v = if wanted.is_empty() { "-1" } else { "0" };
                edit.mods
                    .push(ModOp::Replace("pwdLastSet".into(), vec![v.into()]));
            }
            "accountExpires" => edit.mods.push(ModOp::Replace(
                "accountExpires".into(),
                vec![expires_value(&text(value))?],
            )),
            "attributes" => edit.mods.extend(attribute_mods(e, value)?),
            "emailVerified" => {
                return Err(IdmError::Other(
                    "a domain has no “emailVerified”: it is a Keycloak setting".into(),
                ));
            }
            other => {
                return Err(invalid(
                    &format!("“{other}” is not a directory field"),
                    other,
                ));
            }
        }
    }
    Ok(edit)
}

fn attribute_mods(e: &Entry, value: &Value) -> Result<Vec<ModOp>> {
    let Value::Object(new) = value else {
        return Err(invalid("attributes are a map of lists", "attributes"));
    };
    let after: BTreeMap<String, Vec<String>> =
        new.iter().map(|(k, v)| (k.clone(), list(v))).collect();
    mods_between(&plain_attributes(e), &after)
}

/// A domain's DNS name from its naming context: `dc=ad,dc=example,dc=com`
/// is `ad.example.com`.
pub fn dns_domain(base: &str) -> String {
    map::components(base)
        .iter()
        .filter_map(|c| c.split_once('='))
        .filter(|(a, _)| a.trim().eq_ignore_ascii_case("dc"))
        .map(|(_, v)| v.trim().to_string())
        .collect::<Vec<_>>()
        .join(".")
}

/// The attributes a new account is created with. It starts disabled: a
/// domain enables an account only once it has a password.
pub fn new_user_attrs(
    username: &str,
    first: &str,
    last: &str,
    email: &str,
    domain: &str,
) -> Vec<(String, Vec<String>)> {
    let mut a = vec![
        (
            "objectClass".to_string(),
            vec![
                "top".into(),
                "person".into(),
                "organizationalPerson".into(),
                "user".into(),
            ],
        ),
        ("sAMAccountName".into(), vec![username.into()]),
        (
            "userAccountControl".into(),
            vec![(UAC_NORMAL | UAC_DISABLED).to_string()],
        ),
    ];
    if !domain.is_empty() {
        a.push((
            "userPrincipalName".into(),
            vec![format!("{username}@{domain}")],
        ));
    }
    let display = format!("{first} {last}").trim().to_string();
    if !display.is_empty() {
        a.push(("displayName".into(), vec![display]));
    }
    for (k, v) in [("givenName", first), ("sn", last), ("mail", email)] {
        if !v.is_empty() {
            a.push((k.into(), vec![v.into()]));
        }
    }
    a
}

/// The name a new account's entry takes: the person's name, else the
/// logon name.
pub fn new_user_cn(username: &str, first: &str, last: &str) -> String {
    let display = format!("{first} {last}").trim().to_string();
    if display.is_empty() {
        username.to_string()
    } else {
        display
    }
}

// ----------------------------------------------------------------- groups

const GROUP_GLOBAL: u32 = 0x2;
const GROUP_DOMAIN_LOCAL: u32 = 0x4;
const GROUP_UNIVERSAL: u32 = 0x8;
const GROUP_SECURITY: u32 = 0x8000_0000;

/// A new group: global, security - what Users and Computers offers first.
pub const NEW_GROUP_TYPE: i32 = (GROUP_SECURITY | GROUP_GLOBAL) as i32;

/// `groupType` as (scope, kind) in words.
pub fn group_type(e: &Entry) -> (&'static str, &'static str) {
    let bits = number(e, "groupType") as u32;
    let scope = if bits & GROUP_UNIVERSAL != 0 {
        "Universal"
    } else if bits & GROUP_DOMAIN_LOCAL != 0 {
        "Domain Local"
    } else if bits & GROUP_GLOBAL != 0 {
        "Global"
    } else {
        ""
    };
    let kind = if bits & GROUP_SECURITY != 0 {
        "Security"
    } else {
        "Distribution"
    };
    (scope, kind)
}

/// A group, its scope and kind in `raw` (`groupScope`, `groupKind`).
pub fn group(e: &Entry) -> Group {
    let mut attributes = plain_attributes(e);
    attributes.retain(|k, _| !k.eq_ignore_ascii_case("sAMAccountName"));
    let name = {
        let cn = e.first("cn");
        if cn.is_empty() { rdn(&e.dn).1 } else { cn }
    };
    let path = format!("/{name}");
    let (scope, kind) = group_type(e);
    let raw = json!({
        "id": e.dn,
        "name": name,
        "path": path,
        "groupScope": scope,
        "groupKind": kind,
        "attributes": attributes,
    });
    Group {
        id: e.dn.clone(),
        name,
        path,
        parent_id: None,
        sub_group_count: None,
        sub_groups: Vec::new(),
        attributes,
        raw,
    }
}

/// A group page's [`Change`]: a new name renames the entry and its
/// pre-Windows 2000 name with it; attributes become modifications.
pub fn group_mods(e: &Entry, change: &Change) -> Result<UserEdit> {
    let mut edit = UserEdit::default();
    let current = group(e).raw;
    for (field, value) in &change.fields {
        if current.get(field) == Some(value) {
            continue;
        }
        match field.as_str() {
            "name" => {
                let new = text(value);
                if new.is_empty() {
                    return Err(invalid("the name cannot be empty", "name"));
                }
                edit.mods
                    .push(ModOp::Replace("sAMAccountName".into(), vec![new.clone()]));
                edit.rename = Some(new);
            }
            "attributes" => {
                let Value::Object(new) = value else {
                    return Err(invalid("attributes are a map of lists", "attributes"));
                };
                let after: BTreeMap<String, Vec<String>> =
                    new.iter().map(|(k, v)| (k.clone(), list(v))).collect();
                let mut before = plain_attributes(e);
                before.retain(|k, _| !k.eq_ignore_ascii_case("sAMAccountName"));
                edit.mods.extend(mods_between(&before, &after)?);
            }
            other => {
                return Err(invalid(
                    &format!("“{other}” is not a directory field"),
                    other,
                ));
            }
        }
    }
    Ok(edit)
}

pub fn new_group_attrs(name: &str) -> Vec<(String, Vec<String>)> {
    vec![
        (
            "objectClass".to_string(),
            vec!["top".into(), "group".into()],
        ),
        ("sAMAccountName".into(), vec![name.into()]),
        ("groupType".into(), vec![NEW_GROUP_TYPE.to_string()]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(dn: &str, attrs: &[(&str, &[&str])]) -> Entry {
        Entry {
            dn: dn.into(),
            attrs: attrs
                .iter()
                .map(|(k, v)| (k.to_string(), v.iter().map(|s| s.to_string()).collect()))
                .collect(),
        }
    }

    fn dennis() -> Entry {
        entry(
            "CN=Dennis Ritchie,OU=Engineering,OU=People,DC=ad,DC=hyperstack,DC=test",
            &[
                ("objectClass", &["top", "person", "user"]),
                ("cn", &["Dennis Ritchie"]),
                ("sAMAccountName", &["dennis"]),
                ("userPrincipalName", &["dennis@ad.hyperstack.test"]),
                ("givenName", &["Dennis"]),
                ("sn", &["Ritchie"]),
                ("mail", &["dennis@hyperstack.test"]),
                ("title", &["Engineer"]),
                ("userAccountControl", &["514"]),
                ("pwdLastSet", &["0"]),
                ("lockoutTime", &["134000000000000000"]),
                ("accountExpires", &["9223372036854775807"]),
                ("whenCreated", &["20261206083000.0Z"]),
                (
                    "memberOf",
                    &["CN=Backend,OU=Groups,DC=ad,DC=hyperstack,DC=test"],
                ),
                ("uSNChanged", &["4242"]),
            ],
        )
    }

    #[test]
    fn user_account_control_says_who_is_disabled_and_keeps_its_other_bits() {
        let e = dennis();
        assert!(!is_enabled(&e), "514 is a disabled ordinary account");
        assert_eq!(with_enabled(514, true), 512);
        assert_eq!(with_enabled(512, false), 514);
        // Password never expires (0x10000) survives a disable and an enable.
        assert_eq!(with_enabled(0x10200, false), 0x10202);
        assert_eq!(with_enabled(0x10202, true), 0x10200);
        // An entry read without the attribute is an ordinary account.
        assert!(is_enabled(&entry("CN=x,DC=t", &[])));
        // The page reads the flag, the state and the must-change action.
        let u = user(&e);
        assert_eq!(u.row.username, "dennis");
        assert!(!u.row.enabled);
        assert_eq!(u.required_actions, vec![MUST_CHANGE.to_string()]);
        assert_eq!(u.raw["locked"], json!(true));
        assert_eq!(u.raw["accountExpires"], json!(""));
        // Only what an admin edits is a plain attribute.
        let names: Vec<&str> = u.attributes.keys().map(String::as_str).collect();
        assert_eq!(names, ["title", "userPrincipalName"]);
    }

    #[test]
    fn the_computed_flag_wins_over_a_stale_lockout_time() {
        // lockoutTime stays set after the lockout ran out; the server's
        // computed flag knows.
        let mut e = dennis();
        e.attrs.insert(
            "msDS-User-Account-Control-Computed".into(),
            vec!["0".into()],
        );
        assert!(!is_locked(&e));
        e.attrs.insert(
            "msDS-User-Account-Control-Computed".into(),
            vec!["16".into()],
        );
        assert!(is_locked(&e));
        let never = entry("CN=x,DC=t", &[("lockoutTime", &["0"])]);
        assert!(!is_locked(&never));
    }

    #[test]
    fn unicode_pwd_is_the_quoted_password_in_utf16_little_endian() {
        assert_eq!(
            unicode_pwd("aB1"),
            vec![0x22, 0, b'a', 0, b'B', 0, b'1', 0, 0x22, 0]
        );
        // Beyond ASCII: é is one UTF-16 unit, U+00E9.
        assert_eq!(unicode_pwd("é"), vec![0x22, 0, 0xE9, 0, 0x22, 0]);
    }

    #[test]
    fn membership_through_nesting_is_one_in_chain_filter() {
        let f = groups_in_chain("", "CN=Ada (R&D),OU=People,DC=ad,DC=hyperstack,DC=test");
        assert_eq!(
            f,
            "(&(objectClass=group)(member:1.2.840.113556.1.4.1941:=CN=Ada \\28R&D\\29,OU=People,\
             DC=ad,DC=hyperstack,DC=test))"
        );
        assert_eq!(
            direct_members(DEFAULT_GROUP_FILTER, "CN=Engineering,DC=t"),
            "(&(objectClass=group)(memberOf=CN=Engineering,DC=t))"
        );
        assert_eq!(
            direct_members_of_any(DEFAULT_GROUP_FILTER, &["CN=A,DC=t", "CN=B,DC=t"]),
            "(&(objectClass=group)(|(memberOf=CN=A,DC=t)(memberOf=CN=B,DC=t)))"
        );
    }

    #[test]
    fn a_search_reads_the_logon_names_and_the_disabled_bit() {
        let q = UserQuery {
            search: "a*d title:Engineer".into(),
            enabled: Some(false),
            ..Default::default()
        };
        let f = user_filter("", &q);
        assert!(
            f.starts_with("(&(&(objectCategory=person)(objectClass=user))"),
            "{f}"
        );
        assert!(
            f.contains("(userAccountControl:1.2.840.113556.1.4.803:=2)"),
            "{f}"
        );
        assert!(f.contains("(sAMAccountName=*a\\2ad*)"), "{f}");
        assert!(f.contains("(userPrincipalName=*a\\2ad*)"), "{f}");
        assert!(f.contains("(title=Engineer)"), "{f}");
        let on = user_filter(
            "",
            &UserQuery {
                enabled: Some(true),
                ..Default::default()
            },
        );
        assert!(
            on.contains("(!(userAccountControl:1.2.840.113556.1.4.803:=2))"),
            "{on}"
        );
    }

    #[test]
    fn an_expiry_is_a_last_day_and_round_trips() {
        let v = expires_value("2027-01-31").unwrap_or_default();
        // 2027-02-01T00:00:00Z in 100 ns ticks since 1601.
        assert_eq!(v, "134459136000000000");
        let e = entry("CN=x,DC=t", &[("accountExpires", &[v.as_str()])]);
        assert_eq!(expires(&e), "2027-01-31");
        assert_eq!(expires_value("").unwrap_or_default(), i64::MAX.to_string());
        assert_eq!(
            expires(&entry("CN=x,DC=t", &[("accountExpires", &["0"])])),
            ""
        );
        assert!(expires_value("31/01/2027").is_err());
    }

    #[test]
    fn an_edit_becomes_domain_modifications_without_a_rename() {
        let e = dennis();
        let change = Change::default()
            .set("username", "dmr")
            .set("enabled", true)
            .set("requiredActions", json!([]))
            .set("accountExpires", "2027-01-31");
        let edit = user_mods(&e, &change).unwrap_or_default();
        assert_eq!(edit.rename, None, "the logon name is not the entry's name");
        assert!(
            edit.mods
                .contains(&ModOp::Replace("sAMAccountName".into(), vec!["dmr".into()]))
        );
        assert!(edit.mods.contains(&ModOp::Replace(
            "userAccountControl".into(),
            vec!["512".into()]
        )));
        assert!(
            edit.mods
                .contains(&ModOp::Replace("pwdLastSet".into(), vec!["-1".into()]))
        );
        assert!(edit.mods.contains(&ModOp::Replace(
            "accountExpires".into(),
            vec!["134459136000000000".into()]
        )));
        // Verified e-mail is Keycloak's; a foreign action is refused.
        assert!(user_mods(&e, &Change::default().set("emailVerified", true)).is_err());
        assert!(
            user_mods(
                &e,
                &Change::default().set("requiredActions", json!(["VERIFY_EMAIL"]))
            )
            .is_err()
        );
    }

    #[test]
    fn a_group_reads_its_scope_and_kind() {
        let g = |t: &str| entry("CN=G,DC=t", &[("cn", &["G"]), ("groupType", &[t])]);
        assert_eq!(group_type(&g("-2147483646")), ("Global", "Security"));
        assert_eq!(group_type(&g("-2147483644")), ("Domain Local", "Security"));
        assert_eq!(group_type(&g("-2147483640")), ("Universal", "Security"));
        assert_eq!(group_type(&g("8")), ("Universal", "Distribution"));
        assert_eq!(NEW_GROUP_TYPE, -2147483646);
        let read = group(&g("8"));
        assert_eq!(read.raw["groupScope"], json!("Universal"));
        assert_eq!(read.raw["groupKind"], json!("Distribution"));
        let edit = group_mods(&g("8"), &Change::default().set("name", "H")).unwrap_or_default();
        assert_eq!(edit.rename.as_deref(), Some("H"));
    }

    #[test]
    fn a_new_account_starts_disabled_with_its_principal_name() {
        assert_eq!(
            dns_domain("DC=ad,DC=hyperstack,DC=test"),
            "ad.hyperstack.test"
        );
        let a = new_user_attrs("joan", "Joan", "Clarke", "", "ad.hyperstack.test");
        let get = |k: &str| {
            a.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.join(","))
                .unwrap_or_default()
        };
        assert_eq!(get("userAccountControl"), "514");
        assert_eq!(get("userPrincipalName"), "joan@ad.hyperstack.test");
        assert_eq!(get("mail"), "", "an empty field is left out");
        assert_eq!(new_user_cn("joan", "Joan", "Clarke"), "Joan Clarke");
        assert_eq!(new_user_cn("svc", "", ""), "svc");
    }
}
