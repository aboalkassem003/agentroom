//! AES-256-GCM for provider API keys at rest. Output is base64(nonce || ciphertext+tag).
//! GCM is authenticated: a tampered value fails to decrypt instead of decrypting to junk.

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, Generate, KeyInit},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::error::{AppError, AppResult};

const NONCE_LEN: usize = 12;

pub fn encrypt(key: &[u8; 32], plaintext: &str) -> AppResult<String> {
    let cipher = Aes256Gcm::new(key.into());
    // A fresh random nonce per value: reusing a nonce with the same key breaks GCM.
    let nonce = Nonce::generate();
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|_| AppError::Internal("encrypt failed".into()))?;

    let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(STANDARD.encode(out))
}

pub fn decrypt(key: &[u8; 32], encoded: &str) -> AppResult<String> {
    let fail = || AppError::Internal("stored secret cannot be decrypted".into());
    let bytes = STANDARD.decode(encoded).map_err(|_| fail())?;
    if bytes.len() <= NONCE_LEN {
        return Err(fail());
    }
    let (nonce, ciphertext) = bytes.split_at(NONCE_LEN);
    let nonce = Nonce::try_from(nonce).map_err(|_| fail())?;
    let plaintext = Aes256Gcm::new(key.into())
        .decrypt(&nonce, ciphertext)
        .map_err(|_| fail())?;
    String::from_utf8(plaintext).map_err(|_| fail())
}

/// What the UI may show: the last 4 characters, e.g. `…a1b2`.
pub fn hint(secret: &str) -> String {
    let tail: String = secret
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [42; 32];

    #[test]
    fn round_trips() {
        let enc = encrypt(&KEY, "sk-live-123456").unwrap();
        assert!(!enc.contains("sk-live"));
        assert_eq!(decrypt(&KEY, &enc).unwrap(), "sk-live-123456");
    }

    #[test]
    fn same_input_encrypts_differently() {
        assert_ne!(encrypt(&KEY, "x").unwrap(), encrypt(&KEY, "x").unwrap());
    }

    #[test]
    fn wrong_key_or_tampering_fails() {
        let enc = encrypt(&KEY, "secret").unwrap();
        assert!(decrypt(&[1; 32], &enc).is_err());

        let mut bytes = STANDARD.decode(&enc).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        assert!(decrypt(&KEY, &STANDARD.encode(bytes)).is_err());
    }

    #[test]
    fn hint_shows_last_four() {
        assert_eq!(hint("sk-abcdef1234"), "…1234");
        assert_eq!(hint("ab"), "…ab");
    }
}
