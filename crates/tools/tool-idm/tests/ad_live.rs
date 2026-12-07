//! Active Directory mode against a live domain controller
//! (docs/tools/idm.md §4.12, FEAT-0118). Skipped unless `HS_AD` names one:
//!
//! ```text
//! HS_AD=ldaps://127.0.0.1:2636
//! HS_AD_PASSWORD=<Administrator's password>   # bench/.env AD_ADMIN_PASSWORD
//! ```
//!
//! The bench's Samba AD holds `dc=ad,dc=hyperstack,dc=test`, seeded by
//! `bench/seed/seed-ad.sh`: people under `OU=People` (dennis disabled, tim
//! must change his password, frances expires), groups under `OU=Groups`
//! (`Engineering` nests `Backend`, `Frontend` and grace; `All Staff` nests
//! `Engineering`, `Support` and tim). Its certificate is self-signed, so
//! the test does not verify it. Everything the test creates is named
//! `hstest-…` and removed at the end, and anything a crashed run left
//! behind is removed first.

use std::sync::Arc;
use std::time::Duration;

use secrecy::SecretString;
use tool_idm::audit::AuditContext;
use tool_idm::guarded::{Guarded, WriteGate};
use tool_idm::provider::ldap::{LdapConfig, LdapProvider, ad};
use tool_idm::provider::*;

const BASE: &str = "dc=ad,dc=hyperstack,dc=test";
const ADMIN: &str = "Administrator@ad.hyperstack.test";
const PEOPLE: &str = "OU=People,dc=ad,dc=hyperstack,dc=test";
const GROUPS: &str = "OU=Groups,dc=ad,dc=hyperstack,dc=test";
/// A password the test sets and then binds with.
const NEW_PASSWORD: &str = "Hstest-Ad-Pa55-Not-Kept";

type R<T> = std::result::Result<T, String>;

fn config(url: &str, user: &str, password: &str) -> LdapConfig {
    LdapConfig {
        url: url.into(),
        starttls: false,
        tls_verify: false,
        ca_file: String::new(),
        bind_dn: user.into(),
        password: Some(SecretString::from(password.to_string())),
        default_base: String::new(),
        users_base: PEOPLE.into(),
        groups_base: GROUPS.into(),
        user_filter: String::new(),
        group_filter: String::new(),
        page_size: 5,
        timeout: Duration::from_secs(15),
        ad: true,
    }
}

fn names<T>(rows: &[T], f: impl Fn(&T) -> &str) -> Vec<String> {
    rows.iter().map(|r| f(r).to_string()).collect()
}

fn s<T>(r: Result<T>) -> R<T> {
    r.map_err(|e| e.to_string())
}

async fn find(p: &LdapProvider, name: &str) -> R<UserRow> {
    let q = UserQuery {
        search: name.into(),
        exact: true,
        ..Default::default()
    };
    s(p.users(BASE, &q, Page::of(10)).await)?
        .rows
        .into_iter()
        .next()
        .ok_or_else(|| format!("no user {name}"))
}

async fn group_named(p: &LdapProvider, name: &str) -> R<Group> {
    s(p.groups(BASE, name, Page::of(50)).await)?
        .rows
        .into_iter()
        .find(|g| g.name == name)
        .ok_or_else(|| format!("no group {name}"))
}

/// Remove whatever an earlier run left.
async fn sweep(p: &LdapProvider) {
    let q = UserQuery {
        search: "hstest".into(),
        ..Default::default()
    };
    if let Ok(users) = p.users(BASE, &q, Page::of(200)).await {
        for u in users.rows {
            let _ = p.delete_user(BASE, &ObjRef::new(u.id, u.username)).await;
        }
    }
    if let Ok(groups) = p.groups(BASE, "hstest", Page::of(200)).await {
        for g in groups.rows {
            let _ = p.delete_group(BASE, &ObjRef::new(g.id, g.name)).await;
        }
    }
}

/// A password reset is refused before anything is sent when the
/// connection is not encrypted; no server is needed to see it.
#[test]
fn a_password_reset_is_refused_in_words_without_tls() -> R<()> {
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let p = LdapProvider::new(config("ldap://127.0.0.1:9", ADMIN, "unused"))?;
        let refused = p
            .reset_password(
                BASE,
                &ObjRef::new("CN=x,DC=t", "x"),
                SecretString::from(NEW_PASSWORD.to_string()),
                false,
            )
            .await;
        let Err(e) = refused else {
            return Err("a reset over plain ldap:// was not refused".into());
        };
        let said = e.to_string();
        assert!(said.contains("encrypted connection"), "{said}");
        assert!(!said.contains(NEW_PASSWORD), "{said}");
        Ok(())
    })
}

#[test]
fn ad_live_account_flags_passwords_and_nested_groups() -> R<()> {
    let (Ok(url), Ok(password)) = (std::env::var("HS_AD"), std::env::var("HS_AD_PASSWORD")) else {
        eprintln!("HS_AD / HS_AD_PASSWORD not set - skipped");
        return Ok(());
    };
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async move {
        let p = LdapProvider::new(config(&url, ADMIN, &password))?;
        let info = s(p.connect().await)?;
        assert!(
            info.product.contains("Active Directory"),
            "{}",
            info.product
        );
        let realms = s(p.realms().await)?;
        assert_eq!(realms.len(), 1, "only the domain: {realms:?}");
        assert!(realms[0].name.eq_ignore_ascii_case(BASE), "{realms:?}");
        let caps = p.capabilities();
        assert!(caps.writes && caps.directory && caps.active_directory);
        assert!(caps.account_flags());
        sweep(&p).await;

        // The seeded states: who is disabled, who must change, who expires.
        let dennis = find(&p, "dennis").await?;
        assert!(!dennis.enabled, "dennis is seeded disabled");
        assert!(find(&p, "ada").await?.enabled);
        let off = s(p
            .users(
                BASE,
                &UserQuery {
                    enabled: Some(false),
                    ..Default::default()
                },
                Page::of(50),
            )
            .await)?;
        assert!(
            names(&off.rows, |r| &r.username).contains(&"dennis".to_string()),
            "{:?}",
            names(&off.rows, |r| &r.username)
        );
        assert!(off.rows.iter().all(|r| !r.enabled));
        let tim = s(p.user(BASE, &find(&p, "tim").await?.id).await)?;
        assert_eq!(tim.required_actions, vec![ad::MUST_CHANGE.to_string()]);
        let frances = s(p.user(BASE, &find(&p, "frances").await?.id).await)?;
        assert_ne!(frances.raw["accountExpires"], "", "frances expires");
        let ada = s(p.user(BASE, &find(&p, "ada").await?.id).await)?;
        assert_eq!(ada.raw["accountExpires"], "", "ada never expires");
        assert!(!ada.attributes.contains_key("unicodePwd"));
        assert!(!ada.attributes.contains_key("userAccountControl"));

        // Nested membership: ada is in Backend, and through it in
        // Engineering and All Staff.
        let groups = s(p.user_groups(BASE, &ada.row.id, Page::of(50)).await)?;
        let inherited = |name: &str| {
            groups
                .rows
                .iter()
                .find(|g| g.name == name)
                .map(|g| g.raw.get("inherited").is_some())
        };
        assert_eq!(
            inherited("Backend"),
            Some(false),
            "{:?}",
            names(&groups.rows, |g| &g.name)
        );
        assert_eq!(inherited("Engineering"), Some(true));
        assert_eq!(inherited("All Staff"), Some(true));
        let engineering = group_named(&p, "Engineering").await?;
        assert_eq!(engineering.sub_group_count, Some(2), "Backend and Frontend");
        assert_eq!(group_named(&p, "Backend").await?.sub_group_count, Some(0));
        assert_eq!(engineering.raw["groupScope"], "Universal");
        assert_eq!(engineering.raw["groupKind"], "Security");
        let staff = group_named(&p, "All Staff").await?;
        assert_eq!(staff.raw["groupKind"], "Distribution");
        let children = s(p.group_children(BASE, &engineering.id, Page::of(50)).await)?;
        assert_eq!(names(&children.rows, |g| &g.name), ["Backend", "Frontend"]);
        let members = s(p.group_members(BASE, &engineering.id, Page::of(50)).await)?;
        assert_eq!(names(&members.rows, |r| &r.username), ["grace"]);

        // A new account starts disabled, with its principal name.
        let id = s(p
            .create_user(
                BASE,
                &NewUser {
                    username: "hstest-ad".into(),
                    email: "hstest-ad@hyperstack.test".into(),
                    ..Default::default()
                },
            )
            .await)?;
        let who = ObjRef::new(id.clone(), "hstest-ad");
        let made = s(p.user(BASE, &id).await)?;
        assert!(!made.row.enabled, "no password yet: disabled");
        assert_eq!(
            made.attributes.get("userPrincipalName"),
            Some(&vec!["hstest-ad@ad.hyperstack.test".to_string()])
        );

        // A password over LDAPS, then enabled: the account can bind.
        s(p.reset_password(
            BASE,
            &who,
            SecretString::from(NEW_PASSWORD.to_string()),
            false,
        )
        .await)?;
        s(p.set_user_enabled(BASE, &who, true).await)?;
        assert!(s(p.user(BASE, &id).await)?.row.enabled);
        let upn = "hstest-ad@ad.hyperstack.test";
        let as_user = LdapProvider::new(config(&url, upn, NEW_PASSWORD))?;
        s(as_user.connect().await)?;
        as_user.disconnect().await;

        // Disabled: the same bind is refused. Enabled again after.
        s(p.set_user_enabled(BASE, &who, false).await)?;
        let off = LdapProvider::new(config(&url, upn, NEW_PASSWORD))?;
        assert!(off.connect().await.is_err(), "a disabled account bound");
        s(p.set_user_enabled(BASE, &who, true).await)?;

        // Must change at next logon, an expiry, and both taken back.
        let change = Change::default()
            .set("requiredActions", serde_json::json!([ad::MUST_CHANGE]))
            .set("accountExpires", "2031-01-31")
            .set("firstName", "Test");
        s(p.update_user(BASE, &who, &change).await)?;
        let u = s(p.user(BASE, &id).await)?;
        assert_eq!(u.required_actions, vec![ad::MUST_CHANGE.to_string()]);
        assert_eq!(u.raw["accountExpires"], "2031-01-31");
        assert_eq!(u.row.first_name, "Test");
        let back = Change::default()
            .set("requiredActions", serde_json::json!([]))
            .set("accountExpires", "");
        s(p.update_user(BASE, &who, &back).await)?;
        let u = s(p.user(BASE, &id).await)?;
        assert!(u.required_actions.is_empty());
        assert_eq!(u.raw["accountExpires"], "");

        // Five wrong passwords lock the account (the seed's policy); the
        // page says so, and Unlock clears it.
        for _ in 0..6 {
            let wrong = LdapProvider::new(config(&url, upn, "Wrong-Pa55-Every-Time"))?;
            assert!(wrong.connect().await.is_err());
        }
        assert_eq!(
            s(p.user(BASE, &id).await)?.raw["locked"],
            true,
            "locked out"
        );
        s(p.unlock_user(BASE, &who).await)?;
        assert_eq!(s(p.user(BASE, &id).await)?.raw["locked"], false, "unlocked");
        let again = LdapProvider::new(config(&url, upn, NEW_PASSWORD))?;
        s(again.connect().await)?;
        again.disconnect().await;

        // Joining Backend puts the account in Engineering through it.
        let backend = group_named(&p, "Backend").await?;
        let backend_ref = ObjRef::new(backend.id.clone(), "Backend");
        s(p.join_group(BASE, &who, &backend_ref).await)?;
        let mine = s(p.user_groups(BASE, &id, Page::of(50)).await)?;
        assert!(
            mine.rows
                .iter()
                .any(|g| g.name == "Engineering" && g.raw.get("inherited").is_some()),
            "{:?}",
            names(&mine.rows, |g| &g.name)
        );
        s(p.leave_group(BASE, &who, &backend_ref).await)?;
        assert!(
            s(p.user_groups(BASE, &id, Page::of(50)).await)?
                .rows
                .is_empty()
        );

        // A new group is a global security group; a rename keeps it.
        let gid = s(p.create_group(BASE, None, "hstest-group").await)?;
        let g = s(p.group(BASE, &gid).await)?;
        assert_eq!(g.raw["groupScope"], "Global");
        assert_eq!(g.raw["groupKind"], "Security");
        s(p.update_group(
            BASE,
            &ObjRef::new(gid.clone(), "hstest-group"),
            &Change::default().set("name", "hstest-renamed"),
        )
        .await)?;
        let renamed = group_named(&p, "hstest-renamed").await?;
        s(
            p.delete_group(BASE, &ObjRef::new(renamed.id, "hstest-renamed"))
                .await,
        )?;

        // A read-only tab refuses before anything is sent.
        let guarded = Guarded::new(
            Arc::new(LdapProvider::new(config(&url, ADMIN, &password))?),
            WriteGate::new(true, false, ""),
            None,
            AuditContext {
                connection: "test".into(),
                server: url.clone(),
            },
        );
        let refused = guarded.unlock_user(BASE, &who).await;
        assert!(matches!(refused, Err(IdmError::ReadOnly(_))), "{refused:?}");

        s(p.delete_user(BASE, &who).await)?;
        assert!(matches!(
            p.user(BASE, &id).await,
            Err(IdmError::NotFound { .. })
        ));
        sweep(&p).await;
        p.disconnect().await;
        Ok(())
    })
}
