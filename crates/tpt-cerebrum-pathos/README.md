# tpt-cerebrum-pathos

Translational pathology models for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum): models of neurodegeneration, neuro-oncology, neuro-metabolism and neuropsychiatric circuit dysfunction, built on the connectome and imaging data the platform holds.

> **Research use only.** These are model components for analysis. They are not diagnostic tools, and nothing here has been validated for clinical decisions.

## Status

Phase 4. The module structure and the main model functions are in place. Several coefficients and indices are illustrative or placeholders, as described under [Known limitations](#known-limitations).

## Model areas

| Module              | What it provides                                                                 |
|---------------------|----------------------------------------------------------------------------------|
| `diffusion`         | `graph_diffusion` spreads a signal across a sparse adjacency (`CsMat<f32>`) with `DiffusionConfig`, returning `DiffusionOutput`. `is_valid` checks the result. This is the proteopathy spread model. |
| `neurodegeneration` | `BrainAgeModel` and `brain_age_gap` for brain-age estimates, and `biomarker_trend` over `FluidBiomarkerSample` series. Proteins: `Tau`, `AmyloidBeta`, `AlphaSynuclein`, `TDP43` (`ProteopathyProtein`). |
| `oncology`          | `model_tumor_infiltration` estimates how a tumour spreads across `RegionSite`s along `Tract`s. Tumour types: `Glioblastoma`, `LowGradeGlioma`, `Metastasis`, `Meningioma`, `Custom`. |
| `metabolic`         | `cmrglc_from_suv` converts PET standardized uptake values to glucose metabolic rate, `neurovascular_uncoupling` measures the mismatch between activity and blood flow, and `insulin_resistance_index` gives a brain-based index. |
| `psychiatric`       | `circuit_dysfunction_score` and `score_target` for circuit-level dysfunction, with `PsychiatricTarget` values `Schizophrenia`, `Autism`, `Depression`, `Epilepsy`. |

The top-level `PathosModule` runs these models, and `PathosError` is the error type.

## Usage

```rust
use tpt_cerebrum_pathos::metabolic::insulin_resistance_index;

let index = insulin_resistance_index(global_cmrglc, healthy_reference, plasma_glucose_mg_dl);
```

The other functions take their inputs as described in `src/`. Check each function's doc comment for units before passing values in.

## Dependencies

- Workspace: `tpt-cerebrum-core`, `-connectome-store`, `-tsdb`, `-volumetric`, `-cytos`, `-capability`, `-audit`.
- External: `sprs`, `ndarray`, `nalgebra`, `chrono`, `uuid`, `tokio`, `tracing`.

## Testing

```bash
cargo test -p tpt-cerebrum-pathos
```

Property tests use `proptest`.

## Known limitations

- **Illustrative coefficients.** The neurodegeneration model's coefficients, over ventricular volume, a regional index and mean SUVR, are illustrative. Refit them on validated cohorts before use.
- **Placeholder psychiatric indices.** The circuit-dysfunction score uses placeholder indices so the maths can be exercised without real circuit data.
- **Not clinically validated.** None of these models has been validated against clinical outcomes.

## Related

- [`tpt-cerebrum-nexus`](../tpt-cerebrum-nexus/README.md): supplies the macro-scale networks that diffusion models run on.
- [`tpt-cerebrum-cytos`](../tpt-cerebrum-cytos/README.md): supplies cell-level data for the microenvironment models.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
