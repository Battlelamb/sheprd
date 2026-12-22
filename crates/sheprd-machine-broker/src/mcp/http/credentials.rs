//! The VM endpoint uses one store. Only a foreground Mac helper may also
//! select saved keys, by ID and scope, for this particular sharing window.
#[cfg(any(target_os = "macos", test))]
use crate::Error;
use crate::{Result, TokenStore, TokenSummary};
use std::{collections::HashMap, sync::Arc, time::Instant};

pub(super) struct Credentials {
    primary: Arc<TokenStore>,
    saved: Option<Saved>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Store {
    Temporary,
    View,
    Control,
}

struct Saved {
    view: TokenStore,
    control: TokenStore,
    // No new credentials can silently join a running sharing window.
    approved: HashMap<String, Store>,
    temporary_until: Instant,
}

impl Credentials {
    pub(super) fn single(primary: Arc<TokenStore>) -> Self {
        Self {
            primary,
            saved: None,
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn host(temp: &std::path::Path, args: &[String]) -> Result<(Self, Vec<String>)> {
        let mut credentials = Self::single(Arc::new(TokenStore::new(temp)));
        let [flag, dir, grants @ ..] = args else {
            return Err(Error::InvalidRequest("missing host grants".into()));
        };
        if flag != "--saved" || !(1..=8).contains(&grants.len()) {
            return Err(Error::InvalidRequest("invalid host grants".into()));
        }
        let dir = std::path::Path::new(dir);
        let mut controllers = Vec::new();
        let mut approved = HashMap::new();
        for grant in grants {
            let Some((scope, id)) = grant.split_once(':') else {
                return Err(Error::InvalidRequest("missing host grant scope".into()));
            };
            if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::InvalidRequest("invalid host grant ID".into()));
            }
            let store = match scope {
                "temporary-view" | "temporary-control" => Store::Temporary,
                "control" => Store::Control,
                "view" => Store::View,
                _ => return Err(Error::InvalidRequest("unknown host grant scope".into())),
            };
            if approved.insert(id.to_owned(), store).is_some() {
                return Err(Error::InvalidRequest("duplicate host grant".into()));
            }
            if matches!(scope, "control" | "temporary-control") {
                controllers.push(id.to_owned());
            }
        }
        credentials.saved = Some(Saved {
            view: TokenStore::new(dir.join("view.json")),
            control: TokenStore::new(dir.join("control.json")),
            approved,
            temporary_until: Instant::now() + std::time::Duration::from_secs(3600),
        });
        Ok((credentials, controllers))
    }

    pub(super) fn verify(&self, raw: &str) -> Result<Option<TokenSummary>> {
        let Some(saved) = &self.saved else {
            return self.primary.verify(raw);
        };
        if Instant::now() < saved.temporary_until
            && let Some(token) = self.primary.verify(raw)?
            && saved.approved.get(&token.id) == Some(&Store::Temporary)
        {
            return Ok(Some(token));
        }
        for (scope, store) in [(Store::View, &saved.view), (Store::Control, &saved.control)] {
            if let Some(token) = store.verify(raw)?
                && saved.approved.get(&token.id) == Some(&scope)
            {
                return Ok(Some(token));
            }
        }
        Ok(None)
    }

    pub(super) fn is_active(&self, id: &str) -> Result<bool> {
        if let Some(saved) = &self.saved {
            match saved.approved.get(id) {
                Some(Store::Control) => return saved.control.is_active(id),
                Some(Store::View) => return saved.view.is_active(id),
                Some(Store::Temporary) if Instant::now() < saved.temporary_until => {}
                _ => return Ok(false),
            }
        }
        self.primary.is_active(id)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sheprd_machine_broker_client::protocol::OwnerKind;

    #[test]
    fn only_selected_saved_keys_survive_expiry_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path().join("temporary.json");
        let control = TokenStore::new(dir.path().join("control.json"));
        let view = TokenStore::new(dir.path().join("view.json"));
        let (agent, key) = control.create("Moltis", OwnerKind::Agent).unwrap();
        let (viewer, view_key) = view.create("Observer", OwnerKind::Agent).unwrap();
        let (short, short_key) = TokenStore::new(&temp)
            .create("One hour", OwnerKind::Agent)
            .unwrap();
        let args = [
            "--saved".into(),
            dir.path().display().to_string(),
            format!("control:{}", agent.id),
            format!("view:{}", viewer.id),
            format!("temporary-view:{}", short.id),
        ];
        let mut duplicate = args.clone();
        duplicate[4] = format!("temporary-control:{}", viewer.id);
        assert!(Credentials::host(&temp, &duplicate).is_err());
        let (mut window, ids) = Credentials::host(&temp, &args).unwrap();
        assert_eq!(ids, vec![agent.id.clone()]);
        assert!(window.verify(&short_key).unwrap().is_some());
        let (_, late) = control.create("Late", OwnerKind::Agent).unwrap();
        assert!(window.verify(&late).unwrap().is_none());
        window.saved.as_mut().unwrap().temporary_until = Instant::now();
        assert!(!window.is_active(&short.id).unwrap());
        assert!(window.verify(&short_key).unwrap().is_none());
        assert!(window.verify(&view_key).unwrap().is_some());
        assert!(window.verify(&key).unwrap().is_some());
        let (next, _) = Credentials::host(&dir.path().join("fresh.json"), &args).unwrap();
        assert!(next.verify(&key).unwrap().is_some());
        assert!(next.verify(&short_key).unwrap().is_none());
        let mut wrong = args.clone();
        wrong[3] = format!("control:{}", viewer.id);
        assert!(
            Credentials::host(&temp, &wrong)
                .unwrap()
                .0
                .verify(&view_key)
                .unwrap()
                .is_none()
        );
        control.revoke(&agent.id).unwrap();
        assert!(!next.is_active(&agent.id).unwrap());
        assert!(window.verify(&key).unwrap().is_none());
        assert!(next.verify(&key).unwrap().is_none());
    }
}
