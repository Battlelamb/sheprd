//! The desktop vault's blocking half: opens the sealed store under the
//! metadata key, unlocks the vault key with an enrolled method, and runs
//! each action. Every method here touches disk or the keyring, so the
//! service calls it on a background worker, never on the UI thread.

use super::{
    error::{Error, Result},
    keys::{KeySource, Slot, decode_key, encode_key},
    sync_client::{LastSync, SyncClient, SyncState},
    unlockers::{PresenceAuthenticator, enroll_paired_phone},
};
use secrecy::{ExposeSecret as _, SecretString, zeroize::Zeroizing};
use sheprd_credentials::vault::{
    Absorbed, Entry, Envelope, Error as VaultError, KeyWrappers, Member, MetadataKey, NewEntry,
    Sender, UnlockMethod, VaultKey, VaultStore, XWingPublicKey,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

/// The file naming this computer in scopes when it is in no fleet.
const DEVICE: &str = "device";

/// What the vault shows while locked: no value, no key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    /// Every entry, its `sealed` field emptied.
    pub(crate) entries: Vec<Entry>,
    /// Names of Sheprd's own credentials waiting for an unlock.
    pub(crate) pending: Vec<String>,
    /// Every enrolled unlock method.
    pub(crate) methods: Vec<UnlockMethod>,
    /// This computer's id in scopes when it is in no fleet.
    pub(crate) device: String,
    /// What the sync state says, readable while locked; `None` before the
    /// first sync.
    pub(crate) sync: Option<SyncSummary>,
}

/// The sync state as Settings shows it while locked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SyncSummary {
    pub(crate) pending: usize,
    pub(crate) resync_required: bool,
    pub(crate) last: Option<LastSync>,
}

/// One vault directory, the source of its keys, and what confirms the
/// person is there before the vault key unwraps.
pub(crate) struct Backend {
    dir: PathBuf,
    keys: Box<dyn KeySource>,
    presence: Arc<dyn PresenceAuthenticator>,
    store_init: Mutex<()>,
    store: OnceLock<Arc<VaultStore>>,
    device: OnceLock<String>,
}

impl Backend {
    /// The vault in `dir`. Production passes
    /// [`super::unlockers::SystemPresence`]; tests pass a fixed answer.
    pub(crate) fn new(
        dir: PathBuf,
        keys: Box<dyn KeySource>,
        presence: Arc<dyn PresenceAuthenticator>,
    ) -> Self {
        Self {
            dir,
            keys,
            presence,
            store_init: Mutex::new(()),
            store: OnceLock::new(),
            device: OnceLock::new(),
        }
    }

    /// The vault under Sheprd's own config directory, never `~/.herdr`.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn default_dir() -> Result<PathBuf> {
        sheprd_client::local_path::config_dir()
            .map(|dir| dir.join("vault"))
            .map_err(|_| Error::NoDirectory)
    }

    #[cfg(test)]
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// The store, its metadata key made on first use. Serialized so two
    /// concurrent first calls never generate and save different metadata keys.
    pub(super) fn store(&self) -> Result<&Arc<VaultStore>> {
        if let Some(store) = self.store.get() {
            return Ok(store);
        }
        let _guard = self
            .store_init
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(store) = self.store.get() {
            return Ok(store);
        }
        let metadata = match self.keys.read(Slot::Metadata)? {
            Some(saved) => MetadataKey::from_bytes(decode_key(&saved)?),
            None => {
                let key = MetadataKey::generate()?;
                self.keys.write(Slot::Metadata, &encode_key(key.expose()))?;
                key
            }
        };
        let store = Arc::new(VaultStore::open(&self.dir, metadata)?);
        Ok(self.store.get_or_init(|| store))
    }

    #[cfg(not(test))]
    fn register_capture(&self, store: &Arc<VaultStore>, device_id: &str) {
        if store.recipient_public().ok().flatten().is_none() {
            return;
        }
        sheprd_credentials::vault::auto_capture::register_auto_capture(Some(
            sheprd_credentials::vault::auto_capture::AutoCaptureSink {
                store: Arc::clone(store),
                device_id: device_id.to_owned(),
            },
        ));
        sheprd_client::agent_manage::auth::register_api_key_capture(Some(Arc::new(
            sheprd_credentials::vault::auto_capture::capture_agent_api_key,
        )));
    }

    fn wrappers(&self) -> Result<KeyWrappers> {
        match self.keys.read(Slot::Wrappers)? {
            Some(json) => serde_json::from_str(json.expose_secret()).map_err(Error::Wrappers),
            None => Ok(KeyWrappers::default()),
        }
    }

    /// Lists the vault without unlocking it.
    pub(crate) fn snapshot(&self) -> Result<Snapshot> {
        let store = self.store()?;
        let mut entries = store.load()?.entries;
        for entry in &mut entries {
            entry.sealed.clear();
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let pending = store.pending()?.into_iter().map(|seal| seal.name).collect();
        let methods = self
            .wrappers()?
            .wrappers
            .into_iter()
            .map(|wrapped| wrapped.method)
            .collect();
        let device = self.device()?;
        #[cfg(not(test))]
        self.register_capture(store, &device);
        // A damaged state file shows as no sync yet; the next sync says why.
        let sync = SyncState::load(&self.dir, &self.metadata()?)
            .ok()
            .flatten()
            .map(|state| SyncSummary {
                pending: state.outbound.len(),
                resync_required: state.resync_required,
                last: state.last,
            });
        Ok(Snapshot {
            entries,
            pending,
            methods,
            device,
            sync,
        })
    }

    /// The metadata key, made with the store on first use.
    fn metadata(&self) -> Result<MetadataKey> {
        self.store()?;
        let saved = self.keys.read(Slot::Metadata)?.ok_or(Error::CorruptKey)?;
        Ok(MetadataKey::from_bytes(decode_key(&saved)?))
    }

    /// A sync session for `me`, with the vault key.
    pub(crate) fn sync_client(&self, key: &VaultKey, me: Member) -> Result<SyncClient> {
        SyncClient::open(Arc::clone(self.store()?), key.clone(), self.metadata()?, me)
    }

    /// Enrolls the phone `phone_id` to unlock this vault and keeps the
    /// request it will open, sealed to it, beside the vault.
    pub(crate) fn enroll_phone(
        &self,
        key: &VaultKey,
        me: &str,
        phone_id: &str,
        phone_public: &XWingPublicKey,
    ) -> Result<()> {
        let secret = self.store()?.ensure_recipient(key)?;
        let mut wrappers = self.wrappers()?;
        let request = enroll_paired_phone(
            &mut wrappers,
            key,
            &Sender {
                member_id: me,
                secret: &secret,
            },
            phone_id,
            phone_public,
        )?;
        let json = serde_json::to_vec(&request).map_err(Error::Wrappers)?;
        write_private(&self.dir, &self.phone_request_path(phone_id)?, &json)?;
        self.save_wrappers(&wrappers)
    }

    /// The request the enrolled phone `phone_id` opens to unlock.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn phone_request(&self, phone_id: &str) -> Result<Envelope> {
        let path = self.phone_request_path(phone_id)?;
        let bytes = std::fs::read(&path).map_err(|_| Error::NotEnrolled {
            device_id: phone_id.to_owned(),
        })?;
        serde_json::from_slice(&bytes).map_err(Error::Wrappers)
    }

    /// Removes `method`; the last one stays, or nothing would open the
    /// vault. False when it was not enrolled.
    pub(crate) fn remove_method(&self, method: &UnlockMethod) -> Result<bool> {
        let mut wrappers = self.wrappers()?;
        if wrappers.wrappers.len() == 1 && wrappers.wrappers[0].method == *method {
            return Err(Error::LastMethod);
        }
        if !wrappers.remove(method) {
            return Ok(false);
        }
        if let UnlockMethod::PairedPhone { device_id } = method {
            let path = self.phone_request_path(device_id)?;
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Error::Io(error)),
            }
        }
        self.save_wrappers(&wrappers)?;
        Ok(true)
    }

    fn save_wrappers(&self, wrappers: &KeyWrappers) -> Result<()> {
        let json = serde_json::to_string(wrappers).map_err(Error::Wrappers)?;
        self.keys.write(Slot::Wrappers, &SecretString::from(json))
    }

    fn phone_request_path(&self, phone_id: &str) -> Result<PathBuf> {
        if phone_id.is_empty()
            || phone_id.len() > 128
            || !phone_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(Error::NotEnrolled {
                device_id: phone_id.to_owned(),
            });
        }
        Ok(self.dir.join(format!("phone-unlock-{phone_id}.json")))
    }

    /// The vault key, once the presence authenticator confirmed the person
    /// is there: a click alone never unlocks. The first unlock of an empty
    /// vault makes the key and enrolls the platform keyring method.
    pub(crate) fn unlock(&self) -> Result<VaultKey> {
        let store = self.store()?;
        let mut wrappers = self.wrappers()?;
        let methods: Vec<UnlockMethod> = wrappers
            .wrappers
            .iter()
            .map(|wrapped| wrapped.method.clone())
            .collect();
        // Asked before any secret is read; a refusal reads nothing.
        let presence = self.presence.verify(&methods)?;
        if !presence.user_present {
            return Err(Error::PresenceDenied);
        }
        let method = UnlockMethod::PlatformKeyring;
        let key = if wrappers.wrappers.iter().any(|w| w.method == method) {
            let secret = self.keys.read(Slot::Unlock)?.ok_or(Error::KeyLost)?;
            let secret = decode_key(&secret)?;
            wrappers.unwrap(&method, secret.as_slice(), presence)?
        } else {
            if !wrappers.wrappers.is_empty() || !store.load()?.entries.is_empty() {
                return Err(Error::KeyLost);
            }
            let key = VaultKey::generate()?;
            let mut secret = Zeroizing::new([0; 32]);
            getrandom::fill(secret.as_mut_slice()).map_err(|_| Error::CorruptKey)?;
            wrappers.wrap(&key, method, secret.as_slice(), presence)?;
            let json = serde_json::to_string(&wrappers).map_err(Error::Wrappers)?;
            self.keys.write(Slot::Unlock, &encode_key(&secret))?;
            self.keys.write(Slot::Wrappers, &SecretString::from(json))?;
            key
        };
        store.ensure_recipient(&key)?;
        #[cfg(not(test))]
        if let Ok(device) = self.device() {
            self.register_capture(store, &device);
        }
        Ok(key)
    }

    /// Makes Sheprd's waiting credentials entries.
    pub(crate) fn absorb(&self, key: &VaultKey, now: u64) -> Result<Absorbed> {
        Ok(self.store()?.absorb_pending(key, now)?)
    }

    /// Adds `entry` (no `previous`) or updates the entry named `previous`,
    /// renaming it in place under its own id. Neither ever overwrites
    /// another entry: a name already taken fails with
    /// [`Error::DuplicateName`]. With no `value`, an edit keeps the value it
    /// had, sealed again with the new metadata.
    pub(crate) fn put(
        &self,
        key: &VaultKey,
        entry: NewEntry,
        value: Option<SecretString>,
        previous: Option<&str>,
        now: u64,
    ) -> Result<Entry> {
        let store = self.store()?;
        let value = match value {
            Some(value) => value,
            None => {
                let name = previous.unwrap_or(&entry.name);
                store.reveal(key, name)?.ok_or_else(|| Error::Missing {
                    name: name.to_owned(),
                })?
            }
        };
        let name = entry.name.clone();
        let duplicate = |error| match error {
            VaultError::DuplicateName { .. } => Error::DuplicateName { name: name.clone() },
            other => Error::Vault(other),
        };
        match previous {
            None => store.add(key, entry, &value, now).map_err(duplicate),
            Some(previous) if previous == entry.name => {
                store.put(key, entry, &value, now).map_err(duplicate)
            }
            Some(previous) => store
                .rename_and_put(key, previous, entry, &value, now)
                .map_err(duplicate)?
                .ok_or_else(|| Error::Missing {
                    name: previous.to_owned(),
                }),
        }
    }

    /// The value of `name`.
    pub(crate) fn reveal(&self, key: &VaultKey, name: &str) -> Result<SecretString> {
        self.store()?
            .reveal(key, name)?
            .ok_or_else(|| Error::Missing {
                name: name.to_owned(),
            })
    }

    /// The entry named `name`, value still sealed.
    pub(crate) fn find(&self, name: &str) -> Result<Option<Entry>> {
        Ok(self.store()?.find(name)?)
    }

    pub(crate) fn remove(&self, name: &str) -> Result<bool> {
        Ok(self.store()?.remove(name)?)
    }

    /// This computer's id for scopes when it is in no fleet, made once.
    /// Serialized so concurrent first snapshots never race writing `device-id`.
    fn device(&self) -> Result<String> {
        if let Some(id) = self.device.get() {
            return Ok(id.clone());
        }
        let _guard = self
            .store_init
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(id) = self.device.get() {
            return Ok(id.clone());
        }
        let path = self.dir.join(DEVICE);
        let id = match std::fs::read_to_string(&path) {
            Ok(id) if !id.trim().is_empty() => id.trim().to_owned(),
            Ok(_) => {
                let id = uuid::Uuid::new_v4().simple().to_string();
                write_private(&self.dir, &path, id.as_bytes())?;
                id
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let id = uuid::Uuid::new_v4().simple().to_string();
                write_private(&self.dir, &path, id.as_bytes())?;
                id
            }
            Err(error) => return Err(Error::Io(error)),
        };
        Ok(self.device.get_or_init(|| id).clone())
    }
}

/// Replaces `path` in `dir` through an owner-only temporary file.
pub(super) fn write_private(dir: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(Error::Io)?;
    file.write_all(bytes).map_err(Error::Io)?;
    file.as_file().sync_all().map_err(Error::Io)?;
    file.persist(path).map_err(|error| Error::Io(error.error))?;
    Ok(())
}
