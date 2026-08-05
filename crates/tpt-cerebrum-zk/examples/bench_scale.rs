//! Realistic-scale ZK proving/verification benchmark.
//!
//! Benchmarks the edge-count circuit at connectome sizes that matter for the
//! platform:
//!   - Desikan-Killiany atlas:            ~68 regions
//!   - Schaefer atlas (high resolution):  ~1000 parcels
//!
//! Run with:
//!   cargo run -p tpt-cerebrum-zk --release --example bench_scale
//!
//! This is a research/feasibility measurement for the non-blocking ZK track
//! (ADR 003). It does NOT gate any Phase 1 deliverable.

use ark_std::rand::{Rng, SeedableRng};
use std::time::Instant;
use tpt_cerebrum_zk::{CircuitType, EdgeCountCircuit, ZkConfig, ZkSystem};

/// Build a random undirected graph's flattened upper-triangular adjacency.
fn random_adjacency<R: Rng>(rng: &mut R, num_nodes: usize, edge_prob: f64) -> (Vec<bool>, usize) {
    let mut flat = Vec::new();
    let mut count = 0usize;
    for i in 0..num_nodes {
        for _j in (i + 1)..num_nodes {
            let present = rng.gen_bool(edge_prob);
            if present {
                count += 1;
            }
            flat.push(present);
        }
    }
    (flat, count)
}

struct ScaleResult {
    num_nodes: usize,
    num_edges: usize,
    num_constraints: usize,
    setup_ms: f64,
    prove_avg_ms: f64,
    prove_min_ms: f64,
    prove_max_ms: f64,
    verify_avg_ms: f64,
    proof_bytes: usize,
}

fn bench_scale(num_nodes: usize, edge_prob: f64, iterations: usize) -> ScaleResult {
    let mut rng = ark_std::rand::rngs::StdRng::seed_from_u64(0xCE11_EC11 + num_nodes as u64);

    let (adjacency, edge_count) = random_adjacency(&mut rng, num_nodes, edge_prob);
    let circuit = EdgeCountCircuit {
        adjacency: adjacency.clone(),
        expected_count: edge_count,
        num_nodes,
    };

    let zk = ZkSystem::new(ZkConfig::default());

    // Setup (circuit-specific trusted setup for Groth16).
    let setup_start = Instant::now();
    let _pk = zk
        .setup(CircuitType::EdgeCount, circuit.clone())
        .expect("setup failed");
    let setup_ms = setup_start.elapsed().as_secs_f64() * 1e3;

    // Prove (warm-up excluded from stats).
    let _ = zk
        .prove(CircuitType::EdgeCount, circuit.clone())
        .expect("warm-up prove failed");

    let mut prove_times = Vec::with_capacity(iterations);
    let mut last_proof = None;
    for _ in 0..iterations {
        let start = Instant::now();
        let proof = zk
            .prove(CircuitType::EdgeCount, circuit.clone())
            .expect("prove failed");
        prove_times.push(start.elapsed().as_secs_f64() * 1e3);
        last_proof = Some(proof);
    }
    let prove_avg = prove_times.iter().sum::<f64>() / iterations as f64;
    let prove_min = prove_times.iter().cloned().fold(f64::INFINITY, f64::min);
    let prove_max = prove_times.iter().cloned().fold(0.0f64, f64::max);

    let proof = last_proof.unwrap();
    let proof_bytes = proof.proof.len();

    // Verify.
    let _ = zk.verify(&proof).expect("warm-up verify failed");
    let mut verify_times = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        let valid = zk.verify(&proof).expect("verify failed");
        assert!(valid, "proof should verify");
        verify_times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    let verify_avg = verify_times.iter().sum::<f64>() / iterations as f64;

    let num_constraints = edge_count * 2; // approximate scalar constraints for the sum gadget

    ScaleResult {
        num_nodes,
        num_edges: edge_count,
        num_constraints,
        setup_ms,
        prove_avg_ms: prove_avg,
        prove_min_ms: prove_min,
        prove_max_ms: prove_max,
        verify_avg_ms: verify_avg,
        proof_bytes,
    }
}

fn main() {
    println!("tpt-cerebrum-zk realistic-scale benchmark (Groth16 / BN254)");
    println!("================================================================");
    println!("Proving: graph has exactly N edges, without revealing adjacency.");
    println!();

    // Desikan-Killiany (68 regions) and Schaefer up to 1000 parcels.
    // Iterations are kept low because arkworks Groth16 proving at these scales
    // is measured in seconds per proof; the warm-up prove/verify are excluded
    // from the statistics.
    let targets = [
        ("Desikan-Killiany (68 regions)", 68usize, 0.10f64, 5usize),
        ("Schaefer-200 parcels", 200, 0.08, 2),
        ("Schaefer-400 parcels", 400, 0.05, 1),
        ("Schaefer-1000 parcels", 1000, 0.03, 1),
    ];

    let mut results = Vec::new();
    for (label, n, p, iters) in targets {
        print!("Benchmarking {label} ... ");
        let r = bench_scale(n, p, iters);
        println!("done (setup {:.1} ms, prove {:.1} ms/iter)", r.setup_ms, r.prove_avg_ms);
        results.push((label.to_string(), r));
    }

    println!();
    println!(
        "{:<28} {:>8} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}",
        "Atlas", "Nodes", "Edges", "Setup ms", "Prove avg", "Prove min", "Prove max", "Verify avg"
    );
    for (label, r) in &results {
        println!(
            "{:<28} {:>8} {:>10} {:>10.1} {:>10.1} {:>10.1} {:>10.1} {:>10.1}",
            label, r.num_nodes, r.num_edges, r.setup_ms, r.prove_avg_ms, r.prove_min_ms, r.prove_max_ms, r.verify_avg_ms
        );
    }

    println!();
    println!(
        "{:<28} {:>12} {:>12}",
        "Atlas", "Constraints", "Proof bytes"
    );
    for (label, r) in &results {
        println!("{:<28} {:>12} {:>12}", label, r.num_constraints, r.proof_bytes);
    }

    println!();
    println!("Interpretation guidance (ADR 003 graduation checkpoint):");
    println!("- Setup is one-time per circuit; proving/verifying dominate per-export cost.");
    println!("- If prove_avg_ms is well under the verified-export latency budget, the track");
    println!("  can graduate into Phase 1's optional verified-export path at that atlas scale.");
    println!("- The edge-count circuit is the cheapest possible statement; real modularity /");
    println!("  small-worldness / rich-club circuits will be substantially heavier (see ADR 008).");
}
