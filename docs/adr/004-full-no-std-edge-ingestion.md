# ADR 004: Full no_std Edge Ingestion from Phase 1

## Status
Accepted

## Context
The spec requires a Rust/no_std edge-ingestion layer for real-time BCI/EEG/ECoG/Neuropixels stream parsing. Options:
1. **std-based ingestion** - simpler, but can't run on embedded targets (ESP32/RISC-V)
2. **True no_std, zero-allocation** - runs on bare metal, WCET-bounded, suitable for edge devices

The sibling projects provide foundations:
- `tpt-embedded-core`: WCET-bounded ring-buffer pattern (`tpt-e-chronos`)
- `tpt-e-node`: ESP32/RISC-V HAL
- DSP/spike-sorting logic is greenfield (no sibling has it)

## Decision
Build true no_std, zero-allocation edge ingestion from Phase 1:
- `tpt-cerebrum-stream` crate with `#![cfg_attr(not(feature = "std"), no_std)]`
- Built on `tpt-embedded-core` ring-buffer and `tpt-e-node` HAL
- Real-time FIR/IIR filtering (zero-allocation)
- Edge spike-sorting (threshold/template-matching for no_std feasibility)
- Host↔device wire protocol (evaluate `tpt-e-link` postcard/serde framing)
- Cross-compile target: `thumbv7em-none-eabihf` (or actual HAL target)

## Consequences
### Positive
- Runs on embedded targets for real-time edge processing
- WCET-bounded for safety-critical contexts
- Same parser used for research ingestion and Phase 4 BCI decoding
- Zero-allocation = predictable memory, no GC pauses

### Negative
- Significantly more complex than std-based implementation
- Limited crate ecosystem (no_std compatible deps only)
- Debugging/profiling harder on embedded targets
- CI must include cross-compilation check

## Risk Mitigation
- CI target check: `cargo build --target thumbv7em-none-eabihf` (no default features)
- Comprehensive unit tests for filters, spike detection, wire protocol
- `heapless` for bounded collections, `postcard` for serialization
- `zerocopy` for zero-copy packet structures
- Separate no_std cross-compile toolchain image for firmware artifacts

## Related
- Phase 0 stream tasks in TODO.md
- Phase 4 BCI decoding reuses this infrastructure
- Cross-phase dependency #7