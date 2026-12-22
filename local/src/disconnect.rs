//! Taking one account off this computer: its files first, its stored token
//! last, so a removal that fails leaves the account usable and can be tried
//! again. The desktop app and `prmarmot-cli auth logout` both go through here.
//! Settings, themes and every other account stay; revoking access at the
//! provider is the person's own step.

use std::path::Path;

use prmarmot_core::attention::SnapshotNamespace;

use crate::account_files::{self, Kept};
use crate::auth::{StoreError, StoredAuth, TokenStore};

/// The stored token to remove: its store, and the name it is kept under
/// ([`crate::config::AuthSettings::token_namespace`]).
#[derive(Clone, Copy)]
pub struct StoredToken<'a> {
    pub store: &'a dyn TokenStore,
    pub key: &'a str,
}

/// Why the account is still here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotRemoved {
    /// These files stayed; the token was not touched.
    Files(Vec<Kept>),
    /// The files are gone, the token stayed.
    Token(StoreError),
}

impl NotRemoved {
    /// What stayed and why, a line each.
    pub fn lines(&self) -> Vec<String> {
        match self {
            Self::Files(kept) => kept.iter().map(Kept::to_string).collect(),
            Self::Token(error) => vec![error.to_string()],
        }
    }
}

/// Remove `account`'s files, then `token`. No account means nobody could say
/// whose token it is: only the token goes, and the caller has to say that the
/// files stayed. No token means there is none of ours: the login belongs to
/// the GitHub CLI or the environment.
///
/// After a success the account's writes are dropped until
/// [`account_files::revive`]; after a failure it can write as before.
pub fn disconnect(
    account: Option<&SnapshotNamespace>,
    token: Option<StoredToken<'_>>,
) -> Result<(), NotRemoved> {
    disconnect_in(&crate::config::state_root(), account, token)
}

fn disconnect_in(
    root: &Path,
    account: Option<&SnapshotNamespace>,
    token: Option<StoredToken<'_>>,
) -> Result<(), NotRemoved> {
    if let Some(account) = account {
        account_files::remove_in(root, account).map_err(NotRemoved::Files)?;
    }
    if let Some(token) = token {
        if let Err(error) = token.store.delete(token.key) {
            if let Some(account) = account {
                account_files::revive_in(root, account);
            }
            return Err(NotRemoved::Token(error));
        }
    }
    Ok(())
}

/// Whose files go with a stored token that is not the login in use: its own
/// account's, and never the live one's. None when they are the same account,
/// or when either is unknown and so could be the other.
pub fn unused_token_account(
    stored: &StoredAuth,
    state_host: &str,
    live: Option<&SnapshotNamespace>,
) -> Option<SnapshotNamespace> {
    let account = SnapshotNamespace::new(state_host, stored.login.as_deref()?);
    (!account_files::same_account(&account, live?)).then_some(account)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// A store in memory that can refuse to delete.
    #[derive(Default)]
    struct Store {
        token: Mutex<Option<StoredAuth>>,
        stuck: bool,
    }

    impl TokenStore for Store {
        fn load(&self, _: &str) -> Result<Option<StoredAuth>, StoreError> {
            Ok(self.token.lock().unwrap().clone())
        }
        fn save(&self, auth: &StoredAuth) -> Result<(), StoreError> {
            *self.token.lock().unwrap() = Some(auth.clone());
            Ok(())
        }
        fn delete(&self, _: &str) -> Result<(), StoreError> {
            if self.stuck {
                return Err(StoreError("the token store is locked".into()));
            }
            *self.token.lock().unwrap() = None;
            Ok(())
        }
        fn describe(&self) -> String {
            "memory".into()
        }
    }

    fn token(login: &str) -> StoredAuth {
        StoredAuth::pat("github.com", "ghp_fixture").with_login(login)
    }

    fn store(login: &str, stuck: bool) -> Store {
        Store {
            token: Mutex::new(Some(token(login))),
            stuck,
        }
    }

    fn root(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("prmarmot-disconnect-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn files_go_first_and_the_token_last() {
        let root = root("order");
        let octo = SnapshotNamespace::new("github.com", "octo-order");
        let file = root.join("attention-github.com-octo-order.json");
        let reading = root.join("reading-github.com-octo-order.json");
        let key = "github.com";

        // A file that cannot go keeps the token, and the account can write.
        fs::create_dir(&reading).unwrap();
        let held = store("octo-order", false);
        let kept =
            disconnect_in(&root, Some(&octo), Some(StoredToken { store: &held, key })).unwrap_err();
        assert!(matches!(&kept, NotRemoved::Files(kept) if kept[0].path == reading));
        assert!(kept.lines()[0].contains("reading-github.com-octo-order.json"));
        assert!(held.load(key).unwrap().is_some());
        fs::remove_dir(&reading).unwrap();

        // A token that cannot go: the files went, and it can write again.
        fs::write(&file, "{}").unwrap();
        let stuck = store("octo-order", true);
        assert_eq!(
            disconnect_in(&root, Some(&octo), Some(StoredToken { store: &stuck, key })),
            Err(NotRemoved::Token(
                "the token store is locked".to_owned().into()
            ))
        );
        assert!(!file.exists());
        assert!(account_files::write(&file, b"{}").unwrap());

        disconnect_in(&root, Some(&octo), Some(StoredToken { store: &held, key })).unwrap();
        assert!(!file.exists() && held.load(key).unwrap().is_none());
        assert!(!account_files::write(&file, b"{}").unwrap());

        // Nobody knows whose token it is: only the token goes.
        account_files::revive_in(&root, &octo);
        fs::write(&file, "{}").unwrap();
        let unnamed = store("octo-order", false);
        disconnect_in(
            &root,
            None,
            Some(StoredToken {
                store: &unnamed,
                key,
            }),
        )
        .unwrap();
        assert!(file.exists() && unnamed.load(key).unwrap().is_none());
        // The GitHub CLI's login: only the files do.
        disconnect_in(&root, Some(&octo), None).unwrap();
        assert!(!file.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unused_token_never_takes_the_live_accounts_files() {
        let account = |login| SnapshotNamespace::new("github.com", login);
        let octo = account("octo");
        let unused = |stored: &StoredAuth, live| unused_token_account(stored, "github.com", live);
        assert_eq!(unused(&token("hubot"), Some(&octo)), Some(account("hubot")));
        assert_eq!(unused(&token("Octo"), Some(&octo)), None);
        assert_eq!(
            unused(&token("hubot"), None),
            None,
            "it may be the live one"
        );
        let unnamed = StoredAuth::pat("github.com", "ghp_fixture");
        assert_eq!(unused(&unnamed, Some(&octo)), None);
    }
}
