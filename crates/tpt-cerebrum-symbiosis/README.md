# tpt-cerebrum-symbiosis

Neurotechnology and brain-computer interface (BCI) modelling for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It decodes neural activity into movement, simulates the electric fields that neuromodulation devices produce, and models sensory prostheses in both directions.

> **Research use only.** These models support design and analysis. They are not dosimetry or treatment-planning tools, and they have not been validated for clinical use.

## Status

Phase 4. Decoders, the electrode-field model and the prosthetic encoding and decoding models are implemented. Their coupling to real hardware is not part of this crate.

## What it provides

**BCI decoding** (`bci` module)

- `RidgeDecoder`: linear decoding from neural features to kinematics, regularised with ridge penalty.
- `KalmanDecoder`: state-space decoding for continuous kinematic trajectories.
- `BciDecoderType` names the wider set: `KalmanFilter`, `WienerFilter`, `LinearRegression`, `NeuralNetwork`, `RNN`, `Custom`. Only the decoders above are implemented.
- `BciDecodingResult` is the result type for a decoding run.

**Neuromodulation fields** (`field` module)

- `Electrode` describes a stimulating contact.
- `potential`, `field`, `field_magnitude` evaluate the electric potential and field at a point, given a set of electrodes and a conductivity `sigma`.
- `sample_grid` evaluates the field over a grid of points.
- Modalities in `NeuromodulationModality`: `DBS`, `TMS`, `TDCS`, `TACS`, `FUS`, `Optogenetics`. Check `src/field.rs` for which of them the field model applies to.

**Neuroprosthetics** (`prosthetics` module)

- `population_vector_encode` maps a stimulus to a drive pattern across a population of tuned units.
- `decode_percept` maps drives back to the percept.
- `model_bidirectional` runs encode and decode together and returns a `NeuroprostheticResult`.
- Device classes in `NeuroprostheticType`: `CochlearImplant`, `RetinalImplant`, `SomatosensoryImplant`, `MotorProsthetic`, `Custom`.

**Top level.** `SymbiosisModule` is built from the platform's `CerebrumCore` and runs these models. Its methods are `run_bci_decoding`, `simulate_electric_field` and `model_neuroprosthetic`. `SymbiosisError` is the error type.

## Usage

```rust
use tpt_cerebrum_symbiosis::field::{potential, Electrode};

let electrodes: Vec<Electrode> = Vec::new(); // populate with contact positions and currents
let v = potential(&[0.0, 0.0, 1.0], &electrodes, 0.33);
```

Check `src/field.rs` for the fields of `Electrode` and the units of `sigma` before using the output.

## Dependencies

- Workspace: `tpt-cerebrum-core`, `-tsdb`, `-stream`, `-volumetric`, `-capability`, `-audit`.
- External: `ndarray`, `tpt-math-linalg-dense`, `serde`, `serde_json`, `chrono`, `uuid`, `tokio`, `tracing`.

## Testing

```bash
cargo test -p tpt-cerebrum-symbiosis
```

Property tests use `proptest`.

## Known limitations

- **Two decoders are implemented.** `RidgeDecoder` and `KalmanDecoder` are the only decoders with code. The other `BciDecoderType` values are names only.
- **Not for dosimetry.** The field model is for analysis and design. Do not use its output to set stimulation amplitudes for a patient.
- **Prosthetic models are abstractions.** Population-vector encoding models tuned units in aggregate. It does not describe the electrochemistry of a real implant.

## Related

- [`tpt-cerebrum-praxis`](../tpt-cerebrum-praxis/README.md): the decoding and behavioural models this crate builds on.
- [`tpt-cerebrum-stream`](../tpt-cerebrum-stream/README.md): produces the live neural features that decoders consume.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
