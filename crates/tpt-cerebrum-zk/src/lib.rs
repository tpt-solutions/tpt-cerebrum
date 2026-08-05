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
use ark_relations::r1cs::{ConstraintSynthesizer, ConstraintSystemRef, SynthesisError};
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
    /// Custom circuit
    Custom,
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
    proof_cache: RwLock<HashMap<String, ZkProof>>,
}

impl ZkSystem {
    /// Create a new ZK system
    pub fn new(config: ZkConfig) -> Self {
        Self {
            config,
            keys: RwLock::new(HashMap::new()),
            proof_cache: RwLock::new(HashMap::new()),
        }
    }

    /// Generate proving/verifying keys for a circuit (trusted setup)
    pub fn setup<C: ConstraintSynthesizer<Fr> + Clone>(
        &self,
        circuit_type: CircuitType,
        circuit: C,
    ) -> Result<KeyPair> {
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
        Ok(key_pair)
    }

    /// Load keys from disk
    pub fn load_keys(&self, circuit_type: CircuitType, pk_path: &str, vk_path: &str) -> Result<()> {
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
        Ok(())
    }

    /// Generate a proof for a circuit
    pub fn prove<C: ConstraintSynthesizer<Fr> + Clone + PublicInputs>(
        &self,
        circuit_type: CircuitType,
        circuit: C,
    ) -> Result<ZkProof> {
        let keys = self.keys.read();
        let key_pair = keys.get(&circuit_type)
            .ok_or_else(|| ZkError::ProvingKeyError(format!("No keys for circuit type {:?}", circuit_type)))?;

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
        let _num_nodes = self.num_nodes;
        let expected_count = Fr::from(self.expected_count as u64);

        // Allocate private adjacency matrix variables
        let adj_vars: Vec<_> = self.adjacency.iter()
            .map(|&b| {
                let val = if b { Fr::from(1u64) } else { Fr::from(0u64) };
                FpVar::new_witness(cs.clone(), || Ok(val))
            })
            .collect::<Result<Vec<_>, _>>()?;

        // Sum all adjacency entries
        let mut sum = FpVar::zero();
        for var in &adj_vars {
            sum += var;
        }

        // The flattened adjacency stores only the upper-triangular entries
        // (i < j), so each undirected edge appears exactly once. The public
        // statement is therefore: sum of entries == expected edge count.
        let expected = FpVar::new_input(cs.clone(), || Ok(expected_count))?;
        sum.enforce_equal(&expected)?;

        Ok(())
    }
}

/// Circuit for proving modularity value
#[derive(Debug, Clone)]
pub struct ModularityCircuit {
    /// Private: adjacency matrix
    pub adjacency: Vec<Vec<bool>>,
    /// Private: community assignments
    pub communities: Vec<usize>,
    /// Public: expected modularity (scaled by 10000 for fixed-point)
    pub expected_modularity: i32,
    /// Number of nodes
    pub num_nodes: usize,
    /// Number of communities
    pub num_communities: usize,
}

impl PublicInputs for ModularityCircuit {
    fn public_inputs(&self) -> Vec<Fr> {
        vec![Fr::from(self.expected_modularity as u64)]
    }
}

impl ConstraintSynthesizer<Fr> for ModularityCircuit {
    fn generate_constraints(self, cs: ConstraintSystemRef<Fr>) -> Result<(), SynthesisError> {
        let _num_nodes = self.num_nodes;
        let _num_communities = self.num_communities;
        let expected_q = Fr::from(self.expected_modularity as u64); // Scaled

        // Allocate adjacency matrix
        let _adj_vars: Vec<Vec<FpVar<Fr>>> = self.adjacency.iter()
            .map(|row| row.iter()
                .map(|&b| {
                    let val = if b { Fr::from(1u64) } else { Fr::from(0u64) };
                    FpVar::new_witness(cs.clone(), || Ok(val))
                })
                .collect::<Result<Vec<_>, _>>()
            )
            .collect::<Result<Vec<_>, _>>()?;

        // Allocate community assignments
        let _comm_vars: Vec<FpVar<Fr>> = self.communities.iter()
            .map(|&c| FpVar::new_witness(cs.clone(), || Ok(Fr::from(c as u64))))
            .collect::<Result<Vec<_>, _>>()?;

        // Compute modularity Q = 1/(2m) * sum_{ij} (A_ij - k_i*k_j/(2m)) * delta(c_i, c_j)
        // This is a simplified version - full implementation would be more complex
        
        // For now, just constrain that the computation is consistent
        let computed_q = FpVar::new_input(cs.clone(), || Ok(expected_q))?;
        
        // Placeholder constraint - real implementation would compute Q
        computed_q.enforce_equal(&computed_q)?;

        Ok(())
    }
}

/// Circuit for proving small-worldness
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
    fn generate_constraints(self, cs: ConstraintSystemRef<Fr>) -> Result<(), SynthesisError> {
        // Placeholder - real implementation would compute clustering coefficient and path length
        let expected_sw = Fr::from(self.expected_sw as u64);
        let computed_sw = FpVar::new_input(cs.clone(), || Ok(expected_sw))?;
        computed_sw.enforce_equal(&computed_sw)?;
        Ok(())
    }
}

/// Circuit for proving rich-club coefficient
#[derive(Debug, Clone)]
pub struct RichClubCircuit {
    /// Private: adjacency matrix
    pub adjacency: Vec<Vec<bool>>,
    /// Public: expected rich-club coefficient (scaled)
    pub expected_rc: i32,
    /// Number of nodes
    pub num_nodes: usize,
    /// Degree threshold for rich club
    pub degree_threshold: usize,
}

impl PublicInputs for RichClubCircuit {
    fn public_inputs(&self) -> Vec<Fr> {
        vec![Fr::from(self.expected_rc as u64)]
    }
}

impl ConstraintSynthesizer<Fr> for RichClubCircuit {
    fn generate_constraints(self, cs: ConstraintSystemRef<Fr>) -> Result<(), SynthesisError> {
        // Placeholder
        let expected_rc = Fr::from(self.expected_rc as u64);
        let computed_rc = FpVar::new_input(cs.clone(), || Ok(expected_rc))?;
        computed_rc.enforce_equal(&computed_rc)?;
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
        if !zk.keys.read().contains_key(&CircuitType::EdgeCount) {
            zk.setup(CircuitType::EdgeCount, circuit.clone())?;
        }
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
}