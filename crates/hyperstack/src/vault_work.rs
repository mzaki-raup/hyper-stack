//! A master password worked on off the UI thread (BUG-0084).
//!
//! Creating, unlocking and re-keying the vault each derive a key with
//! Argon2id - 64 MiB and three passes, most of a second on a fast machine
//! and several on a slow one - and read or write the vault file. That ran
//! inside the dialog's own frame, so the window stood still from the click
//! on Unlock until the key was there. The step runs on the blocking pool
//! now; the dialog stays up, says what it is waiting for, and asks here on
//! every frame whether the answer has come.

use std::sync::Arc;

use hs_core::runtime::{AppRuntime, Offload};
use hs_core::secrets::{SecretError, SecretStore};
use secrecy::SecretString;

/// What is done with the password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// A new vault with this master password.
    Create,
    Unlock,
    /// The open vault re-encrypted under this password.
    ChangeMaster,
}

/// One step under way.
pub(crate) struct VaultWork {
    pub step: Step,
    work: Offload<Result<(), SecretError>>,
}

impl VaultWork {
    /// Start `step` with `master` and come straight back.
    pub fn start(
        runtime: &AppRuntime,
        secrets: Arc<dyn SecretStore>,
        step: Step,
        master: SecretString,
    ) -> Self {
        let work = runtime.offload(move || match step {
            Step::Create => secrets.initialize(&master),
            Step::Unlock => secrets.unlock(&master),
            Step::ChangeMaster => secrets.change_master(&master),
        });
        Self { step, work }
    }

    /// The step's answer, once; `None` while it is still running.
    pub fn finished(&self) -> Option<Result<(), SecretError>> {
        self.work.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_core::runtime::NoopWaker;
    use hs_core::secrets::SecretRef;
    use parking_lot::Mutex;
    use secrecy::ExposeSecret;
    use std::sync::mpsc;

    /// A store whose key derivation takes as long as the test says: each
    /// step waits for a go before it answers.
    struct Slow {
        go: Mutex<mpsc::Receiver<()>>,
        seen: Mutex<Vec<String>>,
    }

    impl Slow {
        fn step(&self, what: &str, master: &SecretString) -> Result<(), SecretError> {
            self.go.lock().recv().expect("released");
            self.seen.lock().push(what.to_string());
            if master.expose_secret() == "right" {
                Ok(())
            } else {
                Err(SecretError::BadPassword)
            }
        }
    }

    impl SecretStore for Slow {
        fn is_locked(&self) -> bool {
            true
        }
        fn exists(&self) -> bool {
            true
        }
        fn unlock(&self, master: &SecretString) -> Result<(), SecretError> {
            self.step("unlock", master)
        }
        fn lock(&self) {}
        fn get(&self, r: &SecretRef) -> Result<SecretString, SecretError> {
            Err(SecretError::NotFound(r.0.clone()))
        }
        fn set(&self, _: &SecretRef, _: &str, _: &SecretString) -> Result<(), SecretError> {
            Err(SecretError::Locked)
        }
        fn delete(&self, _: &SecretRef) -> Result<(), SecretError> {
            Err(SecretError::Locked)
        }
        fn list(&self) -> Result<Vec<(SecretRef, String)>, SecretError> {
            Err(SecretError::Locked)
        }
        fn initialize(&self, master: &SecretString) -> Result<(), SecretError> {
            self.step("create", master)
        }
        fn change_master(&self, master: &SecretString) -> Result<(), SecretError> {
            self.step("change", master)
        }
    }

    fn wait(work: &VaultWork) -> Result<(), SecretError> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if let Some(done) = work.finished() {
                return done;
            }
            assert!(std::time::Instant::now() < deadline, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// The frame that hands the password over gets control back while the
    /// key is still being derived: `start` returns and `finished` says
    /// "not yet" for as long as the store is working, then gives the
    /// store's own answer - for each of the three steps, and a wrong
    /// password as the error it is.
    #[test]
    fn a_step_is_started_and_answered_without_waiting_for_the_key() {
        let rt = AppRuntime::new(Arc::new(NoopWaker)).expect("runtime");
        let (go, wait_for_go) = mpsc::channel();
        let store = Arc::new(Slow {
            go: Mutex::new(wait_for_go),
            seen: Mutex::new(Vec::new()),
        });
        for (step, password, ok) in [
            (Step::Unlock, "right", true),
            (Step::Unlock, "wrong", false),
            (Step::Create, "right", true),
            (Step::ChangeMaster, "right", true),
        ] {
            let work = VaultWork::start(
                &rt,
                store.clone(),
                step,
                SecretString::from(password.to_string()),
            );
            // Back already, and the store has not answered: it cannot
            // have, it is waiting for the go.
            assert!(work.finished().is_none(), "{step:?}");
            assert_eq!(work.step, step);
            go.send(()).expect("the store is waiting");
            let done = wait(&work);
            assert_eq!(done.is_ok(), ok, "{step:?} with {password}");
            if !ok {
                assert!(matches!(done, Err(SecretError::BadPassword)));
            }
        }
        assert_eq!(
            *store.seen.lock(),
            ["unlock", "unlock", "create", "change"],
            "each step reached its own call on the store"
        );
    }
}
