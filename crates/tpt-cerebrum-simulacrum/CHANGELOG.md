# Changelog

All notable changes to `tpt-cerebrum-simulacrum` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `SimulacrumModule`, `SimulationConfig`, `SimulationResult` and `SimulacrumError`.
- `biophysical` module: Hodgkin-Huxley and Izhikevich spiking solvers, `SpikingNetwork`, `simulate_hh`.
- `neural_mass` module: `JansenRit`, `simulate_jansen_rit`, `validate_against_empirical`.
- `ode` module: `OdeSystem`, `integrate_fixed` (Euler, RK4) and `integrate_adaptive`.
- `diff_bridge` module: `DifferentiableModel`, `fit`, `GradDescentConfig`, `FitResult`, `HhRateFit`.
- `predictive_coding` and `rl` scaffolding.

### Changed

- Biophysical simulation and theoretical models completed in Phase 3.
- Simulation trajectories persisted through `tpt-cerebrum-core` (Phase 3 and Phase 4 preparation).
