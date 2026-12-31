//! Each user's provider settings and API keys on the server (#1185; ADR 0013
//! §3, §5).
//!
//! [`UserSecrets`] is `app_core::secrets::SecretStore` for one user, kept in
//! their config folder (`u/<id>/cfg/`). It is envelope encryption, as cloud
//! key services describe it (<https://cloud.google.com/kms/docs/envelope-encryption>):
//!
//! * every slot the core writes (keys, active provider, models, effort) is one
//!   JSON map, sealed as a single AES-256-GCM message with the user's own
//!   **data key**, so no slot name, provider or length shows in the file and
//!   no slot can be moved to another: the whole map is authenticated at once;
//! * the data key is sealed with the server's **master key** (from the key
//!   file, [`MasterKeys`]) and stored beside the map with that key's id, so
//!   rotating the master key rewraps 32 bytes per user and never touches the
//!   map ([`rewrap_all`]);
//! * both seals carry the user id as associated data, so a file copied into
//!   another user's folder does not open.
//!
//! Nonces are 96 random bits from the OS (`ring::rand::SystemRandom`). NIST
//! SP 800-38D §8.3 bounds random nonces at 2^32 messages per key; a data key
//! seals once per save of one user's settings, and the master key once per
//! user and rotation, both far below it.
//!
//! Anything that cannot be opened (a wrong or retired master key, a file
//! edited or copied from another user) **fails closed**: reads report
//! "could not be read", and writes are refused rather than starting a fresh
//! file over keys that may still be recoverable. Nothing here logs, returns
//! or formats a stored value; the one log line on failure names the user and
//! the reason. At start, [`backend_for`] opens every user's data key
//! ([`check_keys`]) and refuses a key file that opens none of them, so a
//! host move or restore with the wrong file stops the start instead of
//! looking healthy until users read their settings.
//!
//! The hosted version fixes what the desktop lets a person choose (§5):
//! a provider's address (`save_base_url` is refused, a stored one is never
//! read), Ollama (its address would be the server's own `localhost`) and the
//! ChatGPT plan (§8). [`WEB_PROVIDERS`] are the providers offered.
//!
//! Known limit, accepted (security review, 2026-12-21): a user's file put
//! back to an older copy of their own still opens, as there is no version
//! counter. Only someone who can write the data volume can do it, and they
//! could delete the file anyway; it restores that user's own older settings
//! and crosses no users.
//!
//! `--dev-user` without a key file keeps the same map in clear in
//! `secrets.dev.json` ([`SecretsBackend::DevPlain`]), which ADR 0013 §5
//! allows for dev mode only; `edytlab-server` refuses it otherwise.

/// The server's key file: master keys by id, and the checks that refuse a start.
pub mod key_file;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ai::keychain::{KeychainError, Persistence};
use app_core::secrets::{SecretError, SecretStore};
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

pub use key_file::{KeyFileError, MasterKeys};

/// The sealed file in a user's config folder.
pub const SECRETS_FILE: &str = "secrets.json";

/// The dev-mode file, in clear.
pub const DEV_SECRETS_FILE: &str = "secrets.dev.json";

/// The providers the hosted version offers: every shipped one but Ollama and
/// the ChatGPT plan (ADR 0013 §5, §8).
pub const WEB_PROVIDERS: &[&str] = &[
    ai::provider::ANTHROPIC_ID,
    ai::provider::OPENROUTER_ID,
    ai::provider::OPENAI_ID,
    ai::provider::GROQ_ID,
    ai::provider::GEMINI_ID,
];

/// What a read that could not open the file says, to the user and the core.
pub const UNREADABLE: &str = "the keys saved on this server could not be read";

/// What a refused `save_base_url` says.
pub const BASE_URL_FIXED: &str = "a provider's address cannot be changed on the hosted version";

/// What a refused ChatGPT sign-in says.
pub const CHATGPT_NOT_OFFERED: &str = "the ChatGPT plan is not offered on the hosted version";

/// The longest secrets file read: a handful of keys is a few kilobytes.
const MAX_FILE_BYTES: u64 = 256 * 1024;

/// The most bytes one saved value (a key, a model id) may hold. Real keys are
/// a few hundred bytes; this keeps every slot together well under
/// [`MAX_FILE_BYTES`] once sealed and encoded.
const MAX_VALUE_BYTES: usize = 16 * 1024;

/// Bytes in a data key.
const DATA_KEY_BYTES: usize = 32;

/// The file's `format`, so nothing else is ever read as one.
const FORMAT: &str = "edytlab-secrets";
const DEV_FORMAT: &str = "edytlab-secrets-dev";
const VERSION: u32 = 1;

/// How the server keeps secrets, chosen once at start.
pub enum SecretsBackend {
    /// Sealed with the user's data key under these master keys.
    Sealed(MasterKeys),
    /// In clear, for `--dev-user` with no key file.
    DevPlain,
}

impl fmt::Debug for SecretsBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sealed(keys) => f.debug_tuple("Sealed").field(keys).finish(),
            Self::DevPlain => f.write_str("DevPlain"),
        }
    }
}

/// What the server shares between every user's store: the backend and, per
/// user, the lock that makes each read-change-write one step (per user, so
/// one user's stuck save never holds up another's).
#[derive(Debug)]
pub struct Secrets {
    backend: SecretsBackend,
    rng: SystemRandom,
    writing: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Secrets {
    /// Secrets kept by `backend`.
    pub fn new(backend: SecretsBackend) -> Self {
        Self {
            backend,
            rng: SystemRandom::new(),
            writing: Mutex::new(HashMap::new()),
        }
    }

    /// `user`'s write lock.
    fn lock_for(&self, user: &str) -> Arc<Mutex<()>> {
        let mut locks = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(locks.entry(user.to_owned()).or_default())
    }

    /// The store of the user whose config folder is `config_dir`.
    pub fn for_user(self: &Arc<Self>, user: &str, config_dir: PathBuf) -> UserSecrets {
        UserSecrets {
            secrets: Arc::clone(self),
            user: user.to_owned(),
            config_dir,
        }
    }

    fn file_name(&self) -> &'static str {
        match self.backend {
            SecretsBackend::Sealed(_) => SECRETS_FILE,
            SecretsBackend::DevPlain => DEV_SECRETS_FILE,
        }
    }
}

/// Why a user's file could not be opened. Never holds a value; shown to the
/// operator in a log line and `--rewrap-secrets`' report, and to the user
/// only as [`UNREADABLE`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    /// Reading the file failed.
    #[error("the file could not be read: {0}")]
    Io(String),
    /// It is not a secrets file of this version.
    #[error("the file is not a secrets file this server reads")]
    Format,
    /// The key that wrapped its data key is not in the key file.
    #[error("its data key was wrapped with key id {0:?}, which the key file does not hold")]
    UnknownKey(String),
    /// A seal did not open: a wrong key, an edit, or another user's file.
    #[error("it did not decrypt (a wrong master key, an edited file or another user's file)")]
    Decrypt,
}

/// One user's [`SecretStore`] (see the module docs).
pub struct UserSecrets {
    secrets: Arc<Secrets>,
    user: String,
    config_dir: PathBuf,
}

impl fmt::Debug for UserSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserSecrets")
            .field("user", &self.user)
            .field("config_dir", &self.config_dir)
            .finish_non_exhaustive()
    }
}

/// The slot names, the same as the desktop's (`ai::keychain`).
fn api_key_slot(provider: &str) -> String {
    format!("{provider}_api_key")
}
fn model_slot(provider: &str) -> String {
    format!("{provider}_model")
}
fn effort_slot(provider: &str) -> String {
    format!("{provider}_effort")
}
const ACTIVE_PROVIDER_SLOT: &str = "active_provider";

/// The decrypted map; wiped when dropped.
#[derive(Default)]
struct Slots(BTreeMap<String, String>);

impl Drop for Slots {
    fn drop(&mut self) {
        for value in self.0.values_mut() {
            value.zeroize();
        }
    }
}

/// The sealed file.
#[derive(Serialize, Deserialize)]
struct SealedFile {
    format: String,
    version: u32,
    /// The master key id that wrapped `data_key`.
    key_id: String,
    data_key: Sealed,
    slots: Sealed,
}

/// The dev file.
#[derive(Serialize, Deserialize)]
struct DevFile {
    format: String,
    version: u32,
    slots: BTreeMap<String, String>,
}

/// One AES-256-GCM message: its nonce and its ciphertext with the tag.
#[derive(Serialize, Deserialize)]
struct Sealed {
    nonce: String,
    ciphertext: String,
}

/// What the data key's seal is bound to.
fn data_key_aad(user: &str) -> Vec<u8> {
    [
        b"edytlab-secrets\0v1\0data-key\0".as_slice(),
        user.as_bytes(),
    ]
    .concat()
}

/// What the map's seal is bound to.
fn slots_aad(user: &str) -> Vec<u8> {
    [b"edytlab-secrets\0v1\0slots\0".as_slice(), user.as_bytes()].concat()
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn seal(rng: &SystemRandom, key: &LessSafeKey, aad: &[u8], plain: &[u8]) -> Result<Sealed, ()> {
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut nonce).map_err(drop)?;
    let mut buf = plain.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad),
        &mut buf,
    )
    .map_err(drop)?;
    Ok(Sealed {
        nonce: b64().encode(nonce),
        ciphertext: b64().encode(buf),
    })
}

fn open(key: &LessSafeKey, aad: &[u8], sealed: &Sealed) -> Result<Zeroizing<Vec<u8>>, OpenError> {
    let nonce: [u8; NONCE_LEN] = b64()
        .decode(&sealed.nonce)
        .ok()
        .and_then(|n| n.try_into().ok())
        .ok_or(OpenError::Format)?;
    let mut buf = Zeroizing::new(
        b64()
            .decode(&sealed.ciphertext)
            .map_err(|_| OpenError::Format)?,
    );
    let len = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut buf,
        )
        .map_err(|_| OpenError::Decrypt)?
        .len();
    buf.truncate(len);
    Ok(buf)
}

/// A data key as a sealing key.
fn data_key(bytes: &[u8]) -> Result<LessSafeKey, OpenError> {
    UnboundKey::new(&AES_256_GCM, bytes)
        .map(LessSafeKey::new)
        .map_err(|_| OpenError::Format)
}

/// An opened sealed file: the map, the data key that sealed it, and that
/// key's wrap as stored.
struct Opened {
    slots: Slots,
    data_key: Zeroizing<Vec<u8>>,
    key_id: String,
    wrapped: Sealed,
}

impl Secrets {
    fn open_sealed(
        &self,
        keys: &MasterKeys,
        user: &str,
        file: &SealedFile,
    ) -> Result<Opened, OpenError> {
        if file.format != FORMAT || file.version != VERSION {
            return Err(OpenError::Format);
        }
        let master = keys
            .get(&file.key_id)
            .ok_or_else(|| OpenError::UnknownKey(file.key_id.clone()))?;
        let dk = open(master, &data_key_aad(user), &file.data_key)?;
        if dk.len() != DATA_KEY_BYTES {
            return Err(OpenError::Format);
        }
        let plain = open(&data_key(&dk)?, &slots_aad(user), &file.slots)?;
        let map: BTreeMap<String, String> =
            serde_json::from_slice(&plain).map_err(|_| OpenError::Format)?;
        Ok(Opened {
            slots: Slots(map),
            data_key: dk,
            key_id: file.key_id.clone(),
            wrapped: Sealed {
                nonce: file.data_key.nonce.clone(),
                ciphertext: file.data_key.ciphertext.clone(),
            },
        })
    }

    /// Seals `slots` for `user` with the data key `opened` holds (a new one
    /// if `None`). The data key's stored wrap is kept while it is under the
    /// primary master key, so the master key seals once per user and
    /// rotation, not once per save; otherwise it is wrapped again with the
    /// primary.
    fn seal_file(
        &self,
        keys: &MasterKeys,
        user: &str,
        slots: &Slots,
        opened: Option<&Opened>,
    ) -> Result<SealedFile, ()> {
        let dk = match opened {
            Some(o) => Zeroizing::new(o.data_key.to_vec()),
            None => {
                let mut fresh = Zeroizing::new(vec![0u8; DATA_KEY_BYTES]);
                self.rng.fill(&mut fresh).map_err(drop)?;
                fresh
            }
        };
        let plain = Zeroizing::new(serde_json::to_vec(&slots.0).map_err(drop)?);
        let slots = seal(
            &self.rng,
            &data_key(&dk).map_err(drop)?,
            &slots_aad(user),
            &plain,
        )?;
        let data_key = match opened {
            Some(o) if o.key_id == keys.primary_id() => Sealed {
                nonce: o.wrapped.nonce.clone(),
                ciphertext: o.wrapped.ciphertext.clone(),
            },
            _ => seal(&self.rng, keys.primary(), &data_key_aad(user), &dk)?,
        };
        Ok(SealedFile {
            format: FORMAT.to_owned(),
            version: VERSION,
            key_id: keys.primary_id().to_owned(),
            data_key,
            slots,
        })
    }
}

/// Reads `path`, `None` if it does not exist. Only a regular file is read:
/// a link is not followed and a FIFO or device does not block the open
/// (`O_NOFOLLOW | O_NONBLOCK`), and the opened handle must be a file.
fn read_capped(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>, OpenError> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(OpenError::Io(e.to_string())),
    };
    let meta = file.metadata().map_err(|e| OpenError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(OpenError::Io("not a regular file".into()));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| OpenError::Io(e.to_string()))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(OpenError::Format);
    }
    Ok(Some(bytes))
}

/// Writes `bytes` to `path` whole or not at all: a temporary file beside it,
/// owner-only, synced, then renamed over it.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("no parent folder"))?;
    create_private_dir(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("secrets"),
        uuid::Uuid::new_v4()
    ));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        #[cfg(unix)]
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

impl UserSecrets {
    fn path(&self) -> PathBuf {
        self.config_dir.join(self.secrets.file_name())
    }

    /// The user's map, empty if they have no file yet, with what is needed
    /// to seal it again.
    fn load(&self) -> Result<(Slots, Option<Opened>), OpenError> {
        let Some(bytes) = read_capped(&self.path())? else {
            return Ok((Slots::default(), None));
        };
        match &self.secrets.backend {
            SecretsBackend::DevPlain => {
                let file: DevFile =
                    serde_json::from_slice(&bytes).map_err(|_| OpenError::Format)?;
                if file.format != DEV_FORMAT || file.version != VERSION {
                    return Err(OpenError::Format);
                }
                Ok((Slots(file.slots), None))
            }
            SecretsBackend::Sealed(keys) => {
                let file: SealedFile =
                    serde_json::from_slice(&bytes).map_err(|_| OpenError::Format)?;
                let mut opened = self.secrets.open_sealed(keys, &self.user, &file)?;
                let slots = std::mem::take(&mut opened.slots);
                Ok((slots, Some(opened)))
            }
        }
    }

    /// Writes `slots`, keeping the user's data key if they have one and
    /// wrapping it with the primary master key.
    fn store(&self, slots: &Slots, opened: Option<&Opened>) -> Result<(), SecretError> {
        let failed =
            |what: &str| SecretError::Failed(format!("the key could not be saved: {what}"));
        let bytes = Zeroizing::new(match &self.secrets.backend {
            SecretsBackend::DevPlain => serde_json::to_vec_pretty(&DevFile {
                format: DEV_FORMAT.to_owned(),
                version: VERSION,
                slots: slots.0.clone(),
            })
            .map_err(|_| failed("it could not be encoded"))?,
            SecretsBackend::Sealed(keys) => {
                let file = self
                    .secrets
                    .seal_file(keys, &self.user, slots, opened)
                    .map_err(|()| failed("it could not be encrypted"))?;
                serde_json::to_vec_pretty(&file).map_err(|_| failed("it could not be encoded"))?
            }
        });
        // Never a file `load` would refuse: the person could then neither
        // use nor replace their keys.
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(failed("it is too large"));
        }
        write_atomic(&self.path(), &bytes).map_err(|e| {
            tracing::warn!(user = %self.user, error = %e, "a user's secrets file could not be written");
            failed("the server could not write its file")
        })
    }

    /// Reads, lets `change` edit the map, and writes it back, as one step.
    /// Refused, writing nothing, when the file cannot be opened.
    fn update(
        &self,
        change: impl FnOnce(&mut BTreeMap<String, String>),
    ) -> Result<(), SecretError> {
        let lock = self.secrets.lock_for(&self.user);
        let _one_at_a_time = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut slots, opened) = self.load().map_err(|e| {
            self.note(&e);
            SecretError::Failed(UNREADABLE.to_owned())
        })?;
        change(&mut slots.0);
        self.store(&slots, opened.as_ref())
    }

    fn read(&self, slot: &str) -> Result<Option<String>, KeychainError> {
        let (slots, _) = self.load().map_err(|e| {
            self.note(&e);
            KeychainError::new(UNREADABLE)
        })?;
        Ok(slots.0.get(slot).cloned())
    }

    /// The operator's log line for a file that did not open: the user and
    /// why, never a value.
    fn note(&self, error: &OpenError) {
        tracing::warn!(user = %self.user, %error, "a user's secrets file could not be opened");
    }

    fn put(&self, slot: String, value: &str) -> Result<Persistence, SecretError> {
        if value.len() > MAX_VALUE_BYTES {
            return Err(SecretError::Failed(format!(
                "the value could not be saved: it is longer than {} KiB",
                MAX_VALUE_BYTES / 1024
            )));
        }
        self.update(|map| {
            if let Some(mut old) = map.insert(slot, value.to_owned()) {
                old.zeroize();
            }
        })?;
        Ok(Persistence::Durable)
    }

    fn remove(&self, slot: &str) -> Result<(), SecretError> {
        self.update(|map| {
            if let Some(mut old) = map.remove(slot) {
                old.zeroize();
            }
        })
    }
}

/// Refuses a provider the hosted version does not offer.
fn offered(provider: &str) -> Result<(), SecretError> {
    if WEB_PROVIDERS.contains(&provider) {
        Ok(())
    } else {
        Err(SecretError::Failed(format!(
            "{provider} is not offered on the hosted version"
        )))
    }
}

impl SecretStore for UserSecrets {
    fn save_api_key(&self, provider: &str, key: &str) -> Result<Persistence, SecretError> {
        offered(provider)?;
        self.put(api_key_slot(provider), key)
    }
    fn delete_api_key(&self, provider: &str) -> Result<(), SecretError> {
        self.remove(&api_key_slot(provider))
    }
    fn save_active_provider(&self, provider: &str) -> Result<Persistence, SecretError> {
        offered(provider)?;
        self.put(ACTIVE_PROVIDER_SLOT.to_owned(), provider)
    }
    fn save_base_url(&self, _: &str, _: &str) -> Result<Persistence, SecretError> {
        Err(SecretError::Failed(BASE_URL_FIXED.to_owned()))
    }
    /// Nothing is ever stored, which is the state asked for.
    fn delete_base_url(&self, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
    fn save_effort(&self, provider: &str, effort: ai::Effort) -> Result<Persistence, SecretError> {
        offered(provider)?;
        self.put(effort_slot(provider), effort.as_str())
    }
    fn delete_effort(&self, provider: &str) -> Result<(), SecretError> {
        self.remove(&effort_slot(provider))
    }
    fn save_model(&self, provider: &str, model: &str) -> Result<Persistence, SecretError> {
        offered(provider)?;
        self.put(model_slot(provider), model)
    }
    fn save_chatgpt_refresh_token(&self, _: &str) -> Result<Persistence, SecretError> {
        Err(SecretError::Failed(CHATGPT_NOT_OFFERED.to_owned()))
    }
    fn delete_chatgpt_refresh_token(&self) -> Result<(), SecretError> {
        Ok(())
    }

    fn load_api_key(&self, provider: &str) -> Option<String> {
        self.try_load_api_key(provider).ok().flatten()
    }
    fn load_base_url(&self, _: &str) -> Option<String> {
        None
    }
    fn load_effort(&self, provider: &str) -> Option<ai::Effort> {
        self.try_load_effort(provider).ok().flatten()
    }

    fn try_load_active_provider(&self) -> Result<Option<String>, KeychainError> {
        Ok(self
            .read(ACTIVE_PROVIDER_SLOT)?
            .filter(|p| WEB_PROVIDERS.contains(&p.as_str())))
    }
    fn try_load_api_key(&self, provider: &str) -> Result<Option<String>, KeychainError> {
        if !WEB_PROVIDERS.contains(&provider) {
            return Ok(None);
        }
        self.read(&api_key_slot(provider))
    }
    fn try_load_model(&self, provider: &str) -> Result<Option<String>, KeychainError> {
        self.read(&model_slot(provider))
    }
    fn try_load_base_url(&self, _: &str) -> Result<Option<String>, KeychainError> {
        Ok(None)
    }
    fn try_load_effort(&self, provider: &str) -> Result<Option<ai::Effort>, KeychainError> {
        Ok(self
            .read(&effort_slot(provider))?
            .and_then(|s| ai::Effort::parse(&s)))
    }
    fn try_load_chatgpt_refresh_token(&self) -> Result<Option<String>, KeychainError> {
        Ok(None)
    }

    fn persistence(&self) -> Persistence {
        Persistence::Durable
    }
}

/// The backend `edytlab-server` starts with, or why it must not start.
///
/// * A key file seals every user's file; it needs a data root, and is
///   refused when missing, open to others or inside the data root
///   ([`MasterKeys::load`]).
///   It is also refused while any user folder still holds a dev-mode file
///   in clear: the sealed store never reads it, so it would sit there.
/// * Without one, dev mode keeps the files in clear ([`SecretsBackend::DevPlain`])
///   and a server with real sign-in refuses to start: it would otherwise
///   accept keys it cannot protect.
/// * Dev mode with no data root has no config folders, so no store at all
///   (`Ok(None)`): saving a key is refused.
pub fn backend_for(
    dev_mode: bool,
    key_file: Option<&Path>,
    data_root: Option<&Path>,
) -> Result<Option<SecretsBackend>, String> {
    match (key_file, data_root) {
        (Some(_), None) => {
            Err("--secrets-key-file needs --data-root, where users' files live".into())
        }
        (Some(file), Some(root)) => {
            let keys = MasterKeys::load(file, Some(root)).map_err(|e| e.to_string())?;
            let left = dev_files_in(root);
            if !left.is_empty() {
                return Err(format!(
                    "{} user folder(s) still hold keys in clear from dev mode ({DEV_SECRETS_FILE}, \
                     first: {}); delete them before starting with a key file",
                    left.len(),
                    left[0].display()
                ));
            }
            let checked =
                check_keys(&keys, root).map_err(|e| format!("{}: {e}", root.display()))?;
            if checked.wrong_key_file() {
                let (user, why) = &checked.failed[0];
                return Err(format!(
                    "the key file opens none of the {} saved users' keys (first: user {user}: {why}); \
                     start with the key file they were sealed with",
                    checked.failed.len()
                ));
            }
            for (user, why) in &checked.failed {
                tracing::error!(%user, %why, "this user's saved API keys do not open with the key file");
            }
            Ok(Some(SecretsBackend::Sealed(keys)))
        }
        (None, _) if !dev_mode => Err(
            "users' API keys need --secrets-key-file <path>: a file outside the data volume, \
             owner-only (chmod 600), with a line `<key-id> <base64 of 32 random bytes>`"
                .into(),
        ),
        (None, Some(_)) => Ok(Some(SecretsBackend::DevPlain)),
        (None, None) => Ok(None),
    }
}

/// Every `u/<id>/cfg/secrets.dev.json` under `data_root`, sorted.
fn dev_files_in(data_root: &Path) -> Vec<PathBuf> {
    let Ok(users) = std::fs::read_dir(data_root.join("u")) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = users
        .filter_map(Result::ok)
        .map(|e| e.path().join("cfg").join(DEV_SECRETS_FILE))
        .filter(|p| p.symlink_metadata().is_ok())
        .collect();
    found.sort();
    found
}

/// What [`rewrap_all`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rewrapped {
    /// Users whose data key is now wrapped with the primary key.
    pub rewrapped: Vec<String>,
    /// Users whose data key already was.
    pub current: usize,
    /// Users whose file did not open, and why.
    pub failed: Vec<(String, OpenError)>,
}

/// Rewraps every user's data key under `data_root` (`u/<id>/cfg/`) with the
/// primary master key, the step that lets an old key leave the key file.
/// Only the 32-byte data key is opened and sealed again; the slots are left
/// as they are.
pub fn rewrap_all(keys: &MasterKeys, data_root: &Path) -> std::io::Result<Rewrapped> {
    let secrets = Secrets::new(SecretsBackend::DevPlain); // only its rng is used
    let mut report = Rewrapped::default();
    for (user, path) in user_files(data_root)? {
        match rewrap_one(&secrets, keys, &user, &path) {
            Ok(None) => {}
            Ok(Some(false)) => report.current += 1,
            Ok(Some(true)) => report.rewrapped.push(user),
            Err(e) => report.failed.push((user, e)),
        }
    }
    Ok(report)
}

/// Each user folder under `data_root` (`u/<id>/`), sorted, with the path its
/// sealed file would have (`cfg/secrets.json`).
fn user_files(data_root: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let users = match std::fs::read_dir(data_root.join("u")) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut users: Vec<String> = users
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    users.sort();
    Ok(users
        .into_iter()
        .map(|user| {
            let path = data_root
                .join("u")
                .join(&user)
                .join("cfg")
                .join(SECRETS_FILE);
            (user, path)
        })
        .collect())
}

/// What [`check_keys`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Checked {
    /// Users whose data key opened with the key file.
    pub opened: usize,
    /// Users whose file did not open, and why.
    pub failed: Vec<(String, OpenError)>,
}

impl Checked {
    /// Whether the key file opens none of the saved files and at least one
    /// failed for a key reason: the key file is not the one they were sealed
    /// with (a host move or a restore with the wrong file), as opposed to one
    /// damaged file.
    pub fn wrong_key_file(&self) -> bool {
        self.opened == 0
            && self
                .failed
                .iter()
                .any(|(_, e)| matches!(e, OpenError::Decrypt | OpenError::UnknownKey(_)))
    }
}

/// Opens every user's data key under `data_root` with `keys`, at start, so a
/// wrong key file is found before any user is (only the 32-byte data key is
/// opened; the slots are not).
pub fn check_keys(keys: &MasterKeys, data_root: &Path) -> std::io::Result<Checked> {
    let mut report = Checked::default();
    for (user, path) in user_files(data_root)? {
        match open_data_key(keys, &user, &path) {
            Ok(None) => {}
            Ok(Some(())) => report.opened += 1,
            Err(e) => report.failed.push((user, e)),
        }
    }
    Ok(report)
}

/// `None` for a user with no file; whether its data key opens otherwise.
fn open_data_key(keys: &MasterKeys, user: &str, path: &Path) -> Result<Option<()>, OpenError> {
    let Some(bytes) = read_capped(path)? else {
        return Ok(None);
    };
    let file: SealedFile = serde_json::from_slice(&bytes).map_err(|_| OpenError::Format)?;
    if file.format != FORMAT || file.version != VERSION {
        return Err(OpenError::Format);
    }
    let master = keys
        .get(&file.key_id)
        .ok_or_else(|| OpenError::UnknownKey(file.key_id.clone()))?;
    open(master, &data_key_aad(user), &file.data_key)?;
    Ok(Some(()))
}

/// `None` for a user with no file, `Some(rewrapped?)` otherwise.
fn rewrap_one(
    secrets: &Secrets,
    keys: &MasterKeys,
    user: &str,
    path: &Path,
) -> Result<Option<bool>, OpenError> {
    let Some(bytes) = read_capped(path)? else {
        return Ok(None);
    };
    let mut file: SealedFile = serde_json::from_slice(&bytes).map_err(|_| OpenError::Format)?;
    if file.format != FORMAT || file.version != VERSION {
        return Err(OpenError::Format);
    }
    if file.key_id == keys.primary_id() {
        return Ok(Some(false));
    }
    let master = keys
        .get(&file.key_id)
        .ok_or_else(|| OpenError::UnknownKey(file.key_id.clone()))?;
    let aad = data_key_aad(user);
    let dk = open(master, &aad, &file.data_key)?;
    // The data key must still open the slots before the old wrap is dropped.
    open(&data_key(&dk)?, &slots_aad(user), &file.slots)?;
    file.data_key =
        seal(&secrets.rng, keys.primary(), &aad, &dk).map_err(|()| OpenError::Decrypt)?;
    file.key_id = keys.primary_id().to_owned();
    let out = Zeroizing::new(serde_json::to_vec_pretty(&file).map_err(|_| OpenError::Format)?);
    write_atomic(path, &out).map_err(|e| OpenError::Io(e.to_string()))?;
    Ok(Some(true))
}

#[cfg(test)]
mod tests;
