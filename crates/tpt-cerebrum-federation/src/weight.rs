//! Federated, capability-scoped secure model-weight exchange.
//!
//! A partner site trains a local model and returns an *encrypted, authenticated,
//! capability-scoped* weight update to the central site. Confidentiality comes
//! from a keystream built on a pre-shared federation key (BLAKE3 keyed PRF);
//! integrity/authenticity from a BLAKE3 MAC plus an Ed25519 signature that
//! binds the update to its capability scope (cohort / dataset / resource class).
//! The central site only decrypts an envelope whose declared scope matches the
//! capability the sender is authorized under — a compromised site cannot push
//! weights outside its delegated scope.
//!
//! The pre-shared federation key stands in for a deployed KMS/HSM-backed key
//! agreement (the same abstraction already used by the capability root key);
//! this module is the deployable reference protocol.

use std::fmt;

use blake3::Hash;
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// Capability scope a weight update is authorized under.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WeightScope {
    pub resource_class: String,
    pub cohort: Option<String>,
    pub dataset: Option<String>,
}

impl WeightScope {
    /// Stable, canonical byte representation used in the signed message so the
    /// signature binds the update to its scope.
    fn canonical(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("scope serializes")
    }
}

/// Pre-shared symmetric federation key (32 bytes). Zeroized on drop.
#[derive(Clone)]
pub struct FederatedKey([u8; 32]);

impl Zeroize for FederatedKey {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for FederatedKey {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl FederatedKey {
    /// Derive a federation key from a high-entropy secret (KMS/HSM output).
    pub fn from_secret(secret: &[u8]) -> Self {
        // Stretch arbitrary-length secret to 32 bytes via BLAKE3.
        let h = blake3::hash(secret);
        FederatedKey(h.into())
    }

    /// Generate a fresh random federation key.
    pub fn generate() -> Self {
        FederatedKey(rand::random())
    }

    fn inner(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for FederatedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FederatedKey(<redacted>)")
    }
}

/// A sealed, capability-scoped model-weight update returned by a partner site.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeightUpdateEnvelope {
    pub schema_version: u8,
    pub sender_site: String,
    pub model_id: String,
    pub round: u64,
    pub scope: WeightScope,
    /// 12-byte random nonce for the keystream + MAC.
    pub nonce: [u8; 12],
    /// BLAKE3-keyed MAC over `nonce || ciphertext`.
    pub mac: [u8; 32],
    /// Ed25519 signature over `mac || scope_canonical`.
    pub signature: Vec<u8>,
    /// Ciphertext (bincode of `Vec<f32>` weights), encrypted with the keystream.
    pub ciphertext: Vec<u8>,
}

/// Errors for the secure weight-exchange protocol.
#[derive(Debug, thiserror::Error)]
pub enum WeightExchangeError {
    #[error("serialization failed: {0}")]
    Serialization(String),
    #[error("MAC verification failed (wrong key or tampered ciphertext)")]
    MacMismatch,
    #[error("signature verification failed")]
    SignatureMismatch,
    #[error("scope not authorized: envelope {envelope:?} vs expected {expected:?}")]
    ScopeNotAuthorized {
        envelope: WeightScope,
        expected: WeightScope,
    },
    #[error("decryption failed: {0}")]
    Decryption(String),
}

/// Derive a keystream block: BLAKE3(keyed, nonce || counter_le).
fn keystream_block(key: &[u8; 32], nonce: &[u8; 12], counter: u64) -> [u8; 32] {
    let mut input = [0u8; 20];
    input[..12].copy_from_slice(nonce);
    input[12..].copy_from_slice(&counter.to_le_bytes());
    blake3::keyed_hash(key, &input).into()
}

/// XOR `data` with the BLAKE3-keyed keystream.
fn apply_keystream(key: &[u8; 32], nonce: &[u8; 12], data: &mut [u8]) {
    let mut offset = 0;
    let mut counter = 0u64;
    while offset < data.len() {
        let block = keystream_block(key, nonce, counter);
        for (i, b) in data[offset..].iter_mut().enumerate().take(32) {
            *b ^= block[i];
        }
        offset += 32;
        counter += 1;
    }
}

/// Compute the MAC over `nonce || ciphertext` with the federation key.
fn compute_mac(key: &[u8; 32], nonce: &[u8; 12], ciphertext: &[u8]) -> [u8; 32] {
    let mut input = Vec::with_capacity(12 + ciphertext.len());
    input.extend_from_slice(nonce);
    input.extend_from_slice(ciphertext);
    blake3::keyed_hash(key, &input).into()
}

/// Seal a weight update: encrypt, MAC, and sign under the sender's key.
pub fn seal_weights(
    key: &FederatedKey,
    scope: &WeightScope,
    weights: &[f32],
    model_id: &str,
    round: u64,
    sender_site: &str,
    signing_key: &SigningKey,
) -> Result<WeightUpdateEnvelope, WeightExchangeError> {
    let plaintext = bincode::serialize(weights)
        .map_err(|e| WeightExchangeError::Serialization(e.to_string()))?;
    let mut ciphertext = plaintext;
    let nonce: [u8; 12] = rand::random();
    apply_keystream(key.inner(), &nonce, &mut ciphertext);

    let mac = compute_mac(key.inner(), &nonce, &ciphertext);
    let mut sig_msg = Vec::with_capacity(32 + scope.canonical().len());
    sig_msg.extend_from_slice(&mac);
    sig_msg.extend_from_slice(&scope.canonical());
    let signature: Vec<u8> = signing_key.sign(&sig_msg).to_bytes().to_vec();

    Ok(WeightUpdateEnvelope {
        schema_version: 1,
        sender_site: sender_site.to_string(),
        model_id: model_id.to_string(),
        round,
        scope: scope.clone(),
        nonce,
        mac,
        signature,
        ciphertext,
    })
}

/// Open and verify a weight update: checks signature, MAC, and capability scope,
/// then decrypts. Returns the plaintext weights on success.
pub fn open_weights(
    envelope: &WeightUpdateEnvelope,
    key: &FederatedKey,
    verifying_key: &VerifyingKey,
    expected_scope: &WeightScope,
) -> Result<Vec<f32>, WeightExchangeError> {
    if &envelope.scope != expected_scope {
        return Err(WeightExchangeError::ScopeNotAuthorized {
            envelope: envelope.scope.clone(),
            expected: expected_scope.clone(),
        });
    }

    // Verify Ed25519 signature binds MAC + scope to the sender.
    let mut sig_msg = Vec::with_capacity(32 + envelope.scope.canonical().len());
    sig_msg.extend_from_slice(&envelope.mac);
    sig_msg.extend_from_slice(&envelope.scope.canonical());
    let sig = ed25519_dalek::Signature::from_slice(&envelope.signature)
        .map_err(|_| WeightExchangeError::SignatureMismatch)?;
    verifying_key
        .verify(&sig_msg, &sig)
        .map_err(|_| WeightExchangeError::SignatureMismatch)?;

    // Verify MAC (confidentiality/integrity of ciphertext).
    let mac = compute_mac(key.inner(), &envelope.nonce, &envelope.ciphertext);
    if mac != envelope.mac {
        return Err(WeightExchangeError::MacMismatch);
    }

    // Decrypt.
    let mut plaintext = envelope.ciphertext.clone();
    apply_keystream(key.inner(), &envelope.nonce, &mut plaintext);
    bincode::deserialize(&plaintext).map_err(|e| WeightExchangeError::Decryption(e.to_string()))
}

/// Convenience: hash the weights for a tamper-evident ledger record.
pub fn weights_digest(weights: &[f32]) -> Hash {
    let bytes = bincode::serialize(weights).expect("weights serialize");
    blake3::hash(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_seal_open() {
        let key = FederatedKey::generate();
        let signing = SigningKey::from_bytes(&rand::random());
        let verifying = signing.verifying_key();
        let scope = WeightScope {
            resource_class: "simulation_output".into(),
            cohort: Some("cohort_a".into()),
            dataset: None,
        };
        let weights: Vec<f32> = (0..50).map(|i| i as f32 * 0.1).collect();

        let env = seal_weights(&key, &scope, &weights, "model1", 1, "site-1", &signing).unwrap();
        let opened = open_weights(&env, &key, &verifying, &scope).unwrap();
        assert_eq!(opened, weights);
    }

    #[test]
    fn wrong_scope_rejected() {
        let key = FederatedKey::generate();
        let signing = SigningKey::from_bytes(&rand::random());
        let verifying = signing.verifying_key();
        let scope = WeightScope {
            resource_class: "simulation_output".into(),
            cohort: Some("cohort_a".into()),
            dataset: None,
        };
        let env = seal_weights(&key, &scope, &[1.0, 2.0], "m", 1, "s", &signing).unwrap();
        let bad_scope = WeightScope {
            resource_class: "simulation_output".into(),
            cohort: Some("cohort_b".into()),
            dataset: None,
        };
        assert!(matches!(
            open_weights(&env, &key, &verifying, &bad_scope),
            Err(WeightExchangeError::ScopeNotAuthorized { .. })
        ));
    }

    #[test]
    fn wrong_key_rejected() {
        let key = FederatedKey::generate();
        let other = FederatedKey::generate();
        let signing = SigningKey::from_bytes(&rand::random());
        let verifying = signing.verifying_key();
        let scope = WeightScope {
            resource_class: "simulation_output".into(),
            cohort: None,
            dataset: None,
        };
        let env = seal_weights(&key, &scope, &[1.0, 2.0], "m", 1, "s", &signing).unwrap();
        assert!(matches!(
            open_weights(&env, &other, &verifying, &scope),
            Err(WeightExchangeError::MacMismatch)
        ));
    }

    #[test]
    fn tampered_ciphertext_rejected() {
        let key = FederatedKey::generate();
        let signing = SigningKey::from_bytes(&rand::random());
        let verifying = signing.verifying_key();
        let scope = WeightScope {
            resource_class: "simulation_output".into(),
            cohort: None,
            dataset: None,
        };
        let mut env = seal_weights(&key, &scope, &[1.0, 2.0, 3.0], "m", 1, "s", &signing).unwrap();
        env.ciphertext[0] ^= 0xFF;
        assert!(matches!(
            open_weights(&env, &key, &verifying, &scope),
            Err(WeightExchangeError::MacMismatch)
        ));
    }
}
