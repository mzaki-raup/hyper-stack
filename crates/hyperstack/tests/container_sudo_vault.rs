//! FEAT-0177: a container connection's sudo password goes into the vault
//! with the connection's other secrets, the profile keeps only its
//! `secret:<ulid>`, and the lines the engine runs over SSH never hold it.
//! After the save no file under the data folder holds it in clear (the
//! rule in `.claude/rules/security.md`).

use std::path::Path;

use hs_container::{ContainerFields, Engine, Transport};
use hs_core::secrets::{KdfParams, SecretRef, SecretStore, VaultStore};
use secrecy::{ExposeSecret, SecretString};

const PASSWORD: &str = "sudo-pw-5b1e8d-ULTRA-SECRET-value-0177";

fn files_under(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn the_sudo_password_lives_in_the_vault_and_nowhere_else() {
    let dir = tempfile::tempdir().unwrap();
    let vault = VaultStore::new(&dir.path().join("vault.bin"), KdfParams::FAST);
    vault
        .initialize(&SecretString::from("master".to_string()))
        .unwrap();

    // What the connection form holds before Save: the typed password.
    let mut f = ContainerFields {
        transport: Transport::Ssh,
        tunnel_ssh: "ssh-web01".into(),
        sudo: true,
        sudo_password: PASSWORD.into(),
        ..Default::default()
    };
    // What Save does with every field the type lists as secret.
    for (label, value) in f.secret_fields() {
        if value.is_empty() {
            continue;
        }
        let r = vault
            .create(
                &format!("docker on web01: {label}"),
                &SecretString::from(value.clone()),
            )
            .unwrap();
        *value = r.to_string_ref();
    }
    assert!(
        f.sudo_password.starts_with("secret:"),
        "{}",
        f.sudo_password
    );

    let mut table = toml::Table::new();
    f.write_into(&mut table);
    let file = dir.path().join("connections.toml");
    std::fs::write(&file, toml::to_string(&table).unwrap()).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("sudo = true"), "{text}");
    assert!(text.contains("sudo_password = \"secret:"), "{text}");

    // The engine's lines carry the reference to the runner, never the
    // value, and the log line starts sudo reading its input.
    let back = ContainerFields::from_table(&table);
    let engine = Engine::new("docker", back);
    let inv = engine.list_containers();
    assert_eq!(inv.sudo.secret(), Some(f.sudo_password.as_str()));
    let lines = [
        inv.to_line(),
        engine.follow_logs_line("abc", 100),
        engine.exec_shell_line("abc", ""),
    ];
    for line in &lines {
        assert!(!line.contains(PASSWORD), "{line}");
    }
    std::fs::write(dir.path().join("lines.txt"), lines.join("\n")).unwrap();

    let mut files = Vec::new();
    files_under(dir.path(), &mut files);
    assert!(files.len() >= 3, "{files:?}");
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        assert!(
            !bytes
                .windows(PASSWORD.len())
                .any(|w| w == PASSWORD.as_bytes()),
            "{} holds the sudo password in clear",
            path.display()
        );
    }

    // The reference reads back through the unlocked vault (what the SSH
    // runner sends to sudo), and a locked vault refuses.
    let r = SecretRef::parse(&f.sudo_password).unwrap();
    assert_eq!(vault.get(&r).unwrap().expose_secret(), PASSWORD);
    vault.lock();
    assert!(vault.get(&r).is_err());
}
