# tpt-cerebrum-praxis

Behavioural tracking, psychometrics and neural decoding for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It ingests pose-tracking output, models decision-making with drift-diffusion, and fits linear decoders from neural activity to behaviour.

## Status

Phase 3. DeepLabCut ingestion, the drift-diffusion fit and the ridge-regression decoder are implemented and tested. Other tracking sources and decoder types are declared but not implemented yet.

## What it provides

**Behavioural tracking** (`deeplabcut` module)

- `parse_deeplabcut_csv(path)` and `parse_deeplabcut_str(text)` read DeepLabCut output into a `DeepLabCutTable` of `DeepLabCutRow`s.
- `TrackingType` names the sources: `DeepLabCut`, `EyeTracking`, `MotionCapture`, `Custom`. Only DeepLabCut has a parser here.

**Drift-diffusion** (`ddm` module)

- `ez_diffusion(mean_rt, var_rt, p_correct)` is the closed-form EZ-diffusion fit. It returns a `DdmEstimate`.
- `fit_ddm(reaction_times, correct)` runs the same fit from trial-level data.
- `DriftDiffusionParams` carries parameters for the model.

**Decoding** (`decoding` module)

- `fit_ridge(x, y, lambda)` fits a ridge-regression `LinearDecoder` from population activity to a behavioural variable.
- `predict`, `r_squared` and `evaluate_decoder` apply and score a fitted decoder, with `DecoderEvaluation` as the summary.

**Psychometrics.** `PsychometricTestType` covers `NBack`, `Stroop`, `Flanker`, `GoNoGo`, `DigitSpan`, `TrailMaking` and `Custom`. `PsychometricResult` holds scores over time for longitudinal tracking.

`PraxisModule` is the top-level entry point, and `PraxisError` is the error type.

## Usage

```rust
use tpt_cerebrum_praxis::ddm::ez_diffusion;

// mean reaction time (s), reaction-time variance (s²), proportion correct
let estimate = ez_diffusion(0.62, 0.021, 0.88);
```

Pass population activity as an `ndarray::Array2<f64>` and the target as `Array1<f64>` to `fit_ridge`. Check `src/decoding.rs` for the row and column convention.

## Dependencies

- Workspace: `tpt-cerebrum-core`, `-tsdb`, `-capability`, `-audit`.
- External: `ndarray`, `nalgebra`, `anyhow`, `chrono`, `uuid`, `tokio`, `tracing`.

## Testing

```bash
cargo test -p tpt-cerebrum-praxis
```

Property tests use `proptest`.

## Known limitations

- **One decoder is implemented.** `DecoderType` lists `LinearRegression`, `SVM`, `RandomForest`, `NeuralNetwork`, `KalmanFilter` and `Custom`. The ridge decoder in `decoding` is the implemented path. Check the source before selecting any other variant.
- **One tracking parser.** Only DeepLabCut CSV has a parser. Eye-tracking and motion-capture formats need their own readers.
- **Closed-form drift-diffusion.** EZ-diffusion assumes an unbiased starting point, symmetric decision boundaries and no across-trial variability in the parameters. Check that those hold for your task before reading the estimate as a parameter fit.

## Related

- [`tpt-cerebrum-simulacrum`](../tpt-cerebrum-simulacrum/README.md): simulates the same decision models forward.
- [`tpt-cerebrum-symbiosis`](../tpt-cerebrum-symbiosis/README.md): uses decoders for brain-computer interfaces.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
