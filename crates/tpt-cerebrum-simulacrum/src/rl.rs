//! Reinforcement-learning framework scaffolding.
//!
//! Two reference algorithms are provided for testing theoretical
//! brain-function / decision-making models:
//!
//! * [`tabular_q_learn`] — model-free off-policy TD control on an [`Mdp`].
//! * [`reinforce`] — a REINFORCE policy-gradient on a categorical policy.
//!
//! Both are deliberately small and dependency-free so they can be embedded in
//! simulation/decoding pipelines and validated against known optimal behaviour
//! on toy environments.

use ndarray::{Array1, Array2};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

/// Minimal Markov decision process interface for tabular Q-learning.
pub trait Mdp {
    /// Number of states.
    fn n_states(&self) -> usize;
    /// Number of actions.
    fn n_actions(&self) -> usize;
    /// Initial state for a new episode.
    fn reset(&self, rng: &mut StdRng) -> usize;
    /// Transition; returns `(next_state, reward, done)`.
    fn step(&self, state: usize, action: usize, rng: &mut StdRng) -> (usize, f64, bool);
}

/// Classic 1-D grid-world: states `0..n`, actions `left`/`right`; reaching the
/// rightmost state yields `+1` and terminates. Optimal policy is always right.
pub struct GridWorld {
    pub n: usize,
}

impl Mdp for GridWorld {
    fn n_states(&self) -> usize {
        self.n
    }
    fn n_actions(&self) -> usize {
        2
    }
    fn reset(&self, _rng: &mut StdRng) -> usize {
        0
    }
    fn step(&self, state: usize, action: usize, _rng: &mut StdRng) -> (usize, f64, bool) {
        let next = if action == 1 {
            (state + 1).min(self.n - 1)
        } else {
            state.saturating_sub(1)
        };
        if next == self.n - 1 {
            (next, 1.0, true)
        } else {
            (next, 0.0, false)
        }
    }
}

/// Run tabular Q-learning to convergence.
pub fn tabular_q_learn(
    mdp: &dyn Mdp,
    episodes: usize,
    alpha: f64,
    gamma: f64,
    epsilon: f64,
    seed: u64,
) -> (Array2<f64>, Array1<usize>) {
    let mut rng = StdRng::seed_from_u64(seed);
    let mut q = Array2::zeros((mdp.n_states(), mdp.n_actions()));
    let mut policy = Array1::zeros(mdp.n_states());

    for _ in 0..episodes {
        let mut s = mdp.reset(&mut rng);
        let mut done = false;
        while !done {
            let a = if rng.gen::<f64>() < epsilon {
                rng.gen_range(0..mdp.n_actions())
            } else {
                argmax_row(&q, s)
            };
            let (s2, r, d) = mdp.step(s, a, &mut rng);
            let max_q2 = q.row(s2).iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            let td = r + gamma * if d { 0.0 } else { max_q2 } - q[[s, a]];
            q[[s, a]] += alpha * td;
            s = s2;
            done = d;
        }
    }

    for s in 0..mdp.n_states() {
        policy[s] = argmax_row(&q, s);
    }
    (q, policy)
}

fn argmax_row(q: &Array2<f64>, s: usize) -> usize {
    let row = q.row(s);
    let mut best = 0;
    let mut best_v = f64::NEG_INFINITY;
    for (i, &v) in row.iter().enumerate() {
        if v > best_v {
            best_v = v;
            best = i;
        }
    }
    best
}

/// Categorical policy gradient (REINFORCE) over episodes sampled from `mdp`.
///
/// Returns the learned logits `[state, action]`.
pub fn reinforce(mdp: &dyn Mdp, episodes: usize, lr: f64, gamma: f64, seed: u64) -> Array2<f64> {
    let mut rng = StdRng::seed_from_u64(seed);
    let mut logits = Array2::zeros((mdp.n_states(), mdp.n_actions()));

    for _ in 0..episodes {
        let mut s = mdp.reset(&mut rng);
        let mut states = Vec::new();
        let mut actions = Vec::new();
        let mut rewards = Vec::new();
        let mut done = false;
        while !done {
            let probs = softmax_row(&logits, s);
            let a = sample_categorical(&probs, &mut rng);
            let (s2, r, d) = mdp.step(s, a, &mut rng);
            states.push(s);
            actions.push(a);
            rewards.push(r);
            s = s2;
            done = d;
        }

        // Returns-to-go.
        let mut g = 0.0;
        let mut returns = vec![0.0; rewards.len()];
        for t in (0..rewards.len()).rev() {
            g = rewards[t] + gamma * g;
            returns[t] = g;
        }
        let mean_r = returns.iter().sum::<f64>() / returns.len().max(1) as f64;
        for t in 0..states.len() {
            let adv = returns[t] - mean_r;
            let probs = softmax_row(&logits, states[t]);
            logits[[states[t], actions[t]]] += lr * adv * (1.0 - probs[actions[t]]);
            for a in 0..mdp.n_actions() {
                if a != actions[t] {
                    logits[[states[t], a]] -= lr * adv * probs[a];
                }
            }
        }
    }

    logits
}

fn softmax_row(logits: &Array2<f64>, s: usize) -> Vec<f64> {
    let row = logits.row(s);
    let max = row.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let exps: Vec<f64> = row.iter().map(|v| (v - max).exp()).collect();
    let sum: f64 = exps.iter().sum();
    exps.iter().map(|e| e / sum).collect()
}

fn sample_categorical(probs: &[f64], rng: &mut StdRng) -> usize {
    let mut cdf = 0.0;
    let r = rng.gen::<f64>();
    for (i, &p) in probs.iter().enumerate() {
        cdf += p;
        if r < cdf {
            return i;
        }
    }
    probs.len() - 1
}
