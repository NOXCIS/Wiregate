// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rand::rngs::OsRng;
use x25519_dalek::{PublicKey, StaticSecret};

use crate::error::{DomainError, Result};

pub const KEY_LEN: usize = 32;

pub fn decode_key(value: &str) -> Result<[u8; KEY_LEN]> {
    let trimmed = value.trim();
    let bytes = STANDARD
        .decode(trimmed)
        .map_err(|err| DomainError::InvalidKey(format!("base64 decode failed: {err}")))?;
    if bytes.len() != KEY_LEN {
        return Err(DomainError::InvalidKey(format!(
            "expected {KEY_LEN} bytes, got {}",
            bytes.len()
        )));
    }
    let mut out = [0u8; KEY_LEN];
    out.copy_from_slice(&bytes);
    Ok(out)
}

pub fn encode_key(bytes: &[u8; KEY_LEN]) -> String {
    STANDARD.encode(bytes)
}

pub fn generate_private_key() -> String {
    let secret = StaticSecret::random_from_rng(OsRng);
    encode_key(&secret.to_bytes())
}

pub fn generate_preshared_key() -> String {
    let mut key = [0u8; KEY_LEN];
    use rand::RngCore;
    OsRng.fill_bytes(&mut key);
    encode_key(&key)
}

pub fn public_key(private_key: &str) -> Result<String> {
    let bytes = decode_key(private_key)?;
    let secret = StaticSecret::from(bytes);
    let public = PublicKey::from(&secret);
    Ok(encode_key(public.as_bytes()))
}

pub fn key_matches(private_key: &str, expected_public_key: &str) -> Result<bool> {
    Ok(public_key(private_key)? == expected_public_key.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_round_trip() {
        let private = generate_private_key();
        let public = public_key(&private).unwrap();
        assert_eq!(public.len(), 44);
        assert!(key_matches(&private, &public).unwrap());
    }

    #[test]
    fn psk_is_32_bytes() {
        let psk = generate_preshared_key();
        assert_eq!(decode_key(&psk).unwrap().len(), 32);
    }
}
