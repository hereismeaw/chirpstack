//! Encryption of mioty End Point keys at rest (envelope encryption).
//!
//! ```text
//! master key   file on the server (mioty.master_key_file), 32 bytes hex
//!   └ data key table mioty_data_key, wrapped by the master key
//!       └ End Point keys   mioty_device.{network,application,session}_key
//! ```
//!
//! A sealed value is `0x01 | data key id (u32 BE) | nonce (12) | ciphertext
//! (16) | tag (16)`, 49 bytes, AES-256-GCM. The associated data binds the value
//! to its End Point and column, so values cannot be moved between devices or
//! columns. Unsealed values (16 bytes, or empty for "no key") are still read,
//! for databases created before encryption was enabled.
//!
//! Rotating the master key re-wraps the data keys only; rotating the data key
//! re-encrypts every End Point key. Key material is never logged.
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock, RwLock};
use std::time::Duration;

use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use lrwn::EUI64;
use sha2::{Digest, Sha256};
use tracing::{error, info, warn};
use zeroize::Zeroizing;

use crate::config;
use crate::storage::mioty_key::{self, DataKey};

pub const SEALED_LEN: usize = 49;
const VERSION: u8 = 1;
const NONCE_LEN: usize = 12;
const WRAP_AAD: &[u8] = b"chirpstack-mioty-data-key";
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug)]
pub enum Column {
    Network = 1,
    Application = 2,
    Session = 3,
}

type Key = Zeroizing<[u8; 32]>;

#[derive(Clone)]
struct Master {
    key: Key,
    fingerprint: [u8; 8],
}

impl Master {
    fn new(key: [u8; 32]) -> Self {
        Master {
            fingerprint: fingerprint(&key),
            key: Zeroizing::new(key),
        }
    }
}

struct State {
    file: PathBuf,
    master: Master,
    data: HashMap<i32, Key>,
    active: i32,
}

static STATE: LazyLock<RwLock<Option<State>>> = LazyLock::new(|| RwLock::new(None));
static ROTATE: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));
static REFRESH_TASK: OnceLock<()> = OnceLock::new();

fn fingerprint(key: &[u8; 32]) -> [u8; 8] {
    let digest = Sha256::new()
        .chain_update(b"chirpstack-mioty-master-key")
        .chain_update(key)
        .finalize();
    let mut out = [0; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

fn encrypt(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> Result<Vec<u8>> {
    let nonce: [u8; NONCE_LEN] = rand::random();
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| anyhow!("invalid key length"))?;
    let ct = cipher
        .encrypt(&nonce.into(), Payload { msg, aad })
        .map_err(|_| anyhow!("encryption failed"))?;
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn decrypt(key: &[u8; 32], aad: &[u8], data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    anyhow::ensure!(data.len() > NONCE_LEN, "encrypted value is truncated");
    let (nonce, ct) = data.split_at(NONCE_LEN);
    let nonce: [u8; NONCE_LEN] = nonce.try_into()?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| anyhow!("invalid key length"))?;
    cipher
        .decrypt(&nonce.into(), Payload { msg: ct, aad })
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("authentication of the encrypted value failed"))
}

fn wrap_aad(id: i32) -> Vec<u8> {
    [WRAP_AAD, &id.to_be_bytes()].concat()
}

fn wrap(master: &Master, id: i32, key: &[u8; 32]) -> Result<Vec<u8>> {
    encrypt(&master.key, &wrap_aad(id), key)
}

fn unwrap(master: &Master, row: &DataKey) -> Result<Key> {
    let plain = decrypt(&master.key, &wrap_aad(row.id), &row.wrapped_key)
        .with_context(|| format!("unwrap mioty data key {}", row.id))?;
    let key: [u8; 32] = plain
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("mioty data key {} has an invalid length", row.id))?;
    Ok(Zeroizing::new(key))
}

fn value_aad(eui: EUI64, column: Column) -> [u8; 14] {
    let mut aad = [0; 14];
    aad[..5].copy_from_slice(b"mioty");
    aad[5..13].copy_from_slice(&eui.to_be_bytes());
    aad[13] = column as u8;
    aad
}

/// Whether the stored column value is sealed (otherwise it is a plain key).
pub fn is_sealed(stored: &[u8]) -> bool {
    stored.len() == SEALED_LEN && stored[0] == VERSION
}

/// The data key a sealed value was encrypted with.
pub fn sealed_key_id(stored: &[u8]) -> Option<i32> {
    is_sealed(stored).then(|| i32::from_be_bytes(stored[1..5].try_into().unwrap()))
}

fn seal_with(id: i32, key: &[u8; 32], eui: EUI64, column: Column, plain: &[u8]) -> Result<Vec<u8>> {
    anyhow::ensure!(plain.len() == 16, "mioty keys must contain 16 bytes");
    let mut out = Vec::with_capacity(SEALED_LEN);
    out.push(VERSION);
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&encrypt(key, &value_aad(eui, column), plain)?);
    debug_assert_eq!(out.len(), SEALED_LEN);
    Ok(out)
}

fn open_with(
    keys: &HashMap<i32, Key>,
    eui: EUI64,
    column: Column,
    stored: &[u8],
) -> Result<Option<Vec<u8>>> {
    let Some(id) = sealed_key_id(stored) else {
        return Ok(Some(stored.to_vec()));
    };
    let Some(key) = keys.get(&id) else {
        return Ok(None);
    };
    let plain = decrypt(key, &value_aad(eui, column), &stored[5..])
        .with_context(|| format!("decrypt mioty {column:?} key of {eui}"))?;
    Ok(Some(plain.to_vec()))
}

fn read_state<T>(f: impl FnOnce(Option<&State>) -> T) -> T {
    f(STATE.read().unwrap_or_else(|e| e.into_inner()).as_ref())
}

fn write_state<T>(f: impl FnOnce(&mut Option<State>) -> T) -> T {
    f(&mut STATE.write().unwrap_or_else(|e| e.into_inner()))
}

/// Whether End Point keys are encrypted when written.
pub fn enabled() -> bool {
    read_state(|s| s.is_some())
}

/// Seal a key for storage with the active data key. Empty input (no key)
/// stays empty. Without a master key the value is stored unencrypted.
pub fn seal(eui: EUI64, column: Column, plain: &[u8]) -> Result<Vec<u8>> {
    if plain.is_empty() {
        return Ok(Vec::new());
    }
    read_state(|s| match s {
        None => Ok(plain.to_vec()),
        Some(s) => {
            let key = s
                .data
                .get(&s.active)
                .context("active mioty data key is not loaded")?;
            seal_with(s.active, key, eui, column, plain)
        }
    })
}

/// Open a stored value with the data keys known to this instance. Use inside
/// database transactions, where loading new data keys could need another
/// connection.
pub fn open_cached(eui: EUI64, column: Column, stored: &[u8]) -> Result<Vec<u8>> {
    if !is_sealed(stored) {
        return Ok(stored.to_vec());
    }
    read_state(|s| {
        let s = s.context(
            "mioty End Point keys are encrypted but mioty.master_key_file is not configured",
        )?;
        open_with(&s.data, eui, column, stored)?.with_context(|| {
            format!(
                "mioty data key {} is not loaded",
                sealed_key_id(stored).unwrap_or_default()
            )
        })
    })
}

/// Open a stored value, loading data keys created by other server instances
/// when needed.
pub async fn open(eui: EUI64, column: Column, stored: &[u8]) -> Result<Vec<u8>> {
    if !is_sealed(stored) || !enabled() {
        return open_cached(eui, column, stored);
    }
    let known = read_state(|s| {
        s.map(|s| open_with(&s.data, eui, column, stored))
            .transpose()
            .map(Option::flatten)
    })?;
    if let Some(plain) = known {
        return Ok(plain);
    }
    refresh().await?;
    open_cached(eui, column, stored)
}

fn read_master(path: &Path) -> Result<Option<Master>> {
    let content = match std::fs::read_to_string(path) {
        Ok(v) => Zeroizing::new(v),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let bytes = Zeroizing::new(
        hex::decode(content.trim())
            .with_context(|| format!("{} must contain a HEX encoded key", path.display()))?,
    );
    let key: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
        anyhow!(
            "{} must contain 32 bytes (64 HEX characters)",
            path.display()
        )
    })?;
    Ok(Some(Master::new(key)))
}

fn write_master(path: &Path, master: &Master) -> Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(path)
        .with_context(|| format!("write {}", path.display()))?;
    let content = Zeroizing::new(format!("{}\n", hex::encode(*master.key)));
    f.write_all(content.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Load unknown data keys. A master key rotated by another instance is
/// picked up from the key file (or from `<file>.new` left by an interrupted
/// rotation).
fn apply(state: &mut State, rows: &[DataKey]) -> Result<()> {
    if rows
        .iter()
        .any(|r| r.master_key_fingerprint != state.master.fingerprint)
    {
        let matches = |m: &Master| {
            rows.iter()
                .all(|r| r.master_key_fingerprint == m.fingerprint)
        };
        let pending = sibling(&state.file, ".new");
        if let Some(m) = read_master(&state.file)?.filter(matches) {
            info!(fingerprint = %hex::encode(m.fingerprint), "Loaded rotated mioty master key");
            state.master = m;
        } else if let Some(m) = read_master(&pending)?.filter(matches) {
            // A rotation committed the database but was interrupted before
            // the key file was replaced.
            if state.file.exists() {
                std::fs::copy(&state.file, sibling(&state.file, &backup_suffix()))?;
            }
            std::fs::rename(&pending, &state.file)?;
            warn!(fingerprint = %hex::encode(m.fingerprint), "Completed an interrupted mioty master key rotation");
            state.master = m;
        } else {
            return Err(anyhow!(
                "the mioty data keys are wrapped by another master key than {} (fingerprint {}); restore the master key file from backup",
                state.file.display(),
                hex::encode(state.master.fingerprint)
            ));
        }
    }
    for row in rows {
        if !state.data.contains_key(&row.id) {
            state.data.insert(row.id, unwrap(&state.master, row)?);
        }
    }
    if let Some(active) = rows.iter().find(|r| r.active) {
        state.active = active.id;
    }
    Ok(())
}

/// Reload the data keys from the database.
pub async fn refresh() -> Result<()> {
    if !enabled() {
        return Ok(());
    }
    let rows = mioty_key::list().await?;
    write_state(|s| match s {
        Some(s) => apply(s, &rows),
        None => Ok(()),
    })
}

fn backup_suffix() -> String {
    format!(".{}.bak", Utc::now().format("%Y%m%dT%H%M%S%.3fZ"))
}

fn new_data_key(master: &Master, id: i32, active: bool) -> Result<(DataKey, Key)> {
    let key = Zeroizing::new(rand::random::<[u8; 32]>());
    Ok((
        DataKey {
            id,
            wrapped_key: wrap(master, id, &key)?,
            master_key_fingerprint: master.fingerprint.to_vec(),
            active,
            created_at: Utc::now(),
        },
        key,
    ))
}

/// Configure encryption at startup and encrypt keys still stored in plain.
pub async fn setup(conf: &config::Mioty) -> Result<()> {
    let rows = mioty_key::list().await?;
    if conf.master_key_file.is_empty() {
        write_state(|s| *s = None);
        if !rows.is_empty() {
            return Err(anyhow!(
                "the database holds encrypted mioty End Point keys; configure mioty.master_key_file"
            ));
        }
        warn!(
            "mioty.master_key_file is not configured, mioty End Point keys are stored unencrypted"
        );
        return Ok(());
    }

    let file = PathBuf::from(&conf.master_key_file);
    let master = match read_master(&file)? {
        Some(m) => m,
        None if rows.is_empty() => {
            let m = Master::new(rand::random());
            write_master(&file, &m)?;
            warn!(
                file = %file.display(),
                fingerprint = %hex::encode(m.fingerprint),
                "Generated a new mioty master key, back up this file: without it the mioty End Point keys cannot be recovered"
            );
            m
        }
        None => match read_master(&sibling(&file, ".new"))? {
            // A rotation was interrupted before the key file was replaced;
            // apply() verifies it against the database below.
            Some(m) => {
                std::fs::rename(sibling(&file, ".new"), &file)?;
                warn!(fingerprint = %hex::encode(m.fingerprint), "Completed an interrupted mioty master key rotation");
                m
            }
            None => {
                return Err(anyhow!(
                    "mioty master key file {} does not exist but the database holds encrypted keys; restore it from backup",
                    file.display()
                ));
            }
        },
    };

    let mut state = State {
        file,
        master,
        data: HashMap::new(),
        active: 0,
    };
    apply(&mut state, &rows)?;
    if !rows.iter().any(|r| r.active) {
        let id = rows.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        let (row, _) = new_data_key(&state.master, id, true)?;
        // Another instance may create it first; load whatever won.
        mioty_key::create_first(&row).await?;
        apply(&mut state, &mioty_key::list().await?)?;
    }
    anyhow::ensure!(state.active != 0, "no active mioty data key");
    let fingerprint = hex::encode(state.master.fingerprint);
    let active = state.active;
    write_state(|s| *s = Some(state));

    let sealed = crate::storage::mioty::seal_plaintext_keys().await?;
    if sealed != 0 {
        info!(
            count = sealed,
            "Encrypted mioty End Point keys stored unencrypted"
        );
    }
    info!(%fingerprint, data_key_id = active, "mioty End Point key encryption enabled");

    if REFRESH_TASK.set(()).is_ok() {
        tokio::spawn(async {
            let mut interval = tokio::time::interval(REFRESH_INTERVAL);
            loop {
                interval.tick().await;
                if let Err(e) = refresh().await {
                    error!(error = %format!("{e:#}"), "Refresh mioty data keys error");
                }
            }
        });
    }
    Ok(())
}

#[derive(Debug, Default, PartialEq)]
pub struct Status {
    pub enabled: bool,
    pub master_key_file: String,
    pub master_key_fingerprint: String,
    pub active_data_key_id: i32,
    pub active_data_key_created_at: Option<DateTime<Utc>>,
    pub data_key_count: usize,
}

pub async fn status() -> Result<Status> {
    if !enabled() {
        return Ok(Status::default());
    }
    refresh().await?;
    let rows = mioty_key::list().await?;
    Ok(read_state(|s| {
        let Some(s) = s else {
            return Status::default();
        };
        Status {
            enabled: true,
            master_key_file: s.file.display().to_string(),
            master_key_fingerprint: hex::encode(s.master.fingerprint),
            active_data_key_id: s.active,
            active_data_key_created_at: rows
                .iter()
                .find(|r| r.id == s.active)
                .map(|r| r.created_at),
            data_key_count: rows.len(),
        }
    }))
}

fn require_enabled() -> Result<()> {
    anyhow::ensure!(
        enabled(),
        "mioty key encryption is disabled (mioty.master_key_file is not configured)"
    );
    Ok(())
}

/// Export the master key for an offline backup: (HEX key, fingerprint).
pub fn export_master() -> Result<(Zeroizing<String>, String)> {
    require_enabled()?;
    read_state(|s| {
        let s = s.context("mioty key encryption is disabled")?;
        Ok((
            Zeroizing::new(hex::encode(*s.master.key)),
            hex::encode(s.master.fingerprint),
        ))
    })
}

/// Replace the master key. The data keys are re-wrapped in one transaction;
/// the previous key file is kept as `<file>.<time>.bak`. Returns the new
/// fingerprint and the backup path.
pub async fn rotate_master() -> Result<(String, String)> {
    require_enabled()?;
    let _guard = ROTATE.lock().await;
    refresh().await?;
    let (file, old) = read_state(|s| {
        let s = s.context("mioty key encryption is disabled")?;
        anyhow::Ok((s.file.clone(), s.master.clone()))
    })?;
    let new = Master::new(rand::random());
    let pending = sibling(&file, ".new");
    // The new key is durable before the database references it.
    write_master(&pending, &new)?;
    let res = mioty_key::rewrap(&old.fingerprint, &|row| {
        let key = unwrap(&old, row)?;
        Ok((wrap(&new, row.id, &key)?, new.fingerprint.to_vec()))
    })
    .await;
    if let Err(e) = res {
        let _ = std::fs::remove_file(&pending);
        return Err(e.into());
    }
    let backup = sibling(&file, &backup_suffix());
    if file.exists() {
        std::fs::copy(&file, &backup)
            .with_context(|| format!("back up {} to {}", file.display(), backup.display()))?;
    }
    std::fs::rename(&pending, &file).with_context(|| {
        format!(
            "replace {} (the new key is in {})",
            file.display(),
            pending.display()
        )
    })?;
    let fingerprint = hex::encode(new.fingerprint);
    write_state(|s| {
        if let Some(s) = s {
            s.master = new;
        }
    });
    warn!(
        %fingerprint,
        backup = %backup.display(),
        "Rotated the mioty master key; copy the new key file to every server instance and update your backups"
    );
    Ok((fingerprint, backup.display().to_string()))
}

/// Create a new active data key and re-encrypt every End Point key with it.
/// Returns the new data key ID and the number of End Points.
pub async fn rotate_data_key() -> Result<(i32, usize)> {
    require_enabled()?;
    let _guard = ROTATE.lock().await;
    refresh().await?;
    let (master, keys, previous) = read_state(|s| {
        let s = s.context("mioty key encryption is disabled")?;
        anyhow::Ok((s.master.clone(), s.data.clone(), s.active))
    })?;
    let id = keys.keys().copied().max().unwrap_or(0) + 1;
    let (row, key) = new_data_key(&master, id, true)?;
    let count = crate::storage::mioty::reseal_all_keys(&row, previous, &|eui, column, stored| {
        let plain = open_with(&keys, eui, column, stored)?.with_context(|| {
            format!(
                "mioty data key {} is not loaded; retry",
                sealed_key_id(stored).unwrap_or_default()
            )
        })?;
        if plain.is_empty() {
            return Ok(plain);
        }
        seal_with(id, &key, eui, column, &plain)
    })
    .await?;
    write_state(|s| {
        if let Some(s) = s {
            s.data.insert(id, key);
            s.active = id;
        }
    });
    info!(
        data_key_id = id,
        end_points = count,
        "Rotated the mioty data key"
    );
    Ok((id, count))
}

/// Disable encryption for tests that use the default configuration.
#[cfg(test)]
pub fn reset() {
    write_state(|s| *s = None);
}

#[cfg(test)]
pub mod test {
    use super::*;

    #[test]
    fn seal_open_round_trip_and_binding() {
        let mut keys = HashMap::new();
        keys.insert(7, Zeroizing::new([9u8; 32]));
        let eui = EUI64::from_be_bytes([1; 8]);
        let plain = [3u8; 16];
        let sealed = seal_with(7, &keys[&7], eui, Column::Network, &plain).unwrap();
        assert_eq!(sealed.len(), SEALED_LEN);
        assert_eq!(sealed_key_id(&sealed), Some(7));
        assert!(!sealed.windows(16).any(|w| w == plain));
        assert_eq!(
            open_with(&keys, eui, Column::Network, &sealed).unwrap(),
            Some(plain.to_vec())
        );
        // Random nonce: sealing twice differs.
        assert_ne!(
            sealed,
            seal_with(7, &keys[&7], eui, Column::Network, &plain).unwrap()
        );
        // Bound to column and End Point.
        assert!(open_with(&keys, eui, Column::Session, &sealed).is_err());
        let other = EUI64::from_be_bytes([2; 8]);
        assert!(open_with(&keys, other, Column::Network, &sealed).is_err());
        // Tampering is detected.
        let mut bad = sealed.clone();
        bad[20] ^= 1;
        assert!(open_with(&keys, eui, Column::Network, &bad).is_err());
        // Unknown data key and unsealed values.
        assert_eq!(
            open_with(&HashMap::new(), eui, Column::Network, &sealed).unwrap(),
            None
        );
        assert_eq!(
            open_with(&HashMap::new(), eui, Column::Network, &plain).unwrap(),
            Some(plain.to_vec())
        );
        assert!(seal_with(7, &keys[&7], eui, Column::Network, &[1; 15]).is_err());
    }

    #[test]
    fn wrap_is_bound_to_master_and_id() {
        let master = Master::new([1; 32]);
        let other = Master::new([2; 32]);
        assert_ne!(master.fingerprint, other.fingerprint);
        let (row, key) = new_data_key(&master, 3, true).unwrap();
        assert_eq!(*unwrap(&master, &row).unwrap(), *key);
        assert!(unwrap(&other, &row).is_err());
        let moved = DataKey { id: 4, ..row };
        assert!(unwrap(&master, &moved).is_err());
    }

    #[test]
    fn master_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("cs-mioty-key-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("master.key");
        assert!(read_master(&path).unwrap().is_none());
        let m = Master::new([5; 32]);
        write_master(&path, &m).unwrap();
        assert_eq!(
            read_master(&path).unwrap().unwrap().fingerprint,
            m.fingerprint
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(&path, "zz").unwrap();
        assert!(read_master(&path).is_err());
        std::fs::write(&path, "00").unwrap();
        assert!(read_master(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
