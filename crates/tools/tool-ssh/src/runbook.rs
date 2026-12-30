//! Command steps of a runbook (docs/tools/scratchpad.md §7).
//!
//! What a shell line does cannot be told from its text, so every one is a
//! write here: it is asked about with its host, and refused on a read-only
//! profile or in a protected environment.

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::runbook::{Answer, Ready, Runner, Step, refusal};

pub struct Shell;

impl Runner for Shell {
    fn langs(&self) -> &'static [&'static str] {
        &["bash", "sh", "shell"]
    }

    fn handles(&self, kind: &str) -> bool {
        kind == "ssh"
    }

    fn ready(
        &self,
        s: &Services,
        step: &Step,
        on: Option<&ConnectionProfile>,
    ) -> Result<Ready, String> {
        let c = on.ok_or_else(|| s.t("runbook-names-none"))?;
        let line = line_for(s, &step.code, c)?;
        let audit = s.audit_scope("ssh", &c.id);
        let program = program(&line);
        if let Some(why) = refusal(s, on) {
            audit.refused("run", &program, "", &why);
            return Err(why);
        }
        let (tunnels, id, i18n) = (s.tunnels.clone(), c.id.clone(), s.i18n.clone());
        Ok(Ready {
            ask: Some(line.clone()),
            stops: true,
            run: Box::new(move |cancel| {
                Box::pin(async move {
                    let answer = tunnels.exec(&id, &line, None);
                    let did = tokio::select! {
                        r = answer => r
                            .map_err(|e| e.to_string())
                            .and_then(|r| r.map_err(|e| e.to_string())),
                        () = cancel.cancelled() => Err(i18n.t("runbook-stopped")),
                    };
                    let recorded = match &did {
                        Ok(o) if o.status != 0 => Err(format!("exit status {}", o.status)),
                        Ok(_) => Ok(()),
                        Err(e) => Err(e.clone()),
                    };
                    audit.done("run", &program, "", &recorded);
                    let out = did?;
                    let mut text = out.stdout;
                    if !out.stderr.trim().is_empty() {
                        if !text.is_empty() && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        text.push_str(&out.stderr);
                    }
                    Ok(Answer {
                        summary: i18n.t_args("runbook-exit", &[("code", &out.status.to_string())]),
                        text,
                        failed: out.status != 0,
                        ..Default::default()
                    })
                })
            }),
        })
    }
}

/// `code` with its variables filled in for `c`.
pub(crate) fn line_for(s: &Services, code: &str, c: &ConnectionProfile) -> Result<String, String> {
    let line = s
        .environments
        .read()
        .substitute(code, c.environment.as_deref(), &[])
        .map_err(|m| {
            s.i18n
                .t_args("runbook-missing-vars", &[("names", &m.join(", "))])
        })?;
    // A command line is seen by every user of the host and kept in its
    // logs: no secret goes on one.
    if line.contains("secret:") {
        return Err(s.t("runbook-secret-in-command"));
    }
    Ok(line)
}

/// What the audit log says ran: the program, never its arguments, which
/// may hold a password.
pub(crate) fn program(line: &str) -> String {
    let words = line.split_whitespace();
    // `PGPASSWORD=… psql`: an assignment before the program is a value.
    let mut words = words.filter(|w| !w.contains('='));
    match words.next() {
        Some("sudo") => match words.next().filter(|w| !w.starts_with('-')) {
            Some(w) => format!("sudo {w}"),
            None => "sudo".into(),
        },
        Some(w) => w.into(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_gets_the_program_only() {
        assert_eq!(program("systemctl restart shop"), "systemctl");
        assert_eq!(program("PGPASSWORD=zq7 psql -c 'x'"), "psql");
        assert_eq!(program("sudo systemctl stop x"), "sudo systemctl");
        assert_eq!(program("sudo -u zq7 x"), "sudo");
    }
}
