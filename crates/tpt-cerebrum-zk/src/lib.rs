//! tpt-cerebrum-zk: Zero-knowledge proof system for cognitive data (parallel R&D track)
//!
//! This crate implements genuine ZK-SNARK circuits for proving graph-theoretic metrics
//! without revealing the underlying connectivity matrix. This is a non-blocking parallel
//! R&D track that never gates Phase 1 delivery.
//!
//! Target use case: Prove correctness of computed graph-theoretical metrics (modularity,
//! small-worldness, rich-club coefficient) derived from a subject's connectome, without
//! revealing the underlying structural/functional connectivity matrix.

#![allow(dead_code)]

use std::collections::HashMap;

use anyhow::Result;
use ark_bn254::{Bn254, Fr};
use ark_groth16::{Groth16, Proof, ProvingKey, VerifyingKey, prepare_verifying_key};
use ark_r1cs_std::{
    alloc::AllocVar,
    eq::EqGadget,
    fields::fp::FpVar,
    prelude::*,
};
use ark_relations::r1cs::{ConstraintSynthesizer, ConstraintSystem, ConstraintSystemRef, SynthesisError};
use ark_serialize::{CanonicalDeserialize, CanonicalSerialize, Compress, Validate};
use ark_snark::SNARK;
use blake3::Hasher as Blake3Hasher;
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Errors for ZK operations
#[derive(Error, Debug)]
pub enum ZkError {
    #[error("Circuit synthesis failed: {0}")]
    CircuitError(String),
    #[error("Proving key generation failed: {0}")]
    ProvingKeyError(String),
    #[error("Proof generation failed: {0}")]
    ProofGenerationError(String),
    #[error("Proof verification failed: {0}")]
    VerificationError(String),
    #[error("Serialization error: {0}")]
    SerializationError(String),
    #[error("Trusted setup required but not available")]
    TrustedSetupRequired,
    #[error("Invalid public inputs: {0}")]
    InvalidPublicInputs(String),
    #[error("Circuit type is not implemented: {0}")]
    UnsupportedCircuit(String),
}

/// ZK-SNARK proof system configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZkConfig {
    pub curve: CurveType,
    pub trusted_setup: bool,
    pub proving_key_path: Option<String>,
    pub verifying_key_path: Option<String>,
    pub max_constraints: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CurveType {
    Bn254,
    Bls12_381,
}

impl Default for ZkConfig {
    fn default() -> Self {
        Self {
            curve: CurveType::Bn254,
            trusted_setup: true,
            proving_key_path: None,
            verifying_key_path: None,
            max_constraints: 1_000_000,
        }
    }
}

/// A ZK-SNARK proof with metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZkProof {
    pub proof_id: String,
    pub circuit_type: CircuitType,
    pub proof: Vec<u8>,           // Serialized Groth16 proof
    pub public_inputs: Vec<u8>,   // Serialized public inputs
    pub verifying_key_hash: String,
    pub created_at: DateTime<Utc>,
    pub metadata: HashMap<String, String>,
}

/// Number of R1CS constraints a circuit produces. Groth16 keys are bound to this shape.
fn circuit_shape<C: ConstraintSynthesizer<Fr>>(circuit: C) -> Result<usize> {
    let cs = ConstraintSystem::<Fr>::new_ref();
    circuit
        .generate_constraints(cs.clone())
        .map_err(|e| ZkError::CircuitError(e.to_string()))?;
    Ok(cs.num_constraints())
}

/// Circuits that expose their public inputs so proofs can be serialized and
/// verified without re-synthesizing the constraint system.
pub trait PublicInputs {
    /// Returns the public input values in the order they are allocated.
    fn public_inputs(&self) -> Vec<Fr>;
}

/// Circuit types for different proof statements
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CircuitType {
    /// Prove graph has exactly N edges
    EdgeCount,
    /// Prove modularity value is correct
    Modularity,
    /// Prove small-worldness value is correct
    SmallWorldness,
    /// Prove rich-club coefficient is correct
    RichClub,
    /// Prove graph is connected
    Connectedness,
    /// Prove simulation-derived aggregate outputs (mean + L2 energy) without
    /// revealing the raw per-sample trajectory
    SimulationAggregate,
    /// Custom circuit
    Custom,
}

impl CircuitType {
    /// Whether this circuit type has a working statement. Unimplemented types are
    /// refused by [`ZkSystem`] at setup, load, prove and verify time, so no key or
    /// proof can be produced for a statement that is not actually enforced.
    pub fn is_implemented(self) -> bool {
        matches!(
            self,
            CircuitType::EdgeCount
                | CircuitType::Modularity
                | CircuitType::RichClub
                | CircuitType::SimulationAggregate
        )
    }

    fn ensure_implemented(self) -> Result<()> {
        if self.is_implemented() {
            Ok(())
        } else {
            Err(ZkError::UnsupportedCircuit(format!("{:?}", self)).into())
        }
    }
}

/// Proving key and verifying key pair
#[derive(Debug, Clone)]
pub struct KeyPair {
    pub proving_key: ProvingKey<Bn254>,
    pub verifying_key: VerifyingKey<Bn254>,
    pub verifying_key_hash: String,
}

/// The ZK proof system
pub struct ZkSystem {
    config: ZkConfig,
    keys: RwLock<HashMap<CircuitType, KeyPair>>,
    /// Constraint count of the circuit each key was generated for. `None` when the
    /// key was loaded from disk, where the circuit shape is not known.
    key_shapes: RwLock<HashMap<CircuitType, Option<usize>>>,
    proof_cache: RwLock<HashMap<String, ZkProof>>,
}

impl ZkSystem {
    /// Create a new ZK system
    pub fn new(config: ZkConfig) -> Self {
        Self {
            config,
            keys: RwLock::new(HashMap::new()),
            key_shapes: RwLock::new(HashMap::new()),
            proof_cache: RwLock::new(HashMap::new()),
        }
    }

    /// Generate proving/verifying keys for a circuit (trusted setup)
    pub fn setup<C: ConstraintSynthesizer<Fr> + Clone>(
        &self,
        circuit_type: CircuitType,
        circuit: C,
    ) -> Result<KeyPair> {
        circuit_type.ensure_implemented()?;
        let shape = circuit_shape(circuit.clone())?;
        let mut rng = ark_std::rand::thread_rng();

        let (pk, vk) = Groth16::<Bn254>::circuit_specific_setup(circuit, &mut rng)
            .map_err(|e| ZkError::ProvingKeyError(e.to_string()))?;

        // Compute verifying key hash
        let mut vk_bytes = Vec::new();
        vk.serialize_compressed(&mut vk_bytes)?;
        let vk_hash = self.hash_bytes(&vk_bytes);

        let key_pair = KeyPair {
            proving_key: pk,
            verifying_key: vk,
            verifying_key_hash: vk_hash,
        };

        self.keys.write().insert(circuit_type, key_pair.clone());
        self.key_shapes.write().insert(circuit_type, Some(shape));
        Ok(key_pair)
    }

    /// Run setup for `circuit` unless a key for its exact size is already installed.
    ///
    /// Re-running setup for a different size replaces the key for that circuit type,
    /// so proofs made under the previous key no longer verify against this system.
    pub fn ensure_key_for<C: ConstraintSynthesizer<Fr> + Clone>(
        &self,
        circuit_type: CircuitType,
        circuit: C,
    ) -> Result<()> {
        let shape = circuit_shape(circuit.clone())?;
        let current = self.key_shapes.read().get(&circuit_type).cloned();
        let installed = self.keys.read().contains_key(&circuit_type);
        if !installed || current != Some(Some(shape)) {
            self.setup(circuit_type, circuit)?;
        }
        Ok(())
    }

    /// Load keys from disk
    pub fn load_keys(&self, circuit_type: CircuitType, pk_path: &str, vk_path: &str) -> Result<()> {
        circuit_type.ensure_implemented()?;
        let pk_bytes = std::fs::read(pk_path)?;
        let vk_bytes = std::fs::read(vk_path)?;

        let pk = ProvingKey::<Bn254>::deserialize_compressed(&pk_bytes[..])?;
        let vk = VerifyingKey::<Bn254>::deserialize_compressed(&vk_bytes[..])?;

        let vk_hash = self.hash_bytes(&vk_bytes);

        let key_pair = KeyPair {
            proving_key: pk,
            verifying_key: vk,
            verifying_key_hash: vk_hash,
        };

        self.keys.write().insert(circuit_type, key_pair);
        self.key_shapes.write().insert(circuit_type, None);
        Ok(())
    }

    /// Generate a proof for a circuit
    pub fn prove<C: ConstraintSynthesizer<Fr> + Clone + PublicInputs>(
        &self,
        circuit_type: CircuitType,
        circuit: C,
    ) -> Result<ZkProof> {
        circuit_type.ensure_implemented()?;
        let keys = self.keys.read();
        let key_pair = keys.get(&circuit_type)
            .ok_or_else(|| ZkError::ProvingKeyError(format!("No keys for circuit type {:?}", circuit_type)))?;

        // Refuse false statements before proving. Groth16 panics on an unsatisfied
        // witness in debug builds, so check satisfiability here and return an error.
        let cs = ConstraintSystem::<Fr>::new_ref();
        circuit
            .clone()
            .generate_constraints(cs.clone())
            .map_err(|e| ZkError::CircuitError(e.to_string()))?;
        // A key is bound to one circuit size. Refuse a circuit of another size
        // rather than letting Groth16 fail on the mismatched constraint shape.
        if let Some(Some(expected)) = self.key_shapes.read().get(&circuit_type) {
            if *expected != cs.num_constraints() {
                return Err(ZkError::ProvingKeyError(format!(
                    "key for {:?} was generated for {} constraints, circuit has {}; run setup for this size",
                    circuit_type, expected, cs.num_constraints()
                ))
                .into());
            }
        }
        if !cs.is_satisfied().map_err(|e| ZkError::CircuitError(e.to_string()))? {
            return Err(ZkError::ProofGenerationError(
                "witness does not satisfy the circuit; the claimed statement is false".into(),
            )
            .into());
        }

        let public_inputs = circuit.public_inputs();
        let public_inputs_bytes = serialize_fr_vec(&public_inputs)?;

        let mut rng = ark_std::rand::thread_rng();

        let proof = Groth16::<Bn254>::prove(&key_pair.proving_key, circuit, &mut rng)
            .map_err(|e| ZkError::ProofGenerationError(e.to_string()))?;

        // Serialize proof and public inputs
        let mut proof_bytes = Vec::new();
        proof.serialize_compressed(&mut proof_bytes)?;

        let zk_proof = ZkProof {
            proof_id: Uuid::new_v4().to_string(),
            circuit_type,
            proof: proof_bytes,
            public_inputs: public_inputs_bytes,
            verifying_key_hash: key_pair.verifying_key_hash.clone(),
            created_at: Utc::now(),
            metadata: HashMap::new(),
        };

        self.proof_cache.write().insert(zk_proof.proof_id.clone(), zk_proof.clone());
        Ok(zk_proof)
    }

    /// Verify a proof
    pub fn verify(&self, zk_proof: &ZkProof) -> Result<bool> {
        zk_proof.circuit_type.ensure_implemented()?;
        let keys = self.keys.read();
        let key_pair = keys.get(&zk_proof.circuit_type)
            .ok_or_else(|| ZkError::VerificationError(format!("No verifying key for circuit type {:?}", zk_proof.circuit_type)))?;

        // Verify the verifying key hash matches
        if zk_proof.verifying_key_hash != key_pair.verifying_key_hash {
            return Err(ZkError::VerificationError("Verifying key hash mismatch".to_string()).into());
        }

        // Deserialize proof
        let proof = Proof::<Bn254>::deserialize_compressed(&zk_proof.proof[..])?;

        // Deserialize public inputs
        let public_inputs = deserialize_fr_vec(&zk_proof.public_inputs)?;

        // Prepare verifying key
        let pvk = prepare_verifying_key(&key_pair.verifying_key);

        // Verify
        let result = Groth16::<Bn254>::verify_with_processed_vk(&pvk, &public_inputs, &proof)
            .map_err(|e| ZkError::VerificationError(e.to_string()))?;

        Ok(result)
    }

    /// Get a cached proof
    pub fn get_proof(&self, proof_id: &str) -> Option<ZkProof> {
        self.proof_cache.read().get(proof_id).cloned()
    }

    /// Hash bytes with Blake3
    fn hash_bytes(&self, bytes: &[u8]) -> String {
        let mut hasher = Blake3Hasher::new();
        hasher.update(bytes);
        hex::encode(hasher.finalize().as_bytes())
    }
}

/// Serialize a vector of field elements for storage in a proof's public-input blob.
fn serialize_fr_vec(v: &[Fr]) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    v.serialize_with_mode(&mut buf, Compress::Yes).map_err(|e| ZkError::SerializationError(e.to_string()))?;
    Ok(buf)
}

/// Deserialize a vector of field elements from a proof's public-input blob.
fn deserialize_fr_vec(bytes: &[u8]) -> Result<Vec<Fr>> {
    Ok(Vec::<Fr>::deserialize_with_mode(&bytes[..], Compress::Yes, Validate::Yes)
        .map_err(|e| ZkError::SerializationError(e.to_string()))?)
}

/// Map a signed integer into the BN254 scalar field.
///
/// `Fr` only implements `From<u64>`; negative simulation samples (LFP in mV, etc.)
/// must be represented as `p - |v|`. `Fr` is `Copy`, so the closure below can move
/// the value into the witness generator.
fn fr_from_i64(v: i64) -> Fr {
    if v < 0 {
        -Fr::from((-v) as u64)
    } else {
        Fr::from(v as u64)
    }
}

/// Allocates one private adjacency bit as a boolean witness. `Boolean::new_witness`
/// enforces booleanness, so a prover cannot place a non-{0,1} value in the matrix.
fn alloc_bit(cs: &ConstraintSystemRef<Fr>, b: bool) -> Result<Boolean<Fr>, SynthesisError> {
    Boolean::new_witness(cs.clone(), || Ok(b))
}

/// Allocates the upper triangle of a symmetric adjacency matrix as witnesses and
/// mirrors each entry. Symmetry and a zero diagonal (no self-loops) are therefore
/// structural, not separately prover-supplied.
fn symmetric_adjacency(
    cs: &ConstraintSystemRef<Fr>,
    adjacency: &[Vec<bool>],
    n: usize,
) -> Result<Vec<Vec<FpVar<Fr>>>, SynthesisError> {
    let mut a = vec![vec![FpVar::<Fr>::zero(); n]; n];
    for i in 0..n {
        for j in (i + 1)..n {
            let v = FpVar::from(alloc_bit(cs, adjacency[i][j])?);
            a[i][j] = v.clone();
            a[j][i] = v;
        }
    }
    Ok(a)
}

/// Shape check shared by the graph circuits. A malformed matrix cannot be
/// synthesised, so it is rejected instead of silently truncated.
fn graph_shape_ok(adjacency: &[Vec<bool>], n: usize) -> bool {
    adjacency.len() == n && adjacency.iter().all(|row| row.len() == n)
}

/// Degree of each node: the row sums of the symmetric adjacency.
fn degrees(a: &[Vec<FpVar<Fr>>]) -> Vec<FpVar<Fr>> {
    a.iter()
        .map(|row| {
            let mut d = FpVar::<Fr>::zero();
            for v in row {
                d += v;
            }
            d
        })
        .collect()
}

/// Toy circuit: Prove a graph has exactly N edges without revealing the adjacency matrix
#[derive(Debug, Clone)]
pub struct EdgeCountCircuit {
    /// Private: adjacency matrix (flattened, upper triangular only for undirected)
    pub adjacency: Vec<bool>,
    /// Public: expected edge count
    pub expected_count: usize,
    /// Number of nodes
    pub num_nodes: usize,
}

impl PublicInputs for EdgeCountCircuit {
    fn public_inputs(&self) -> Vec<Fr> {
        // Each undirected edge appears once in the flattened upper-triangular
        // adjacency, so the public statement is simply the edge count.
        vec![Fr::from(self.expected_count as u64)]
    }
}

impl ConstraintSynthesizer<Fr> for EdgeCountCircuit {
    fn generate_constraints(self, cs: ConstraintSystemRef<Fr>) -> Result<(), SynthesisError> {
        let expected = FpVar::new_input(cs.clone(), || Ok(Fr::from(self.expected_count as u64)))?;

        // Each entry is a boolean witness, so the sum counts edges exactly.
        let mut sum = FpVar::<Fr>::zero();
        for &b in &self.adjacency {
            sum += FpVar::from(alloc_bit(&cs, b)?);
        }

        sum.enforce_equal(&expected)?;
        Ok(())
    }
}

/// Modularity circuit.
///
/// Newman's modularity with `M = 2m` (the sum of all degrees) is
///
/// `Q = (1/M) Σ_ij (A_ij − k_i·k_j / M) · δ(c_i, c_j) = T / M²`,
///
/// where `T = Σ_ij δ(c_i, c_j) · (M·A_ij − k_i·k_j)` is an integer. The circuit
/// proves that the public `M` and `T` are the values computed from the private
/// symmetric adjacency matrix and the private community labels. A verifier then
/// obtains `Q = T / M²` exactly, with no fixed-point rounding.
///
/// The partition itself stays private. The verifier learns only `M`, `T`, and the
/// node count implied by the proof's shape.
#[derive(Debug, Clone)]
pub struct ModularityCircuit {
    /// Private: symmetric adjacency matrix with a zero diagonal (no self-loops).
    pub adjacency: Vec<Vec<bool>>,
    /// Private: community label of each node.
    pub communities: Vec<usize>,
    /// Public: `M = 2m`, the sum of all node degrees.
    pub expected_total_degree: u64,
    /// Public: `T = Σ_ij δ(c_i,c_j)·(M·A_ij − k_i·k_j)`, so that `Q = T / M²`.
    pub expected_numerator: i64,
    /// Number of nodes.
    pub num_nodes: usize,
    /// Number of distinct community labels (informational; not constrained).
    pub num_communities: usize,
}

impl ModularityCircuit {
    /// Builds the circuit for a graph, computing the public statement natively.
    ///
    /// Rejects matrices that are not square, not symmetric, or that contain self-loops.
    pub fn from_graph(adjacency: Vec<Vec<bool>>, communities: Vec<usize>) -> Result<Self> {
        let n = adjacency.len();
        if !graph_shape_ok(&adjacency, n) || communities.len() != n {
            return Err(ZkError::CircuitError("adjacency must be square and match the community vector".into()).into());
        }
        for i in 0..n {
            if adjacency[i][i] {
                return Err(ZkError::CircuitError("self-loops are not supported".into()).into());
            }
            for j in (i + 1)..n {
                if adjacency[i][j] != adjacency[j][i] {
                    return Err(ZkError::CircuitError("adjacency must be symmetric".into()).into());
                }
            }
        }

        let deg: Vec<i64> = adjacency
            .iter()
            .map(|row| row.iter().filter(|&&b| b).count() as i64)
            .collect();
        let m = deg.iter().sum::<i64>();

        let mut t = 0i64;
        for i in 0..n {
            for j in 0..n {
                if communities[i] == communities[j] {
                    let a = i64::from(adjacency[i][j]);
                    t += m * a - deg[i] * deg[j];
                }
            }
        }

        let mut labels = communities.clone();
        labels.sort_unstable();
        labels.dedup();

        Ok(Self {
            adjacency,
            communities,
            expected_total_degree: m as u64,
            expected_numerator: t,
            num_nodes: n,
            num_communities: labels.len(),
        })
    }

    /// Modularity `Q = T / M²` implied by the public statement.
    pub fn modularity(&self) -> f64 {
        let m = self.expected_total_degree as f64;
        if m == 0.0 {
            0.0
        } else {
            self.expected_numerator as f64 / (m * m)
        }
    }
}

impl PublicInputs for ModularityCircuit {
    fn public_inputs(&self) -> Vec<Fr> {
        vec![Fr::from(self.expected_total_degree), fr_from_i64(self.expected_numerator)]
    }
}

impl ConstraintSynthesizer<Fr> for ModularityCircuit {
    fn generate_constraints(self, cs: ConstraintSystemRef<Fr>) -> Result<(), SynthesisError> {
        let n = self.num_nodes;
        if !graph_shape_ok(&self.adjacency, n) || self.communities.len() != n {
            return Err(SynthesisError::Unsatisfiable);
        }

        // Public statement: M, then T.
        let m_pub = FpVar::new_input(cs.clone(), || Ok(Fr::from(self.expected_total_degree)))?;
        let t_pub = FpVar::new_input(cs.clone(), || Ok(fr_from_i64(self.expected_numerator)))?;

        // Private graph and partition.
        let a = symmetric_adjacency(&cs, &self.adjacency, n)?;
        let comm: Vec<FpVar<Fr>> = self
            .communities
            .iter()
            .map(|&c| FpVar::new_witness(cs.clone(), || Ok(Fr::from(c as u64))))
            .collect::<Result<_, _>>()?;

        // M must equal the sum of all degrees, which is the sum of all matrix entries.
        let deg = degrees(&a);
        let mut total = FpVar::<Fr>::zero();
        for d in &deg {
            total += d;
        }
        total.enforce_equal(&m_pub)?;

        // T = Σ_ij δ(c_i,c_j) · (M·A_ij − k_i·k_j). Diagonal terms are included,
        // matching the native computation in `from_graph`.
        let mut t = FpVar::<Fr>::zero();
        for i in 0..n {
            for j in 0..n {
                let same = FpVar::from(comm[i].is_eq(&comm[j])?);
                let term = &m_pub * &a[i][j] - &deg[i] * &deg[j];
                t += &same * &term;
            }
        }
        t.enforce_equal(&t_pub)?;

        Ok(())
    }
}

/// Circuit for proving small-worldness.
///
/// **Not implemented.** Small-worldness needs the characteristic path length, which
/// means verifying shortest paths inside the circuit. That is not built yet, so this
/// circuit has no constraints that prove the metric. `generate_constraints` always
/// fails, and [`ZkSystem`] refuses to set up, prove or verify this circuit type.
#[derive(Debug, Clone)]
pub struct SmallWorldnessCircuit {
    /// Private: adjacency matrix
    pub adjacency: Vec<Vec<bool>>,
    /// Public: expected small-worldness (scaled)
    pub expected_sw: i32,
    /// Number of nodes
    pub num_nodes: usize,
}

impl PublicInputs for SmallWorldnessCircuit {
    fn public_inputs(&self) -> Vec<Fr> {
        vec![Fr::from(self.expected_sw as u64)]
    }
}

impl ConstraintSynthesizer<Fr> for SmallWorldnessCircuit {
    fn generate_constraints(self, _cs: ConstraintSystemRef<Fr>) -> Result<(), SynthesisError> {
        // Defence in depth: never produce constraints that look like a proof.
        Err(SynthesisError::Unsatisfiable)
    }
}

/// Rich-club circuit.
///
/// For a degree threshold `k`, the rich-club coefficient is
/// `φ(k) = 2·E_k / (N_k·(N_k − 1))`, where `N_k` counts nodes with degree `> k` and
/// `E_k` counts edges between them. The circuit proves that the public `N_k` and
/// `E_k` match the private graph. The verifier then computes `φ(k)` from them.
#[derive(Debug, Clone)]
pub struct RichClubCircuit {
    /// Private: symmetric adjacency matrix with a zero diagonal.
    pub adjacency: Vec<Vec<bool>>,
    /// Public: degree threshold `k`.
    pub degree_threshold: usize,
    /// Public: `N_k`, the number of nodes with degree `> k`.
    pub expected_members: u64,
    /// Public: `E_k`, the number of edges among those nodes.
    pub expected_edges: u64,
    /// Number of nodes.
    pub num_nodes: usize,
}

impl RichClubCircuit {
    /// Builds the circuit for a graph at threshold `k`, computing `N_k` and `E_k` natively.
    pub fn from_graph(adjacency: Vec<Vec<bool>>, degree_threshold: usize) -> Result<Self> {
        let n = adjacency.len();
        if !graph_shape_ok(&adjacency, n) {
            return Err(ZkError::CircuitError("adjacency must be square".into()).into());
        }
        for i in 0..n {
            if adjacency[i][i] {
                return Err(ZkError::CircuitError("self-loops are not supported".into()).into());
            }
            for j in (i + 1)..n {
                if adjacency[i][j] != adjacency[j][i] {
                    return Err(ZkError::CircuitError("adjacency must be symmetric".into()).into());
                }
            }
        }

        let deg: Vec<usize> = adjacency
            .iter()
            .map(|row| row.iter().filter(|&&b| b).count())
            .collect();
        let member: Vec<bool> = deg.iter().map(|&d| d > degree_threshold).collect();
        let members = member.iter().filter(|&&b| b).count() as u64;
        let mut edges = 0u64;
        for i in 0..n {
            for j in (i + 1)..n {
                if member[i] && member[j] && adjacency[i][j] {
                    edges += 1;
                }
            }
        }

        Ok(Self {
            adjacency,
            degree_threshold,
            expected_members: members,
            expected_edges: edges,
            num_nodes: n,
        })
    }

    /// Rich-club coefficient `φ(k) = 2·E_k / (N_k·(N_k − 1))`, or `0.0` if `N_k < 2`.
    pub fn coefficient(&self) -> f64 {
        let nk = self.expected_members as f64;
        if nk < 2.0 {
            0.0
        } else {
            2.0 * self.expected_edges as f64 / (nk * (nk - 1.0))
        }
    }
}

impl PublicInputs for RichClubCircuit {
    fn public_inputs(&self) -> Vec<Fr> {
        vec![
            Fr::from(self.degree_threshold as u64),
            Fr::from(self.expected_members),
            Fr::from(self.expected_edges),
        ]
    }
}

impl ConstraintSynthesizer<Fr> for RichClubCircuit {
    fn generate_constraints(self, cs: ConstraintSystemRef<Fr>) -> Result<(), SynthesisError> {
        let n = self.num_nodes;
        if !graph_shape_ok(&self.adjacency, n) {
            return Err(SynthesisError::Unsatisfiable);
        }

        // Public statement: k, then N_k, then E_k.
        let k_pub = FpVar::new_input(cs.clone(), || Ok(Fr::from(self.degree_threshold as u64)))?;
        let members_pub = FpVar::new_input(cs.clone(), || Ok(Fr::from(self.expected_members)))?;
        let edges_pub = FpVar::new_input(cs.clone(), || Ok(Fr::from(self.expected_edges)))?;

        let a = symmetric_adjacency(&cs, &self.adjacency, n)?;
        let deg = degrees(&a);

        // g_i = 1 iff deg_i > k. `is_cmp` is a full comparison gadget, so the
        // indicator is forced to be correct, not just a boolean the prover chose.
        let g: Vec<Boolean<Fr>> = deg
            .iter()
            .map(|d| d.is_cmp(&k_pub, std::cmp::Ordering::Greater, false))
            .collect::<Result<_, _>>()?;
        let g_fp: Vec<FpVar<Fr>> = g.iter().map(|b| FpVar::from(b.clone())).collect();

        let mut members = FpVar::<Fr>::zero();
        for gi in &g_fp {
            members += gi;
        }
        members.enforce_equal(&members_pub)?;

        // E_k = Σ_{i<j} A_ij · g_i · g_j.
        let mut edges = FpVar::<Fr>::zero();
        for i in 0..n {
            for j in (i + 1)..n {
                let ag = &a[i][j] * &g_fp[i];
                edges += &ag * &g_fp[j];
            }
        }
        edges.enforce_equal(&edges_pub)?;

        Ok(())
    }
}

/// Circuit for proving simulation-derived aggregate outputs without revealing the
/// raw per-sample trajectory.
///
/// This is the Phase 3 ZK extension: instead of proving a graph-theoretic metric,
/// it proves properties of a simulation's time-series output (e.g. the macro-scale
/// LFP/EEG proxy produced by `run_simulation` / `run_neural_mass`). The verifier
/// learns only the *aggregate* moments — the sample count `n`, the sum `S` (so the
/// mean is `S/n`), and the L2 energy `E = Σ vᵢ²` — while the individual samples
/// `vᵢ` stay private. Binding the vector to two moments (`S` and `E`) makes the
/// statement strictly stronger than a single-mean proof: the prover must know a
/// vector whose first two moments match, not merely any vector with the right mean.
///
/// Values are fixed-point scaled integers (`vᵢ * scale` rounded) so they live in
/// the prime field cleanly. The public statement is `(n, S, E)`.
#[derive(Debug, Clone)]
pub struct SimulationAggregateCircuit {
    /// Private: the time-series, scaled to integers.
    pub values_scaled: Vec<i64>,
    /// Public: number of samples.
    pub n: u64,
    /// Public: sum of the scaled values (so the mean is sum / n).
    pub sum_scaled: i64,
    /// Public: sum of squares of the scaled values (L2 energy).
    pub l2_scaled: i64,
}

impl PublicInputs for SimulationAggregateCircuit {
    fn public_inputs(&self) -> Vec<Fr> {
        vec![Fr::from(self.n), Fr::from(self.sum_scaled), Fr::from(self.l2_scaled)]
    }
}

impl ConstraintSynthesizer<Fr> for SimulationAggregateCircuit {
    fn generate_constraints(self, cs: ConstraintSystemRef<Fr>) -> Result<(), SynthesisError> {
        // Public inputs.
        let n_pub = FpVar::new_input(cs.clone(), || Ok(Fr::from(self.n)))?;
        let sum_pub = FpVar::new_input(cs.clone(), || Ok(fr_from_i64(self.sum_scaled)))?;
        let l2_pub = FpVar::new_input(cs.clone(), || Ok(fr_from_i64(self.l2_scaled)))?;

        // Private time-series samples.
        let vs: Vec<FpVar<Fr>> = self
            .values_scaled
            .iter()
            .map(|&v| {
                let fv = fr_from_i64(v);
                FpVar::new_witness(cs.clone(), move || Ok(fv))
            })
            .collect::<Result<Vec<_>, _>>()?;

        // Enforce Σ vᵢ == S.
        let mut sum = FpVar::zero();
        for v in &vs {
            sum += v;
        }
        sum.enforce_equal(&sum_pub)?;

        // Enforce Σ vᵢ² == E.
        let mut l2 = FpVar::zero();
        for v in &vs {
            let sq = v.square()?;
            l2 += sq;
        }
        l2.enforce_equal(&l2_pub)?;

        // Bind n to the witness length so a prover cannot pad or truncate the series.
        n_pub.enforce_equal(&FpVar::constant(Fr::from(vs.len() as u64)))?;

        Ok(())
    }
}

/// Benchmark utilities
pub mod benchmark {
    use super::*;
    use std::time::Instant;

    /// Benchmark proving time for a circuit
    pub fn benchmark_prove<C: ConstraintSynthesizer<Fr> + Clone + PublicInputs>(
        zk_system: &ZkSystem,
        circuit_type: CircuitType,
        circuit: C,
        iterations: usize,
    ) -> Result<BenchmarkResult> {
        let mut times = Vec::new();

        for _ in 0..iterations {
            let start = Instant::now();
            let _proof = zk_system.prove(circuit_type, circuit.clone())?;
            times.push(start.elapsed());
        }

        let total: std::time::Duration = times.iter().sum();
        let avg = total / iterations as u32;
        let min = *times.iter().min().unwrap();
        let max = *times.iter().max().unwrap();

        Ok(BenchmarkResult {
            circuit_type,
            iterations,
            avg_time: avg,
            min_time: min,
            max_time: max,
            total_time: total,
        })
    }

    /// Benchmark verification time
    pub fn benchmark_verify(
        zk_system: &ZkSystem,
        proof: &ZkProof,
        iterations: usize,
    ) -> Result<BenchmarkResult> {
        let mut times = Vec::new();

        for _ in 0..iterations {
            let start = Instant::now();
            let _result = zk_system.verify(proof)?;
            times.push(start.elapsed());
        }

        let total: std::time::Duration = times.iter().sum();
        let avg = total / iterations as u32;
        let min = *times.iter().min().unwrap();
        let max = *times.iter().max().unwrap();

        Ok(BenchmarkResult {
            circuit_type: proof.circuit_type,
            iterations,
            avg_time: avg,
            min_time: min,
            max_time: max,
            total_time: total,
        })
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct BenchmarkResult {
        pub circuit_type: CircuitType,
        pub iterations: usize,
        pub avg_time: std::time::Duration,
        pub min_time: std::time::Duration,
        pub max_time: std::time::Duration,
        pub total_time: std::time::Duration,
    }
}

/// Feasibility spike: prove a trivial graph statistic
pub fn run_feasibility_spike() -> Result<()> {
    println!("Running ZK-SNARK feasibility spike...");

    let config = ZkConfig::default();
    let zk_system = ZkSystem::new(config);

    // Create a small test graph: 4 nodes, 3 edges (a path)
    let num_nodes = 4;
    let adjacency = vec![
        vec![false, true, false, false],
        vec![true, false, true, false],
        vec![false, true, false, true],
        vec![false, false, true, false],
    ];

    // Flatten upper triangular for undirected graph
    let mut flat_adj = Vec::new();
    for i in 0..num_nodes {
        for j in i+1..num_nodes {
            flat_adj.push(adjacency[i][j]);
        }
    }

    let expected_count = 3; // 3 edges in the path

    let circuit = EdgeCountCircuit {
        adjacency: flat_adj,
        expected_count,
        num_nodes,
    };

    // Setup (trusted setup)
    println!("Generating proving/verifying keys...");
    let start = Instant::now();
        let _key_pair = zk_system.setup(CircuitType::EdgeCount, circuit.clone())?;
    println!("Setup took: {:?}", start.elapsed());

    // Prove
    println!("Generating proof...");
    let start = Instant::now();
    let proof = zk_system.prove(CircuitType::EdgeCount, circuit)?;
    println!("Proving took: {:?}", start.elapsed());

    // Verify
    println!("Verifying proof...");
    let start = Instant::now();
    let valid = zk_system.verify(&proof)?;
    println!("Verification took: {:?}", start.elapsed());
    println!("Proof valid: {}", valid);

    assert!(valid);
    println!("Feasibility spike passed!");
    Ok(())
}

use std::time::Instant;

/// Optional verified-export code path (feature `verified-export`).
///
/// Wraps a computed graph-theoretic metric into a [`VerifiedExport`] bundle: a
/// ZK-SNARK proof that the metric was computed correctly over the *private*
/// connectome, without revealing the connectivity matrix. The standard query
/// path does NOT call this — it is invoked only when a consumer explicitly
/// requests a verified export, keeping the ZK track non-blocking per the
/// Phase 0 ADR (TODO.md Phase 1: "first real proof target ... integrated as an
/// optional verified-export code path").
#[cfg(feature = "verified-export")]
pub mod verified_export {
    use super::*;

    /// A verified, exportable metric bundle.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct VerifiedExport {
        pub circuit_type: CircuitType,
        pub proof: ZkProof,
        /// Human-readable metric label (e.g. "edge_count").
        pub metric_label: String,
        /// The public metric value the proof attests to.
        pub public_value: u64,
        pub subject_id: String,
    }

    /// Flatten an undirected adjacency matrix to its upper-triangular entries.
    pub fn flatten_upper_tri(adj: &[Vec<bool>]) -> Vec<bool> {
        let n = adj.len();
        let mut out = Vec::with_capacity(n.saturating_mul(n) / 2);
        for i in 0..n {
            for j in (i + 1)..n {
                out.push(adj[i][j]);
            }
        }
        out
    }

    /// Produce a verified export attesting that `adjacency` has exactly
    /// `edge_count` edges, without revealing the matrix.
    ///
    /// Groth16 circuit-specific setup binds the proving/verifying keys to the
    /// circuit's constraint *shape* (which scales with the adjacency length),
    /// so keys are installed from the actual circuit the caller supplies rather
    /// than a size-mismatched placeholder.
    pub fn export_edge_count(
        zk: &ZkSystem,
        subject_id: &str,
        adjacency: &[Vec<bool>],
        edge_count: usize,
    ) -> Result<VerifiedExport> {
        let circuit = EdgeCountCircuit {
            adjacency: flatten_upper_tri(adjacency),
            expected_count: edge_count,
            num_nodes: adjacency.len(),
        };
        zk.ensure_key_for(CircuitType::EdgeCount, circuit.clone())?;
        let proof = zk.prove(CircuitType::EdgeCount, circuit)?;
        Ok(VerifiedExport {
            circuit_type: CircuitType::EdgeCount,
            proof,
            metric_label: "edge_count".to_string(),
            public_value: edge_count as u64,
            subject_id: subject_id.to_string(),
        })
    }

    /// Verify a [`VerifiedExport`] bundle end-to-end.
    pub fn verify_export(zk: &ZkSystem, export: &VerifiedExport) -> Result<bool> {
        zk.verify(&export.proof)
    }

    /// A verified, exportable simulation-aggregate bundle.
    ///
    /// Attests that the prover knows a private simulation time-series `v` of length
    /// `n` whose mean is `sum_scaled / n` and whose L2 energy is `l2_scaled`, without
    /// revealing `v`. See [`SimulationAggregateCircuit`].
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct VerifiedSimulationAggregate {
        pub proof: ZkProof,
        pub subject_id: String,
        pub run_id: String,
        /// Fixed-point scale used to convert the `f32` trajectory to integers.
        pub scale: i64,
        pub n: u64,
        pub sum_scaled: i64,
        pub l2_scaled: i64,
    }

    impl VerifiedSimulationAggregate {
        /// The attested mean of the *original* (unscaled) series: `sum_scaled / (n * scale)`.
        pub fn mean(&self) -> f64 {
            self.sum_scaled as f64 / (self.n as f64 * self.scale as f64)
        }
    }

    /// Build a verified simulation-aggregate export from a raw `f32` trajectory.
    ///
    /// `scale` fixes the conversion `scaled = round(v * scale)`; pick it large enough
    /// to preserve the precision of the signal (LFP in mV typically uses ~1000).
    pub fn export_simulation_aggregate(
        zk: &ZkSystem,
        subject_id: &str,
        run_id: &str,
        trajectory: &[f32],
        scale: i64,
    ) -> Result<VerifiedSimulationAggregate> {
        let (values_scaled, sum_scaled, l2_scaled) = scaled_moments(trajectory, scale);
        let n = trajectory.len() as u64;

        let circuit = SimulationAggregateCircuit {
            values_scaled,
            n,
            sum_scaled,
            l2_scaled,
        };

        zk.ensure_key_for(CircuitType::SimulationAggregate, circuit.clone())?;
        let proof = zk.prove(CircuitType::SimulationAggregate, circuit)?;

        Ok(VerifiedSimulationAggregate {
            proof,
            subject_id: subject_id.to_string(),
            run_id: run_id.to_string(),
            scale,
            n,
            sum_scaled,
            l2_scaled,
        })
    }

    /// Convert a float trajectory to fixed-point integers and compute its first two
    /// moments (sum and L2 energy) for the aggregate circuit.
    pub fn scaled_moments(trajectory: &[f32], scale: i64) -> (Vec<i64>, i64, i64) {
        let mut values = Vec::with_capacity(trajectory.len());
        let mut sum = 0i64;
        let mut l2 = 0i64;
        for &v in trajectory {
            let s = (v * scale as f32).round() as i64;
            sum += s;
            l2 += s * s;
            values.push(s);
        }
        (values, sum, l2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_edge_count_circuit() {
        let config = ZkConfig::default();
        let zk_system = ZkSystem::new(config);

        // Triangle graph: 3 nodes, 3 edges
        let num_nodes = 3;
        let adjacency = vec![
            vec![false, true, true],
            vec![true, false, true],
            vec![true, true, false],
        ];

        let mut flat_adj = Vec::new();
        for i in 0..num_nodes {
            for j in i+1..num_nodes {
                flat_adj.push(adjacency[i][j]);
            }
        }

        let circuit = EdgeCountCircuit {
            adjacency: flat_adj,
            expected_count: 3,
            num_nodes,
        };

        let _key_pair = zk_system.setup(CircuitType::EdgeCount, circuit.clone()).unwrap();
        let proof = zk_system.prove(CircuitType::EdgeCount, circuit).unwrap();
        let valid = zk_system.verify(&proof).unwrap();
        assert!(valid);
    }

    /// Two disjoint triangles, each its own community: Q = 0.5.
    fn two_triangles() -> (Vec<Vec<bool>>, Vec<usize>) {
        let mut adj = vec![vec![false; 6]; 6];
        for &(i, j) in &[(0, 1), (1, 2), (0, 2), (3, 4), (4, 5), (3, 5)] {
            adj[i][j] = true;
            adj[j][i] = true;
        }
        (adj, vec![0, 0, 0, 1, 1, 1])
    }

    #[test]
    fn test_modularity_native_value() {
        let (adj, comm) = two_triangles();
        let c = ModularityCircuit::from_graph(adj.clone(), comm.clone()).unwrap();
        assert_eq!(c.expected_total_degree, 12);
        assert_eq!(c.expected_numerator, 72);
        assert!((c.modularity() - 0.5).abs() < 1e-12);

        // One community for everything gives Q = 0.
        let one = ModularityCircuit::from_graph(adj, vec![0; 6]).unwrap();
        assert_eq!(one.expected_numerator, 0);
        assert!(one.modularity().abs() < 1e-12);
    }

    #[test]
    fn test_modularity_prove_verify() {
        let (adj, comm) = two_triangles();
        let zk = ZkSystem::new(ZkConfig::default());
        let circuit = ModularityCircuit::from_graph(adj, comm).unwrap();
        zk.setup(CircuitType::Modularity, circuit.clone()).unwrap();
        let proof = zk.prove(CircuitType::Modularity, circuit).unwrap();
        assert!(zk.verify(&proof).unwrap());
    }

    #[test]
    fn test_modularity_rejects_wrong_value() {
        let (adj, comm) = two_triangles();
        let zk = ZkSystem::new(ZkConfig::default());
        let honest = ModularityCircuit::from_graph(adj.clone(), comm.clone()).unwrap();
        zk.setup(CircuitType::Modularity, honest).unwrap();

        // Claim a different numerator for the same graph. The statement is false,
        // so the proof must not verify (or cannot be produced at all).
        let mut lie = ModularityCircuit::from_graph(adj, comm).unwrap();
        lie.expected_numerator += 1;
        match zk.prove(CircuitType::Modularity, lie) {
            Err(_) => {}
            Ok(proof) => assert!(!zk.verify(&proof).unwrap()),
        }
    }

    #[test]
    fn test_modularity_rejects_self_loop_and_asymmetry() {
        let mut adj = vec![vec![false; 3]; 3];
        adj[0][0] = true;
        assert!(ModularityCircuit::from_graph(adj, vec![0, 0, 0]).is_err());

        let mut asym = vec![vec![false; 3]; 3];
        asym[0][1] = true;
        assert!(ModularityCircuit::from_graph(asym, vec![0, 0, 0]).is_err());
    }

    #[test]
    fn test_rich_club_complete_graph() {
        // K4: every node has degree 3. At k = 2, all four nodes are members and all
        // six edges are internal, so φ = 2·6 / (4·3) = 1.
        let mut adj = vec![vec![false; 4]; 4];
        for i in 0..4 {
            for j in 0..4 {
                adj[i][j] = i != j;
            }
        }
        let c = RichClubCircuit::from_graph(adj.clone(), 2).unwrap();
        assert_eq!(c.expected_members, 4);
        assert_eq!(c.expected_edges, 6);
        assert!((c.coefficient() - 1.0).abs() < 1e-12);

        let zk = ZkSystem::new(ZkConfig::default());
        zk.setup(CircuitType::RichClub, c.clone()).unwrap();
        let proof = zk.prove(CircuitType::RichClub, c).unwrap();
        assert!(zk.verify(&proof).unwrap());
    }

    #[test]
    fn test_small_worldness_is_refused() {
        let zk = ZkSystem::new(ZkConfig::default());
        let circuit = SmallWorldnessCircuit {
            adjacency: vec![vec![false; 3]; 3],
            expected_sw: 0,
            num_nodes: 3,
        };
        assert!(zk.setup(CircuitType::SmallWorldness, circuit).is_err());
        assert!(!CircuitType::SmallWorldness.is_implemented());
    }

    #[test]
    fn test_hash_bytes() {
        let config = ZkConfig::default();
        let zk_system = ZkSystem::new(config);

        let data = b"test data";
        let hash1 = zk_system.hash_bytes(data);
        let hash2 = zk_system.hash_bytes(data);
        assert_eq!(hash1, hash2);
        assert_eq!(hash1.len(), 64); // Blake3 = 32 bytes = 64 hex chars
    }

    #[cfg(feature = "verified-export")]
    #[test]
    fn test_verified_export_edge_count_roundtrip() {
        use crate::verified_export::{export_edge_count, verify_export, flatten_upper_tri};
        let zk = ZkSystem::new(ZkConfig::default());
        // Triangle graph: 3 nodes, 3 edges.
        let adj = vec![
            vec![false, true, true],
            vec![true, false, true],
            vec![true, true, false],
        ];
        let export = export_edge_count(&zk, "subj-1", &adj, 3).unwrap();
        assert!(verify_export(&zk, &export).unwrap());
        assert_eq!(export.public_value, 3);
        assert_eq!(export.metric_label, "edge_count");
        assert_eq!(flatten_upper_tri(&adj).len(), 3);
    }

    #[cfg(feature = "verified-export")]
    #[test]
    fn test_simulation_aggregate_prove_verify() {
        use crate::verified_export::{export_simulation_aggregate, scaled_moments, VerifiedSimulationAggregate};
        let zk = ZkSystem::new(ZkConfig::default());

        // A plausible macro-scale LFP proxy: 512 samples around a small offset.
        let trajectory: Vec<f32> = (0..512)
            .map(|i| (i as f32 * 0.05).sin() * 12.0 + 3.0)
            .collect();
        let scale = 1000i64;

        let export = export_simulation_aggregate(&zk, "subj-1", "run-7", &trajectory, scale).unwrap();
        assert_eq!(export.n, 512);

        // The prover's attested mean must match the true mean of the trajectory.
        let true_mean = trajectory.iter().map(|v| *v as f64).sum::<f64>() / 512.0;
        assert!((export.mean() - true_mean).abs() < 1e-3, "mean mismatch: {} vs {}", export.mean(), true_mean);

        // End-to-end verification of the bundle.
        assert!(zk.verify(&export.proof).unwrap());

        // Sanity: scaled_moments recomputes the same public values used in-circuit.
        let (vals, sum, l2) = scaled_moments(&trajectory, scale);
        assert_eq!(vals.len(), 512);
        assert_eq!(sum, export.sum_scaled);
        assert_eq!(l2, export.l2_scaled);
        let _ = VerifiedSimulationAggregate::mean; // type is well-formed
    }

    #[cfg(feature = "verified-export")]
    #[test]
    fn test_simulation_aggregate_statement_is_data_bound() {
        use crate::verified_export::export_simulation_aggregate;
        let zk = ZkSystem::new(ZkConfig::default());

        // Two different trajectories of equal length but different aggregates.
        let traj_a: Vec<f32> = (0..256).map(|i| (i as f32).sin()).collect();
        let traj_b: Vec<f32> = (0..256).map(|i| (i as f32 * 2.0).cos()).collect();

        let ea = export_simulation_aggregate(&zk, "subj-1", "run-a", &traj_a, 1000).unwrap();
        let eb = export_simulation_aggregate(&zk, "subj-1", "run-b", &traj_b, 1000).unwrap();

        // The proof is bound to the proven aggregates: different data yields a
        // different public-input blob and different attested sums, even at equal n.
        assert_ne!(ea.proof.public_inputs, eb.proof.public_inputs);
        assert_ne!(ea.sum_scaled, eb.sum_scaled);
        assert_ne!(ea.l2_scaled, eb.l2_scaled);

        // Each bundle verifies against its own proof.
        assert!(zk.verify(&ea.proof).unwrap());
        assert!(zk.verify(&eb.proof).unwrap());
    }
}
#[cfg(all(test, feature = "verified-export"))]
mod export_size_tests {
    use super::verified_export::{export_edge_count, verify_export};
    use super::*;

    /// Undirected ring on `n` nodes, returned as a symmetric adjacency matrix.
    fn ring(n: usize) -> Vec<Vec<bool>> {
        let mut adj = vec![vec![false; n]; n];
        for i in 0..n {
            let j = (i + 1) % n;
            adj[i][j] = true;
            adj[j][i] = true;
        }
        adj
    }

    fn edge_count(adj: &[Vec<bool>]) -> usize {
        let n = adj.len();
        (0..n)
            .flat_map(|i| ((i + 1)..n).map(move |j| (i, j)))
            .filter(|&(i, j)| adj[i][j])
            .count()
    }

    #[test]
    fn export_edge_count_works_across_graph_sizes_in_one_system() {
        let zk = ZkSystem::new(ZkConfig::default());
        // Sizes change between calls; the key must follow the size rather than
        // staying bound to the first graph.
        for n in [4usize, 6, 4] {
            let adj = ring(n);
            let count = edge_count(&adj);
            let export = export_edge_count(&zk, "subject", &adj, count)
                .unwrap_or_else(|e| panic!("export for n={n} failed: {e}"));
            assert!(verify_export(&zk, &export).unwrap(), "n={n} export did not verify");
        }
    }
}
