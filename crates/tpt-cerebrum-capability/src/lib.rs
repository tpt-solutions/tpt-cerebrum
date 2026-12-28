//! tpt-cerebrum-capability: Custom capability-token cryptosystem
//!
//! Implements Ed25519-signed capability tokens.
//!
//! Every token carries an Ed25519 signature by the root key over all of its
//! security-relevant fields. Attenuation produces a child token that is signed
//! by the root key as well, so a holder cannot widen a token without the root key.
//! Tokens are short-lived, and revocation is nonce-based.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use rand::Rng;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::OffsetDateTime;
use tracing::{info, warn};
use uuid::Uuid;
use zeroize::ZeroizeOnDrop;

/// Errors for capability token operations
#[derive(Error, Debug)]
pub enum CapabilityError {
    #[error("Invalid token format: {0}")]
    InvalidFormat(String),
    #[error("Invalid signature")]
    InvalidSignature,
    #[error("Token expired at {0}")]
    Expired(OffsetDateTime),
    #[error("Token revoked")]
    Revoked,
    #[error("Insufficient scope: required {required}, have {actual}")]
    InsufficientScope { required: String, actual: String },
    #[error("Attenuation not allowed: {0}")]
    AttenuationNotAllowed(String),
    #[error("Key error: {0}")]
    KeyError(String),
    #[error("Serialization error: {0}")]
    SerializationError(#[from] serde_json::Error),
    #[error("Base64 decode error: {0}")]
    Base64Error(#[from] base64::DecodeError),
}

/// Domain separator prefixed to every signed token payload, so a root signature
/// over some other structure can never be replayed as a capability signature.
const SIGNING_DOMAIN: &[u8] = b"tpt-cerebrum/capability/v2\0";

/// Resource/data-class taxonomy (extensible registry)
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DataClass {
    // Phase 1
    StructuralMri,
    FunctionalMri,
    DtiTractography,
    EegRaw,
    EcogRaw,
    NeuropixelsRaw,
    // Phase 2
    ScrnaSeq,
    SpatialTranscriptomics,
    // Phase 3
    SimulationOutput,
    BehavioralTracking,
    Psychometric,
    // Phase 4
    ProteopathyDiffusion,
    TumorInfiltration,
    BciDecoding,
    Neuromodulation,
    // Extensible
    Custom(String),
}

impl DataClass {
    pub fn as_str(&self) -> &str {
        match self {
            DataClass::StructuralMri => "structural_mri",
            DataClass::FunctionalMri => "functional_mri",
            DataClass::DtiTractography => "dti_tractography",
            DataClass::EegRaw => "eeg_raw",
            DataClass::EcogRaw => "ecog_raw",
            DataClass::NeuropixelsRaw => "neuropixels_raw",
            DataClass::ScrnaSeq => "scrna_seq",
            DataClass::SpatialTranscriptomics => "spatial_transcriptomics",
            DataClass::SimulationOutput => "simulation_output",
            DataClass::BehavioralTracking => "behavioral_tracking",
            DataClass::Psychometric => "psychometric",
            DataClass::ProteopathyDiffusion => "proteopathy_diffusion",
            DataClass::TumorInfiltration => "tumor_infiltration",
            DataClass::BciDecoding => "bci_decoding",
            DataClass::Neuromodulation => "neuromodulation",
            DataClass::Custom(s) => s,
        }
    }

    // Not `FromStr`: this is infallible (unknown names become `Custom`).
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "structural_mri" => DataClass::StructuralMri,
            "functional_mri" => DataClass::FunctionalMri,
            "dti_tractography" => DataClass::DtiTractography,
            "eeg_raw" => DataClass::EegRaw,
            "ecog_raw" => DataClass::EcogRaw,
            "neuropixels_raw" => DataClass::NeuropixelsRaw,
            "scrna_seq" => DataClass::ScrnaSeq,
            "spatial_transcriptomics" => DataClass::SpatialTranscriptomics,
            "simulation_output" => DataClass::SimulationOutput,
            "behavioral_tracking" => DataClass::BehavioralTracking,
            "psychometric" => DataClass::Psychometric,
            "proteopathy_diffusion" => DataClass::ProteopathyDiffusion,
            "tumor_infiltration" => DataClass::TumorInfiltration,
            "bci_decoding" => DataClass::BciDecoding,
            "neuromodulation" => DataClass::Neuromodulation,
            _ => DataClass::Custom(s.to_string()),
        }
    }
}

/// Actions allowed on resources
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Action {
    Read,
    Query,
    Write,
    Export,
    Delete,
    Admin,
    Custom(String),
}

impl Action {
    /// Privilege rank used for implication checks
    fn rank(&self) -> u8 {
        match self {
            Action::Read => 0,
            Action::Query => 1,
            Action::Write => 2,
            Action::Export => 3,
            Action::Delete => 4,
            Action::Admin => 5,
            Action::Custom(_) => 6,
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Action::Read => "read",
            Action::Query => "query",
            Action::Write => "write",
            Action::Export => "export",
            Action::Delete => "delete",
            Action::Admin => "admin",
            Action::Custom(s) => s,
        }
    }

    // Not `FromStr`: returns `Option` and treats unknown names as `Custom`.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "read" => Some(Action::Read),
            "query" => Some(Action::Query),
            "write" => Some(Action::Write),
            "export" => Some(Action::Export),
            "delete" => Some(Action::Delete),
            "admin" => Some(Action::Admin),
            other if !other.is_empty() => Some(Action::Custom(other.to_string())),
            _ => None,
        }
    }

    /// Check if this action implies another (for attenuation / authorization)
    pub fn implies(&self, other: &Action) -> bool {
        match self {
            Action::Admin => true,
            Action::Custom(_) => false,
            _ => self.rank() >= other.rank(),
        }
    }
}

/// Resource class taxonomy exposed to the integration layer.
///
/// Aliased to [`DataClass`] so existing data-class identifiers remain valid
/// while consumers import `ResourceClass` as the remediation plan specifies.
pub type ResourceClass = DataClass;

/// Attenuation/verification scope attached to a capability token.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Scope {
    /// Cohort scope (optional)
    pub cohort: Option<String>,
    /// Subject scope (optional)
    pub subject: Option<String>,
    /// Dataset scope (optional)
    pub dataset: Option<String>,
    /// Graph-traversal scope (optional): restricted set of connectome node ids
    /// a token may read. `None` means no node-level restriction (subject/cohort
    /// scoping still applies). Enables e.g. "read a subject's tau-diffusion node
    /// but not the raw underlying imaging" (Phase 4 capability extension).
    pub node_scope: Option<Vec<String>>,
}

/// Capability token signed with the root Ed25519 key.
///
/// The signature covers every field except `revoked` and `signature` itself
/// (see [`CapabilityToken::signing_bytes`]). `revoked` is not signed because
/// revocation is tracked server-side in the revocation list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityToken {
    /// Unique token identifier (nonce)
    pub token_id: String,
    /// Subject (researcher ID)
    pub subject: String,
    /// Resource class (data class)
    pub resource_class: DataClass,
    /// Cohort scope (optional)
    pub cohort_scope: Option<String>,
    /// Dataset scope (optional)
    pub dataset_scope: Option<String>,
    /// Graph-traversal node scope (optional): restricted connectome node ids.
    pub node_scope: Option<Vec<String>>,
    /// Allowed action
    pub action: Action,
    /// Expiry timestamp (nanoseconds since epoch)
    pub expiry_ns: i64,
    /// Parent token ID (for attenuation chain)
    pub parent_token_id: Option<String>,
    /// Issued timestamp
    pub issued_at_ns: i64,
    /// Revoked flag (server-side state; not covered by the signature)
    pub revoked: bool,
    /// Base64url Ed25519 signature by the root key over [`CapabilityToken::signing_bytes`]
    pub signature: String,
}

/// Borrowed view of the fields covered by the signature. Field order is fixed by
/// this struct definition, so the serialized bytes are deterministic.
#[derive(Serialize)]
struct SignedFields<'a> {
    token_id: &'a str,
    subject: &'a str,
    resource_class: &'a DataClass,
    cohort_scope: Option<&'a str>,
    dataset_scope: Option<&'a str>,
    node_scope: Option<&'a [String]>,
    action: &'a Action,
    expiry_ns: i64,
    parent_token_id: Option<&'a str>,
    issued_at_ns: i64,
}

impl CapabilityToken {
    /// Create a new root capability token, signed by the root key
    pub fn new_root(
        subject: String,
        resource_class: DataClass,
        action: Action,
        ttl: Duration,
        root_key: &SigningKey,
        cohort_scope: Option<String>,
        dataset_scope: Option<String>,
    ) -> Result<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as i64;
        let expiry = now + ttl.as_nanos() as i64;
        let token_id = Uuid::new_v4().to_string();

        let mut token = Self {
            token_id,
            subject,
            resource_class,
            cohort_scope,
            dataset_scope,
            node_scope: None,
            action,
            expiry_ns: expiry,
            parent_token_id: None,
            issued_at_ns: now,
            revoked: false,
            signature: String::new(),
        };
        token.signature = Self::sign(&token, root_key)?;
        Ok(token)
    }

    /// Canonical bytes covered by the signature: a domain separator followed by
    /// the JSON encoding of [`SignedFields`].
    fn signing_bytes(&self) -> Result<Vec<u8>> {
        let fields = SignedFields {
            token_id: &self.token_id,
            subject: &self.subject,
            resource_class: &self.resource_class,
            cohort_scope: self.cohort_scope.as_deref(),
            dataset_scope: self.dataset_scope.as_deref(),
            node_scope: self.node_scope.as_deref(),
            action: &self.action,
            expiry_ns: self.expiry_ns,
            parent_token_id: self.parent_token_id.as_deref(),
            issued_at_ns: self.issued_at_ns,
        };
        let mut bytes = SIGNING_DOMAIN.to_vec();
        bytes.extend(serde_json::to_vec(&fields)?);
        Ok(bytes)
    }

    /// Sign the token's signed fields with the root key
    fn sign(token: &Self, root_key: &SigningKey) -> Result<String> {
        let sig = root_key.sign(&token.signing_bytes()?);
        Ok(URL_SAFE_NO_PAD.encode(sig.to_bytes()))
    }

    /// Attenuate (derive) a narrower child token. The child is signed by the root
    /// key, so attenuation requires the root signing key and is performed by the
    /// service that holds it, not by the token holder.
    #[allow(clippy::too_many_arguments)]
    pub fn attenuate(
        &self,
        resource_class: Option<DataClass>,
        action: Option<Action>,
        cohort_scope: Option<String>,
        dataset_scope: Option<String>,
        node_scope: Option<Vec<String>>,
        ttl: Duration,
        root_key: &SigningKey,
    ) -> Result<Self> {
        // The parent must be a valid, root-signed, unexpired, unrevoked token
        self.verify(&root_key.verifying_key())?;

        // Check attenuation rules
        let new_resource = resource_class.unwrap_or_else(|| self.resource_class.clone());
        let new_action = action.unwrap_or_else(|| self.action.clone());

        // Resource class must be same or more specific (for now, same only)
        if new_resource != self.resource_class {
            return Err(CapabilityError::AttenuationNotAllowed(
                "Resource class cannot be changed in attenuation".to_string(),
            )
            .into());
        }

        // Action must be implied by parent
        if !self.action.implies(&new_action) {
            return Err(CapabilityError::AttenuationNotAllowed(format!(
                "Action {} not implied by parent action {}",
                new_action.as_str(),
                self.action.as_str()
            ))
            .into());
        }

        // Cohort scope must be subset (or same)
        let new_cohort = cohort_scope.or_else(|| self.cohort_scope.clone());
        if let (Some(parent), Some(child)) = (&self.cohort_scope, &new_cohort) {
            if parent != child {
                return Err(CapabilityError::AttenuationNotAllowed(
                    "Cohort scope cannot be expanded in attenuation".to_string(),
                )
                .into());
            }
        }

        // Dataset scope must be subset (or same)
        let new_dataset = dataset_scope.or_else(|| self.dataset_scope.clone());
        if let (Some(parent), Some(child)) = (&self.dataset_scope, &new_dataset) {
            if parent != child {
                return Err(CapabilityError::AttenuationNotAllowed(
                    "Dataset scope cannot be expanded in attenuation".to_string(),
                )
                .into());
            }
        }

        // Node (graph-traversal) scope must be a subset of the parent's node scope.
        let new_node = node_scope.or_else(|| self.node_scope.clone());
        if let (Some(parent), Some(child)) = (&self.node_scope, &new_node) {
            if !child.iter().all(|n| parent.contains(n)) {
                return Err(CapabilityError::AttenuationNotAllowed(
                    "Node scope cannot be expanded in attenuation".to_string(),
                )
                .into());
            }
        }

        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as i64;
        let expiry = (now + ttl.as_nanos() as i64).min(self.expiry_ns); // Cannot exceed parent expiry
        let token_id = Uuid::new_v4().to_string();

        let mut child = Self {
            token_id,
            subject: self.subject.clone(),
            resource_class: new_resource,
            cohort_scope: new_cohort,
            dataset_scope: new_dataset,
            node_scope: new_node,
            action: new_action,
            expiry_ns: expiry,
            parent_token_id: Some(self.token_id.clone()),
            issued_at_ns: now,
            revoked: false,
            signature: String::new(),
        };
        child.signature = Self::sign(&child, root_key)?;
        Ok(child)
    }

    /// Verify the root signature, then expiry and revocation.
    ///
    /// The signature is checked first so that a tampered token is reported as
    /// [`CapabilityError::InvalidSignature`] regardless of its other fields.
    pub fn verify(&self, root_verifying_key: &VerifyingKey) -> Result<()> {
        let sig_bytes = URL_SAFE_NO_PAD
            .decode(&self.signature)
            .map_err(|_| CapabilityError::InvalidSignature)?;
        let signature =
            Signature::from_slice(&sig_bytes).map_err(|_| CapabilityError::InvalidSignature)?;
        root_verifying_key
            .verify_strict(&self.signing_bytes()?, &signature)
            .map_err(|_| CapabilityError::InvalidSignature)?;

        // Check expiry
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as i64;
        if now > self.expiry_ns {
            let expiry = OffsetDateTime::from_unix_timestamp_nanos(i128::from(self.expiry_ns))
                .expect("i64 nanoseconds are always in range");
            return Err(CapabilityError::Expired(expiry).into());
        }

        // Check revoked
        if self.revoked {
            return Err(CapabilityError::Revoked.into());
        }

        Ok(())
    }

    /// Serialize token to compact base64 string
    pub fn to_string(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        Ok(URL_SAFE_NO_PAD.encode(json))
    }

    /// Deserialize token from base64 string
    pub fn from_string(s: &str) -> Result<Self> {
        let json = URL_SAFE_NO_PAD.decode(s)?;
        let token: Self = serde_json::from_slice(&json)?;
        Ok(token)
    }

    /// Get expiry as DateTime
    pub fn expiry(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(self.expiry_ns))
            .expect("i64 nanoseconds are always in range")
    }

    /// Get issued time as DateTime
    pub fn issued_at(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(self.issued_at_ns))
            .expect("i64 nanoseconds are always in range")
    }

    /// Check if token has scope for given resource/action
    pub fn has_scope(
        &self,
        resource: &DataClass,
        action: Action,
        cohort: Option<&str>,
        dataset: Option<&str>,
    ) -> bool {
        if self.resource_class != *resource {
            return false;
        }
        if !self.action.implies(&action) {
            return false;
        }
        if let (Some(req), Some(have)) = (cohort, &self.cohort_scope) {
            if req != have {
                return false;
            }
        }
        if let (Some(req), Some(have)) = (dataset, &self.dataset_scope) {
            if req != have {
                return false;
            }
        }
        true
    }

    /// Deserialize a token from a base64 string (alias for [`CapabilityToken::from_string`])
    pub fn from_base64(s: &str) -> Result<Self> {
        Self::from_string(s)
    }

    /// Serialize a token to a base64 string (alias for [`CapabilityToken::to_string`])
    pub fn to_base64(&self) -> Result<String> {
        self.to_string()
    }

    /// Effective resource class this token grants access to
    pub fn effective_resource_class(&self) -> ResourceClass {
        self.resource_class.clone()
    }

    /// Effective action this token grants
    pub fn effective_action(&self) -> Action {
        self.action.clone()
    }

    /// Effective scope (cohort/subject/dataset) this token grants
    pub fn effective_scope(&self) -> Scope {
        Scope {
            cohort: self.cohort_scope.clone(),
            subject: None,
            dataset: self.dataset_scope.clone(),
            node_scope: self.node_scope.clone(),
        }
    }

    /// Graph-traversal access check: a token with a `node_scope` may only read
    /// connectome nodes listed in that scope. A token without a node scope places
    /// no node-level restriction (subject/cohort scoping still governs). This is the
    /// enabler for "read a subject's tau-diffusion node but not the raw underlying
    /// imaging" — the token is attenuated to exactly the derived node(s).
    pub fn can_access_node(&self, node_id: &str) -> bool {
        match &self.node_scope {
            None => true,
            Some(nodes) => nodes.iter().any(|n| n == node_id),
        }
    }
}

/// Root signing key management
#[derive(Clone)]
pub struct RootKeyPair {
    signing_key: SigningKey,
    verifying_key: VerifyingKey,
}

impl RootKeyPair {
    /// Generate a new root key pair
    pub fn generate() -> Self {
        let signing_key = SigningKey::from_bytes(&OsRng.gen::<[u8; 32]>());
        let verifying_key = signing_key.verifying_key();
        Self { signing_key, verifying_key }
    }

    /// Load from PEM-encoded private key
    pub fn from_pem(pem: &str) -> Result<Self> {
        // Simplified - in production use proper PEM parsing
        let key_bytes = base64::engine::general_purpose::STANDARD.decode(pem)?;
        let signing_key = SigningKey::from_bytes(
            &key_bytes
                .try_into()
                .map_err(|_| CapabilityError::KeyError("Invalid key length".to_string()))?,
        );
        let verifying_key = signing_key.verifying_key();
        Ok(Self { signing_key, verifying_key })
    }

    /// Get the signing key
    pub fn signing_key(&self) -> &SigningKey {
        &self.signing_key
    }

    /// Get the verifying key
    pub fn verifying_key(&self) -> &VerifyingKey {
        &self.verifying_key
    }

    /// Export verifying key as base64
    pub fn verifying_key_b64(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.verifying_key.as_bytes())
    }
}

impl ZeroizeOnDrop for RootKeyPair {}

/// Revocation list (nonce-based)
#[derive(Default, Clone)]
pub struct RevocationList {
    revoked: Arc<parking_lot::RwLock<HashMap<String, OffsetDateTime>>>,
}

impl RevocationList {
    pub fn new() -> Self {
        Self::default()
    }

    /// Revoke a token by its nonce (token_id)
    pub fn revoke(&self, token_id: &str) {
        let mut revoked = self.revoked.write();
        revoked.insert(token_id.to_string(), OffsetDateTime::now_utc());
    }

    /// Check if a token is revoked
    pub fn is_revoked(&self, token_id: &str) -> bool {
        let revoked = self.revoked.read();
        revoked.contains_key(token_id)
    }

    /// Clean up old revocations (older than max_age)
    pub fn cleanup(&self, max_age: Duration) {
        let mut revoked = self.revoked.write();
        let cutoff = OffsetDateTime::now_utc() - time::Duration::try_from(max_age).unwrap();
        revoked.retain(|_, &mut revoked_at| revoked_at > cutoff);
    }

    /// Get count of revoked tokens
    pub fn len(&self) -> usize {
        self.revoked.read().len()
    }

    /// Whether no tokens have been revoked
    pub fn is_empty(&self) -> bool {
        self.revoked.read().is_empty()
    }
}

/// Capability token issuer and verifier
pub struct CapabilityService {
    root_key: RootKeyPair,
    revocation_list: RevocationList,
    default_ttl: Duration,
}

impl CapabilityService {
    pub fn new(root_key: RootKeyPair, default_ttl: Duration) -> Self {
        Self { root_key, revocation_list: RevocationList::new(), default_ttl }
    }

    /// Issue a new root capability token
    pub fn issue_token(
        &self,
        subject: String,
        resource_class: DataClass,
        action: Action,
        cohort_scope: Option<String>,
        dataset_scope: Option<String>,
        ttl: Option<Duration>,
    ) -> Result<CapabilityToken> {
        let token = CapabilityToken::new_root(
            subject,
            resource_class,
            action,
            ttl.unwrap_or(self.default_ttl),
            self.root_key.signing_key(),
            cohort_scope,
            dataset_scope,
        )?;

        info!(
            "Issued capability token {} for subject {} on {:?}",
            token.token_id, token.subject, token.resource_class
        );
        Ok(token)
    }

    /// Verify a capability token
    pub fn verify_token(&self, token: &CapabilityToken) -> Result<()> {
        // Check revocation
        if self.revocation_list.is_revoked(&token.token_id) {
            return Err(CapabilityError::Revoked.into());
        }

        token.verify(self.root_key.verifying_key())
    }

    /// Revoke a token
    pub fn revoke_token(&self, token_id: &str) {
        self.revocation_list.revoke(token_id);
        warn!("Revoked token {}", token_id);
    }

    /// Get the root verifying key (for distribution to verifiers)
    pub fn verifying_key(&self) -> &VerifyingKey {
        self.root_key.verifying_key()
    }

    /// Get the revocation list
    pub fn revocation_list(&self) -> &RevocationList {
        &self.revocation_list
    }
}

/// Capability verifier used by the integration layer (`core`/`api`).
///
/// Wraps the root key pair and a revocation list, exposing the verify/attenuate
/// surface the rest of the workspace depends on.
#[derive(Clone)]
pub struct CapabilityVerifier {
    root_key: Arc<RootKeyPair>,
    revocation_list: RevocationList,
}

impl CapabilityVerifier {
    /// Construct a verifier from a root key pair
    pub fn new(root_key: RootKeyPair) -> Self {
        Self { root_key: Arc::new(root_key), revocation_list: RevocationList::new() }
    }

    /// Verify a capability token (signature + revocation)
    pub fn verify(&self, token: &CapabilityToken) -> Result<()> {
        if self.revocation_list.is_revoked(&token.token_id) {
            return Err(CapabilityError::Revoked.into());
        }
        token.verify(self.root_key.verifying_key())
    }

    /// Issue a new root capability token (delegates to a `CapabilityService`
    /// built from the held root key pair).
    pub fn issue_token(
        &self,
        subject: String,
        resource_class: DataClass,
        action: Action,
        cohort_scope: Option<String>,
        dataset_scope: Option<String>,
        ttl: Option<Duration>,
    ) -> Result<CapabilityToken> {
        let svc = CapabilityService::new(
            (*self.root_key).clone(),
            ttl.unwrap_or(Duration::from_secs(3600)),
        );
        svc.issue_token(subject, resource_class, action, cohort_scope, dataset_scope, ttl)
    }

    /// Attenuate a token to a narrower resource class / action / scope
    pub fn attenuate(
        &self,
        token: &CapabilityToken,
        resource_class: ResourceClass,
        action: Option<Action>,
        scope: Scope,
    ) -> Result<CapabilityToken> {
        self.verify(token)?;
        token.attenuate(
            Some(resource_class),
            action,
            scope.cohort,
            scope.dataset,
            scope.node_scope,
            Duration::from_secs(3600),
            self.root_key.signing_key(),
        )
    }

    /// Verify a token *and* assert it is permitted to read a specific connectome
    /// node under its graph-traversal scope. Returns [`CapabilityError::InsufficientScope`]
    /// if the node is outside the token's `node_scope` (when one is set).
    pub fn assert_node_access(&self, token: &CapabilityToken, node_id: &str) -> Result<()> {
        self.verify(token)?;
        if !token.can_access_node(node_id) {
            return Err(CapabilityError::InsufficientScope {
                required: format!("node:{node_id}"),
                actual: token
                    .node_scope
                    .as_ref()
                    .map(|n| n.join(","))
                    .unwrap_or_else(|| "*".to_string()),
            }
            .into());
        }
        Ok(())
    }

    /// Get the root verifying key (for distribution to verifiers)
    pub fn verifying_key(&self) -> &VerifyingKey {
        self.root_key.verifying_key()
    }
}

/// CLI for admin token issuance
#[derive(clap::Parser)]
#[command(name = "cerebrum-capability", about = "Capability token management")]
pub struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(clap::Subcommand)]
enum Commands {
    /// Issue a new capability token
    Issue {
        /// Subject (researcher ID)
        #[arg(long)]
        subject: String,
        /// Resource class
        #[arg(long)]
        resource: String,
        /// Action (read, write, admin, delete)
        #[arg(long)]
        action: String,
        /// Cohort scope
        #[arg(long)]
        cohort: Option<String>,
        /// Dataset scope
        #[arg(long)]
        dataset: Option<String>,
        /// TTL in seconds
        #[arg(long, default_value = "3600")]
        ttl: u64,
        /// Root key file (PEM)
        #[arg(long)]
        key_file: String,
    },
    /// Verify a token
    Verify {
        /// Token string
        token: String,
        /// Root verifying key (base64)
        #[arg(long)]
        verifying_key: String,
    },
    /// Revoke a token
    Revoke {
        /// Token ID
        token_id: String,
        /// Root key file (PEM)
        #[arg(long)]
        key_file: String,
    },
}

impl Cli {
    pub async fn run(self) -> Result<()> {
        match self.command {
            Commands::Issue { subject, resource, action, cohort, dataset, ttl, key_file } => {
                let key_pem = std::fs::read_to_string(key_file)?;
                let root_key = RootKeyPair::from_pem(&key_pem)?;
                let service = CapabilityService::new(root_key, Duration::from_secs(ttl));

                let resource_class = DataClass::from_str(&resource);
                let action =
                    Action::from_str(&action).ok_or_else(|| anyhow::anyhow!("Invalid action"))?;

                let token =
                    service.issue_token(subject, resource_class, action, cohort, dataset, None)?;
                println!("{}", token.to_string()?);
            }
            Commands::Verify { token, verifying_key } => {
                let key_bytes = URL_SAFE_NO_PAD.decode(verifying_key)?;
                let key_array: [u8; 32] = key_bytes.as_slice().try_into().map_err(|_| {
                    CapabilityError::KeyError("Invalid verifying key length".to_string())
                })?;
                let verifying_key = VerifyingKey::from_bytes(&key_array)?;
                let token = CapabilityToken::from_string(&token)?;
                token.verify(&verifying_key)?;
                println!("Token valid");
            }
            Commands::Revoke { token_id, key_file } => {
                let key_pem = std::fs::read_to_string(key_file)?;
                let root_key = RootKeyPair::from_pem(&key_pem)?;
                let service = CapabilityService::new(root_key, Duration::from_secs(3600));
                service.revoke_token(&token_id);
                println!("Token revoked");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_root_token_creation_and_verification() {
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key.clone(), Duration::from_secs(3600));

        let token = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                Some("cohort_1".to_string()),
                None,
                None,
            )
            .unwrap();

        assert!(service.verify_token(&token).is_ok());
        assert!(token.has_scope(&DataClass::EegRaw, Action::Read, Some("cohort_1"), None));
        assert!(!token.has_scope(&DataClass::EegRaw, Action::Write, Some("cohort_1"), None));
    }

    #[test]
    fn test_attenuation() {
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key.clone(), Duration::from_secs(3600));

        let parent = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Write,
                Some("cohort_1".to_string()),
                None,
                None,
            )
            .unwrap();

        // Attenuate to read-only
        let child = parent
            .attenuate(
                None,
                Some(Action::Read),
                None,
                None,
                None,
                Duration::from_secs(1800),
                root_key.signing_key(),
            )
            .unwrap();

        assert_eq!(child.action, Action::Read);
        assert_eq!(child.parent_token_id, Some(parent.token_id.clone()));
        assert!(service.verify_token(&child).is_ok());
    }

    #[test]
    fn test_attenuation_cannot_expand_scope() {
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key.clone(), Duration::from_secs(3600));

        let parent = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                Some("cohort_1".to_string()),
                None,
                None,
            )
            .unwrap();

        // Try to expand cohort scope - should fail
        let result = parent.attenuate(
            None,
            None,
            Some("cohort_2".to_string()),
            None,
            None,
            Duration::from_secs(1800),
            root_key.signing_key(),
        );

        assert!(result.is_err());
    }

    #[test]
    fn test_token_serialization() {
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key.clone(), Duration::from_secs(3600));

        let token = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                None,
                None,
                None,
            )
            .unwrap();

        let serialized = token.to_string().unwrap();
        let deserialized = CapabilityToken::from_string(&serialized).unwrap();

        assert_eq!(token.token_id, deserialized.token_id);
        assert_eq!(token.subject, deserialized.subject);
        assert_eq!(token.resource_class, deserialized.resource_class);
    }

    #[test]
    fn test_revocation() {
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key.clone(), Duration::from_secs(3600));

        let token = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                None,
                None,
                None,
            )
            .unwrap();

        assert!(service.verify_token(&token).is_ok());

        service.revoke_token(&token.token_id);
        assert!(service.verify_token(&token).is_err());
    }

    #[test]
    fn test_expiry() {
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key.clone(), Duration::from_millis(10));

        let token = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                None,
                None,
                None,
            )
            .unwrap();

        assert!(service.verify_token(&token).is_ok());

        std::thread::sleep(Duration::from_millis(20));
        assert!(service.verify_token(&token).is_err());
    }

    /// Re-encode a token after editing its JSON, so tests can tamper with a
    /// single field while leaving the signature untouched.
    fn tamper(
        token: &CapabilityToken,
        edit: impl FnOnce(&mut serde_json::Value),
    ) -> CapabilityToken {
        let mut value = serde_json::to_value(token).unwrap();
        edit(&mut value);
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn test_tampered_fields_rejected() {
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key, Duration::from_secs(3600));
        let token = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                Some("cohort_1".to_string()),
                None,
                None,
            )
            .unwrap();
        assert!(service.verify_token(&token).is_ok());

        // Widening the action, the cohort, or the expiry must each invalidate the signature.
        let widened_action = tamper(&token, |v| v["action"] = serde_json::json!("Admin"));
        let widened_cohort = tamper(&token, |v| v["cohort_scope"] = serde_json::json!("cohort_2"));
        let extended_expiry = tamper(&token, |v| {
            v["expiry_ns"] = serde_json::json!(token.expiry_ns + 1_000_000_000_000)
        });
        for forged in [&widened_action, &widened_cohort, &extended_expiry] {
            let err = service.verify_token(forged).unwrap_err();
            assert!(
                matches!(
                    err.downcast_ref::<CapabilityError>(),
                    Some(CapabilityError::InvalidSignature)
                ),
                "tampered token must fail with InvalidSignature, got {err}"
            );
        }
    }

    #[test]
    fn test_token_from_another_root_rejected() {
        let issuer = CapabilityService::new(RootKeyPair::generate(), Duration::from_secs(3600));
        let other = CapabilityService::new(RootKeyPair::generate(), Duration::from_secs(3600));

        let token = issuer
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                None,
                None,
                None,
            )
            .unwrap();

        assert!(issuer.verify_token(&token).is_ok());
        assert!(other.verify_token(&token).is_err());
    }

    #[test]
    fn test_forged_attenuation_rejected() {
        // A holder knows the public root key and the token. They must not be able
        // to mint a child token that the verifier accepts: the child needs a root signature.
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key.clone(), Duration::from_secs(3600));
        let parent = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                None,
                None,
                None,
            )
            .unwrap();

        // Attacker copies the parent's signature onto a widened child.
        let forged = tamper(&parent, |v| {
            v["token_id"] = serde_json::json!("forged-child");
            v["parent_token_id"] = serde_json::json!(parent.token_id);
            v["action"] = serde_json::json!("Admin");
        });
        assert!(service.verify_token(&forged).is_err());

        // A child signed with the wrong key is also rejected.
        let attacker_key = RootKeyPair::generate();
        let attacker_child = parent
            .attenuate(
                None,
                None,
                None,
                None,
                None,
                Duration::from_secs(60),
                root_key.signing_key(),
            )
            .unwrap();
        assert!(service.verify_token(&attacker_child).is_ok());
        let by_attacker = CapabilityToken::new_root(
            "researcher_1".to_string(),
            DataClass::EegRaw,
            Action::Admin,
            Duration::from_secs(60),
            attacker_key.signing_key(),
            None,
            None,
        )
        .unwrap();
        assert!(service.verify_token(&by_attacker).is_err());
    }

    #[test]
    fn test_signature_tamper_is_invalid_signature() {
        let root_key = RootKeyPair::generate();
        let service = CapabilityService::new(root_key, Duration::from_secs(3600));
        let token = service
            .issue_token(
                "researcher_1".to_string(),
                DataClass::EegRaw,
                Action::Read,
                None,
                None,
                None,
            )
            .unwrap();

        // Flipping a character of the signature (not a fully-random garbage token)
        // must be rejected as an invalid signature.
        let bad = tamper(&token, |v| {
            let sig = v["signature"].as_str().unwrap().to_string();
            let mut chars: Vec<char> = sig.chars().collect();
            chars[0] = if chars[0] == 'A' { 'B' } else { 'A' };
            v["signature"] = serde_json::json!(chars.into_iter().collect::<String>());
        });
        let err = service.verify_token(&bad).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<CapabilityError>(),
            Some(CapabilityError::InvalidSignature)
        ));
    }

    /// Phase 4 capability extension: a token can be attenuated to a specific
    /// connectome node (graph-traversal scope), and `assert_node_access` enforces
    /// it — e.g. read a subject's derived tau-diffusion node but not the raw imaging.
    #[test]
    fn test_graph_traversal_node_scope() {
        let root_key = RootKeyPair::generate();
        let verifier = CapabilityVerifier::new(root_key.clone());

        let broad = CapabilityToken::new_root(
            "researcher_1".to_string(),
            DataClass::StructuralMri,
            Action::Read,
            Duration::from_secs(3600),
            root_key.signing_key(),
            None,
            None,
        )
        .unwrap();

        // Attenuate to exactly the derived tau-diffusion node.
        let scoped = broad
            .attenuate(
                None,
                None,
                None,
                None,
                Some(vec!["tau_diffusion_l".to_string()]),
                Duration::from_secs(1800),
                root_key.signing_key(),
            )
            .unwrap();

        assert!(verifier.assert_node_access(&scoped, "tau_diffusion_l").is_ok());
        assert!(verifier.assert_node_access(&scoped, "raw_t1_l").is_err());

        // Attenuation cannot expand the node set beyond the parent's scope.
        assert!(scoped
            .attenuate(
                None,
                None,
                None,
                None,
                Some(vec!["tau_diffusion_l".to_string(), "raw_t1_l".to_string()]),
                Duration::from_secs(1800),
                root_key.signing_key(),
            )
            .is_err());

        // A token without a node scope has no node-level restriction.
        assert!(verifier.assert_node_access(&broad, "raw_t1_l").is_ok());
    }
}
