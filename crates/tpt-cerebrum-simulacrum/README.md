# tpt-cerebrum-simulacrum

Biophysical simulation and theoretical models for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It runs spiking-neuron and neural-mass models, provides ODE integrators, and includes a differentiable bridge for fitting parameters to data. Predictive-coding and reinforcement-learning code is scaffolding.

## Status

Phase 3. The spiking solvers, neural-mass model and ODE integrators are implemented. Predictive coding and reinforcement learning are framework scaffolding. See [Known limitations](#known-limitations).

## What it provides

**Models** (`ModelType`)

| Variant             | Where it runs                                                       |
|---------------------|---------------------------------------------------------------------|
| `HodgkinHuxley`     | Spiking-network solver (`biophysical`)                              |
| `Izhikevich`        | Spiking-network solver (`biophysical`)                              |
| `NeuralMass`        | Jansen-Rit neural-mass model (`neural_mass`)                        |
| `MeanField`         | Dispatched to the same Jansen-Rit model as `NeuralMass`             |
| `AdEx`              | Declared. The dispatcher rejects it, so run it through its own module |
| `PredictiveCoding`  | Declared. The dispatcher rejects it, so use `run_predictive_coding` |

**Solvers** (`SolverType`, `ode` module): `Euler`, `RungeKutta4`, `ExponentialEuler`, `AdaptiveStep`. `integrate_fixed` runs `Euler` or `RungeKutta4` with `FixedMethod`. `integrate_adaptive` runs error-controlled steps with `AdaptiveConfig`. Both work on any `OdeSystem`.

**Neural mass** (`neural_mass`): `JansenRit`, `simulate_jansen_rit`, and `validate_against_empirical`, which compares a simulated trace to an empirical one and returns `NeuralMassValidation`.

**Differentiable bridge** (`diff_bridge`): the `DifferentiableModel` trait, `fit` for gradient-descent parameter fitting with `GradDescentConfig` and `FitResult`, and `HhRateFit` for fitting Hodgkin-Huxley rate parameters.

**Top level.** `SimulacrumModule` is the entry point. `SimulationConfig` and `SimulationResult` are its input and output types, and `SimulacrumError` is the error type.

**Acceleration flag.** A `gpu_accelerated` flag records where the solver is intended to offload to `tpt-gpu`'s CUDA runtime. The crate itself has no GPU dependency and runs on the CPU.

## Usage

```rust
use tpt_cerebrum_simulacrum::neural_mass::{simulate_jansen_rit, JansenRit};

let model = JansenRit::default();
let (trace, mean_output, steps) = simulate_jansen_rit(&model, 2.0);
```

Check `src/neural_mass.rs` for the units and sampling of the returned trace.

## Dependencies

- Workspace: `tpt-cerebrum-core`, `-connectome-store`, `-tsdb`, `-capability`, `-audit`.
- External: `ndarray`, `nalgebra`, `sprs`, `rand`, `chrono`, `uuid`, `tokio`, `tracing`.

## Testing

```bash
cargo test -p tpt-cerebrum-simulacrum
```

The numerical engines are pure functions, so tests compare them with reference solutions. Property tests use `proptest`.

## Known limitations

- **Predictive coding and reinforcement learning are scaffolding.** `predictive_coding` and `rl` provide the structure, including the linear predictive-coding layer and the grid-world and REINFORCE pieces, but they are not validated models. The predictive-coding layer is linear, which keeps the scaffold well-posed.
- **`MeanField` is Jansen-Rit.** Selecting `MeanField` runs the same model as `NeuralMass`. It is not a separate mean-field solver.
- **CPU only.** The `gpu_accelerated` flag documents intent. It does not change the code path.

## Related

- [`tpt-cerebrum-nexus`](../tpt-cerebrum-nexus/README.md): supplies the macro-scale networks that neural-mass models run on.
- [`tpt-cerebrum-praxis`](../tpt-cerebrum-praxis/README.md): fits the behavioural side of the same decision models.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
