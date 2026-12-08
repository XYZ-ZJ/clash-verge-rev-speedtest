use crate::config::{decrypt_data, encrypt_data};
use crate::utils::dirs;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

const SECRET_FILE_NAME: &str = "mcp-secret.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SecretRecord {
    encrypted_key: String,
}

fn secret_file_path() -> Result<PathBuf> {
    Ok(dirs::preinit_app_data_dir()?.join(SECRET_FILE_NAME))
}

fn generate_raw_key() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).context("failed to generate random MCP key")?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("cv_mcp_{hex}"))
}

fn write_private_secret(path: &Path, key: &str) -> Result<()> {
    let parent = path.parent().context("MCP secret path has no parent")?;
    std::fs::create_dir_all(parent)?;
    let encrypted_key = encrypt_data(key).map_err(|err| anyhow::anyhow!("failed to encrypt MCP key: {err}"))?;
    let payload = serde_json::to_vec(&SecretRecord { encrypted_key })?;
    let mut rand_bytes = [0u8; 6];
    let _ = getrandom::fill(&mut rand_bytes);
    let suffix: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let tmp = path.with_extension(format!("json.tmp-{}-{suffix}", std::process::id()));

    #[cfg(windows)]
    let mut file = crate::core::owner_identity::create_private_current_user_file(&tmp)?;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true).mode(0o600);
        opts.open(&tmp)?
    };

    file.write_all(&payload)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path).context("failed to replace MCP secret file")?;
    Ok(())
}

fn read_private_secret(path: &Path) -> Result<String> {
    #[cfg(windows)]
    let mut file = crate::core::owner_identity::open_private_current_user_file(path)?;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).custom_flags(libc::O_NOFOLLOW);
        opts.open(path)?
    };
    let meta = file.metadata()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("MCP secret file is not an ordinary file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        if meta.uid() != unsafe { libc::geteuid() } || meta.permissions().mode() & 0o777 != 0o600 {
            bail!("MCP secret file permissions are invalid");
        }
    }
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let record: SecretRecord = serde_json::from_slice(&buf)?;
    decrypt_data(&record.encrypted_key).map_err(|err| anyhow::anyhow!("failed to decrypt MCP key: {err}"))
}

pub async fn load_key_if_exists() -> Result<Option<String>> {
    let path = secret_file_path()?;
    if !path.exists() {
        return Ok(None);
    }
    tokio::task::spawn_blocking(move || read_private_secret(&path))
        .await
        .context("MCP secret read task failed")?
        .map(Some)
}

pub async fn ensure_key_exists() -> Result<String> {
    match load_key_if_exists().await? {
        Some(existing) => Ok(existing),
        None => regenerate_key().await,
    }
}

pub async fn regenerate_key() -> Result<String> {
    let path = secret_file_path()?;
    let key = generate_raw_key()?;
    let key_clone = key.clone();
    tokio::task::spawn_blocking(move || write_private_secret(&path, &key_clone))
        .await
        .context("MCP secret write task failed")??;
    Ok(key)
}
