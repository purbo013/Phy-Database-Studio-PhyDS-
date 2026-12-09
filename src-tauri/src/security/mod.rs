use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use hmac::Hmac;
use pbkdf2::pbkdf2;
use rand::RngCore;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::error::{AppError, AppResult, ErrorCategory};

const SERVICE_NAME: &str = "com.phyds.studio";
/// Pre-rename identifiers; secrets stored under them are migrated lazily on first read.
const LEGACY_SERVICE_NAME: &str = "com.dbeditor.workbench";

#[derive(Debug, Clone, Copy)]
pub enum SecretKind {
    DbPassword,
    SshPassword,
    SshPassphrase,
    JumpSecret,
    HttpTunnelSecret,
    VpnSecret,
    VpnConfigText,
}

impl SecretKind {
    pub fn key_suffix(&self) -> &'static str {
        match self {
            Self::DbPassword => "db_password",
            Self::SshPassword => "ssh_password",
            Self::SshPassphrase => "ssh_passphrase",
            Self::JumpSecret => "jump_secret",
            Self::HttpTunnelSecret => "http_tunnel_secret",
            Self::VpnSecret => "vpn_secret",
            Self::VpnConfigText => "vpn_config_text",
        }
    }
}

#[derive(Clone)]
pub struct CredentialVault {
    memory_override: Option<Arc<Mutex<HashMap<String, String>>>>,
}

impl Default for CredentialVault {
    fn default() -> Self {
        Self::new_os_vault()
    }
}

impl CredentialVault {
    pub fn new_os_vault() -> Self {
        Self {
            memory_override: None,
        }
    }

    pub fn new_in_memory() -> Self {
        Self {
            memory_override: Some(Arc::new(Mutex::new(HashMap::new()))),
        }
    }

    fn account_key(profile_id: &str, kind: SecretKind) -> String {
        format!("phyds:{}:{}", profile_id, kind.key_suffix())
    }

    fn legacy_account_key(profile_id: &str, kind: SecretKind) -> String {
        format!("dbeditor:{}:{}", profile_id, kind.key_suffix())
    }

    pub fn set_secret(&self, profile_id: &str, kind: SecretKind, secret: &str) -> AppResult<()> {
        let key = Self::account_key(profile_id, kind);
        if let Some(mem) = &self.memory_override {
            mem.lock()
                .map_err(|_| AppError::new(ErrorCategory::InternalError, "Vault lock poisoned"))?
                .insert(key, secret.to_string());
            return Ok(());
        }

        let entry = keyring::Entry::new(SERVICE_NAME, &key).map_err(|e| {
            AppError::new(
                ErrorCategory::InternalError,
                "Failed to access OS Credential Vault",
            )
            .with_detail(e.to_string())
        })?;

        entry.set_password(secret).map_err(|e| {
            AppError::new(
                ErrorCategory::InternalError,
                "Failed to store secret in OS Credential Vault",
            )
            .with_detail(e.to_string())
        })
    }

    pub fn get_secret(&self, profile_id: &str, kind: SecretKind) -> AppResult<Option<String>> {
        let key = Self::account_key(profile_id, kind);
        if let Some(mem) = &self.memory_override {
            let val = mem
                .lock()
                .map_err(|_| AppError::new(ErrorCategory::InternalError, "Vault lock poisoned"))?
                .get(&key)
                .cloned();
            return Ok(val);
        }

        let entry = keyring::Entry::new(SERVICE_NAME, &key).map_err(|e| {
            AppError::new(
                ErrorCategory::InternalError,
                "Failed to access OS Credential Vault",
            )
            .with_detail(e.to_string())
        })?;

        match entry.get_password() {
            Ok(pwd) => Ok(Some(pwd)),
            Err(keyring::Error::NoEntry) => {
                // Migrate secrets saved before the PhyDS rename.
                let legacy_key = Self::legacy_account_key(profile_id, kind);
                if let Ok(old) = keyring::Entry::new(LEGACY_SERVICE_NAME, &legacy_key) {
                    if let Ok(pwd) = old.get_password() {
                        if entry.set_password(&pwd).is_ok() {
                            let _ = old.delete_credential();
                        }
                        return Ok(Some(pwd));
                    }
                }
                Ok(None)
            }
            Err(e) => Err(AppError::new(
                ErrorCategory::InternalError,
                "Failed to read secret from OS Credential Vault",
            )
            .with_detail(e.to_string())),
        }
    }

    pub fn delete_secret(&self, profile_id: &str, kind: SecretKind) -> AppResult<()> {
        let key = Self::account_key(profile_id, kind);
        if let Some(mem) = &self.memory_override {
            mem.lock()
                .map_err(|_| AppError::new(ErrorCategory::InternalError, "Vault lock poisoned"))?
                .remove(&key);
            return Ok(());
        }

        let entry = keyring::Entry::new(SERVICE_NAME, &key).map_err(|e| {
            AppError::new(
                ErrorCategory::InternalError,
                "Failed to access OS Credential Vault",
            )
            .with_detail(e.to_string())
        })?;

        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {
                if let Ok(old) = keyring::Entry::new(
                    LEGACY_SERVICE_NAME,
                    &Self::legacy_account_key(profile_id, kind),
                ) {
                    let _ = old.delete_credential();
                }
                Ok(())
            }
            Err(e) => Err(AppError::new(
                ErrorCategory::InternalError,
                "Failed to delete secret from OS Credential Vault",
            )
            .with_detail(e.to_string())),
        }
    }

    pub fn copy_secret(
        &self,
        src_profile_id: &str,
        dst_profile_id: &str,
        kind: SecretKind,
    ) -> AppResult<bool> {
        if let Some(secret) = self.get_secret(src_profile_id, kind)? {
            self.set_secret(dst_profile_id, kind, &secret)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn delete_all_for_profile(&self, profile_id: &str) -> AppResult<()> {
        for kind in [
            SecretKind::DbPassword,
            SecretKind::SshPassword,
            SecretKind::SshPassphrase,
            SecretKind::JumpSecret,
            SecretKind::HttpTunnelSecret,
            SecretKind::VpnSecret,
            SecretKind::VpnConfigText,
        ] {
            let _ = self.delete_secret(profile_id, kind);
        }
        Ok(())
    }
}

/// Redacts connection URI credentials, key=value password fields, PEM private keys,
/// and any caller-supplied secret literals from log or error messages.
pub fn redact_sensitive(input: &str, known_secrets: &[&str]) -> String {
    static URI_RE: OnceLock<Regex> = OnceLock::new();
    static KV_RE: OnceLock<Regex> = OnceLock::new();
    static PEM_RE: OnceLock<Regex> = OnceLock::new();

    let uri_re = URI_RE.get_or_init(|| {
        Regex::new(r"(?i)([a-z0-9+.-]+://[^:/\s@]+:)([^\s/]+)(@[^@\s/]+)").expect("valid uri regex")
    });
    let kv_re = KV_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(password|passwd|pwd|passphrase|secret|token)\s*([=:])\s*([^\s;&,]+)")
            .expect("valid kv regex")
    });
    let pem_re = PEM_RE.get_or_init(|| {
        Regex::new(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
            .expect("valid pem regex")
    });

    let mut out = uri_re.replace_all(input, "${1}[REDACTED]${3}").into_owned();
    out = kv_re
        .replace_all(&out, "${1}${2}[REDACTED]")
        .into_owned();
    out = pem_re
        .replace_all(&out, "[REDACTED PRIVATE KEY]")
        .into_owned();

    for secret in known_secrets {
        if !secret.is_empty() && secret.len() >= 3 {
            out = out.replace(secret, "[REDACTED]");
        }
    }
    out
}

pub fn contains_sensitive_sql(sql: &str) -> bool {
    let lower = sql.to_lowercase();
    lower.contains("identified by")
        || lower.contains("password =")
        || lower.contains("password=")
        || lower.contains("alter user")
        || lower.contains("create user")
        || lower.contains("set password")
}

pub fn validate_safe_file_path(raw: &str) -> AppResult<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("File path cannot be empty."));
    }
    if trimmed.contains('\0') {
        return Err(AppError::new(
            ErrorCategory::FileAccessError,
            "Invalid null byte in file path.",
        ));
    }

    let path = Path::new(trimmed);
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(AppError::new(
                ErrorCategory::FileAccessError,
                "Path traversal ('..') is not allowed in file paths.",
            ));
        }
    }
    Ok(path.to_path_buf())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedBackupEnvelope {
    pub format: String,
    pub version: u32,
    pub kdf: String,
    pub iterations: u32,
    pub cipher: String,
    pub salt: String,
    pub nonce: String,
    pub ciphertext: String,
}

const BACKUP_KDF_ITERATIONS: u32 = 100_000;

/// Encrypts a JSON backup payload with AES-256-GCM using a PBKDF2-HMAC-SHA256 derived key.
pub fn encrypt_backup_payload(
    plaintext: &[u8],
    master_password: &str,
) -> AppResult<EncryptedBackupEnvelope> {
    if master_password.len() < 4 {
        return Err(AppError::validation(
            "Master password must be at least 4 characters long.",
        ));
    }
    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);

    let mut key = [0u8; 32];
    pbkdf2::<Hmac<Sha256>>(
        master_password.as_bytes(),
        &salt,
        BACKUP_KDF_ITERATIONS,
        &mut key,
    )
    .map_err(|_| AppError::new(ErrorCategory::InternalError, "Key derivation failed"))?;

    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "Cipher init failed"))?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "Encryption failed"))?;

    let b64 = base64::engine::general_purpose::STANDARD;
    Ok(EncryptedBackupEnvelope {
        format: "phyds-connections-encrypted".into(),
        version: 1,
        kdf: "PBKDF2-HMAC-SHA256".into(),
        iterations: BACKUP_KDF_ITERATIONS,
        cipher: "AES-256-GCM".into(),
        salt: b64.encode(salt),
        nonce: b64.encode(nonce_bytes),
        ciphertext: b64.encode(ciphertext),
    })
}

/// Decrypts an `EncryptedBackupEnvelope` using the user's master password.
pub fn decrypt_backup_payload(
    envelope: &EncryptedBackupEnvelope,
    master_password: &str,
) -> AppResult<Vec<u8>> {
    if envelope.format != "phyds-connections-encrypted" {
        return Err(AppError::validation("Unsupported encrypted backup format."));
    }
    if master_password.is_empty() {
        return Err(AppError::validation("Master password is required."));
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let salt = b64
        .decode(&envelope.salt)
        .map_err(|_| AppError::validation("Corrupted backup salt."))?;
    let nonce_bytes = b64
        .decode(&envelope.nonce)
        .map_err(|_| AppError::validation("Corrupted backup nonce."))?;
    let ciphertext = b64
        .decode(&envelope.ciphertext)
        .map_err(|_| AppError::validation("Corrupted backup ciphertext."))?;
    if nonce_bytes.len() != 12 {
        return Err(AppError::validation("Invalid backup nonce length."));
    }

    let iters = envelope.iterations.clamp(10_000, 1_000_000);
    let mut key = [0u8; 32];
    pbkdf2::<Hmac<Sha256>>(master_password.as_bytes(), &salt, iters, &mut key)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "Key derivation failed"))?;

    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| AppError::new(ErrorCategory::InternalError, "Cipher init failed"))?;
    cipher
        .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
        .map_err(|_| {
            AppError::new(
                ErrorCategory::AuthenticationFailed,
                "Wrong master password or corrupted encrypted backup file.",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_redact_sensitive_patterns() {
        let msg = "Failed connecting to mysql://root:s3cr3tP@ss@10.0.0.5:3306/app; password=my_pw";
        let redacted = redact_sensitive(msg, &[]);
        assert!(!redacted.contains("s3cr3tP"));
        assert!(!redacted.contains("my_pw"));
        assert!(redacted.contains("mysql://root:[REDACTED]@10.0.0.5:3306/app"));
        assert!(redacted.contains("password=[REDACTED]"));
    }

    #[test]
    fn test_redact_pem_and_explicit_secret() {
        let pem = "Error reading key -----BEGIN OPENSSH PRIVATE KEY-----\nabc123xyz\n-----END OPENSSH PRIVATE KEY----- for secretHunter2";
        let redacted = redact_sensitive(pem, &["secretHunter2"]);
        assert!(!redacted.contains("abc123xyz"));
        assert!(!redacted.contains("secretHunter2"));
        assert!(redacted.contains("[REDACTED PRIVATE KEY]"));
    }

    #[test]
    fn test_in_memory_vault_roundtrip() {
        let vault = CredentialVault::new_in_memory();
        vault
            .set_secret("prof-1", SecretKind::DbPassword, "topsecret")
            .unwrap();
        assert_eq!(
            vault.get_secret("prof-1", SecretKind::DbPassword).unwrap(),
            Some("topsecret".to_string())
        );
        vault.delete_all_for_profile("prof-1").unwrap();
        assert_eq!(
            vault.get_secret("prof-1", SecretKind::DbPassword).unwrap(),
            None
        );
    }

    #[test]
    fn test_validate_safe_file_path_rejects_traversal() {
        assert!(validate_safe_file_path("../etc/passwd").is_err());
        assert!(validate_safe_file_path("C:\\data\\mydb.sqlite").is_ok());
    }

    #[test]
    fn test_encrypted_backup_roundtrip_and_wrong_password() {
        let payload = br#"{"profiles":[{"name":"prod","dbPassword":"secret"}]}"#;
        let env = encrypt_backup_payload(payload, "my-master-key").unwrap();
        assert_eq!(env.format, "phyds-connections-encrypted");
        assert!(!env.ciphertext.contains("secret"));

        let plain = decrypt_backup_payload(&env, "my-master-key").unwrap();
        assert_eq!(plain, payload);

        let wrong = decrypt_backup_payload(&env, "wrong-key");
        assert!(wrong.is_err());
    }
}
