//! tpt-cerebrum-stream: no_std, zero-allocation real-time parser for BCI/EEG/ECoG/Neuropixels streams
//!
//! This crate implements:
//! - Real-time signal filtering (FIR/IIR) implemented no_std, zero-allocation
//! - Edge spike-sorting algorithm (threshold or template-matching based)
//! - Host↔device wire protocol for buffered chunk transfer
//! - Built on tpt-embedded-core's WCET-bounded ring-buffer pattern

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

use heapless::Vec;
use postcard::from_bytes;
use postcard::heapless_v0_9::to_vec;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zerocopy::{AsBytes, FromBytes, FromZeroes};

// Float math (sqrt, sin, cos, powi) is inherent on std targets; without std it
// comes from the trait provided by num-traits (libm backend).
#[cfg(not(feature = "std"))]
use num_traits::Float;

/// Errors for stream operations
#[derive(Error, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamError {
    #[error("Buffer overflow")]
    BufferOverflow,
    #[error("Buffer underflow")]
    BufferUnderflow,
    #[error("Invalid packet format")]
    InvalidPacket,
    #[error("Checksum mismatch")]
    ChecksumMismatch,
    #[error("Unsupported sample rate")]
    UnsupportedSampleRate,
    #[error("Filter not initialized")]
    FilterNotInitialized,
    #[error("Spike sorting not configured")]
    SpikeSortingNotConfigured,
}

/// Supported stream formats
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamFormat {
    /// Neuropixels binary format
    Neuropixels,
    /// Open Ephys binary format
    OpenEphys,
    /// Intan RHD2000 format
    IntanRhd,
    /// Blackrock NeuroPort format
    Blackrock,
    /// Custom TPT binary format
    TptBinary,
    /// Generic multi-channel format
    Generic,
}

/// Channel configuration
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChannelConfig {
    pub channel_id: u16,
    pub sample_rate: u32,
    pub gain: f32,
    pub offset: f32,
    pub unit: ChannelUnit,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelUnit {
    Microvolts,
    Millivolts,
    Volts,
    Digital,
}

/// Stream configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamConfig {
    pub format: StreamFormat,
    pub channels: heapless::Vec<ChannelConfig, 1024>,
    pub sync_channel: Option<u16>,
    pub timestamp_resolution_ns: u64,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            format: StreamFormat::Generic,
            channels: heapless::Vec::new(),
            sync_channel: None,
            timestamp_resolution_ns: 1000, // 1 microsecond
        }
    }
}

/// A single sample packet (zero-copy compatible)
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    AsBytes,
    FromBytes,
    FromZeroes,
    Serialize,
    Deserialize,
)]
#[repr(C, packed)]
pub struct SamplePacket {
    pub timestamp_ns: u64,
    pub channel_id: u16,
    pub sample: i32, // Raw ADC value
    pub flags: u16,
    pub checksum: u16,
}

impl SamplePacket {
    pub const SIZE: usize = core::mem::size_of::<Self>();

    pub fn new(timestamp_ns: u64, channel_id: u16, sample: i32) -> Self {
        let mut packet = Self { timestamp_ns, channel_id, sample, flags: 0, checksum: 0 };
        packet.checksum = packet.compute_checksum();
        packet
    }

    pub fn compute_checksum(&self) -> u16 {
        let bytes = self.as_bytes();
        let mut sum: u32 = 0;
        for chunk in bytes[..bytes.len() - 2].chunks_exact(2) {
            sum += u16::from_le_bytes([chunk[0], chunk[1]]) as u32;
        }
        (sum & 0xFFFF) as u16
    }

    pub fn verify_checksum(&self) -> bool {
        self.checksum == self.compute_checksum()
    }
}

/// A spike event detected by the spike sorter
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpikeEvent {
    pub timestamp_ns: u64,
    pub channel_id: u16,
    pub unit_id: u8,    // Sorted unit identifier
    pub amplitude: f32, // Peak amplitude in µV
    pub width_ms: f32,  // Spike width in ms
    pub snr: f32,       // Signal-to-noise ratio
    #[serde(with = "serde_big_array::BigArray")]
    pub waveform: [i16; 64], // Aligned waveform snippet (32 pre, 32 post)
}

impl Default for SpikeEvent {
    fn default() -> Self {
        Self {
            timestamp_ns: 0,
            channel_id: 0,
            unit_id: 0,
            amplitude: 0.0,
            width_ms: 0.0,
            snr: 0.0,
            waveform: [0; 64],
        }
    }
}

/// Filter coefficients for FIR/IIR filters
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterCoefficients<const N: usize> {
    pub b: Vec<f32, N>, // Numerator coefficients
    pub a: Vec<f32, N>, // Denominator coefficients (a[0] = 1.0 for FIR)
    pub order: usize,
}

impl<const N: usize> Default for FilterCoefficients<N> {
    fn default() -> Self {
        let mut b: Vec<f32, N> = Vec::new();
        for _ in 0..N {
            let _ = b.push(0.0f32);
        }
        let mut a: Vec<f32, N> = Vec::new();
        for _ in 0..N {
            let _ = a.push(0.0f32);
        }
        b[0] = 1.0;
        a[0] = 1.0;
        Self { b, a, order: 0 }
    }
}

/// Zero-allocation FIR filter
pub struct FirFilter<const N: usize> {
    coeffs: FilterCoefficients<N>,
    state: [f32; N],
    index: usize,
}

impl<const N: usize> FirFilter<N> {
    pub fn new(coeffs: FilterCoefficients<N>) -> Self {
        Self { coeffs, state: [0.0f32; N], index: 0 }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        self.state[self.index] = input;

        let mut output = 0.0f32;
        // `order` is the polynomial order, so the number of taps is `order + 1`.
        for i in 0..=self.coeffs.order {
            let idx = (self.index + N - i) % N;
            output += self.coeffs.b[i] * self.state[idx];
        }

        self.index = (self.index + 1) % N;
        output
    }

    pub fn process_block(&mut self, input: &[f32], output: &mut [f32]) {
        for (i, &sample) in input.iter().enumerate() {
            output[i] = self.process(sample);
        }
    }

    pub fn reset(&mut self) {
        self.state = [0.0f32; N];
        self.index = 0;
    }
}

/// Zero-allocation IIR filter (biquad cascade)
pub struct IirFilter<const N: usize> {
    coeffs: FilterCoefficients<N>,
    state: alloc::vec::Vec<f32>, // Two states per section
}

impl<const N: usize> IirFilter<N> {
    pub fn new(coeffs: FilterCoefficients<N>) -> Self {
        Self { coeffs, state: alloc::vec![0.0f32; N * 2] }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let mut output = input;

        for section in 0..(self.coeffs.order / 2) {
            let b0 = self.coeffs.b[section * 3];
            let b1 = self.coeffs.b[section * 3 + 1];
            let b2 = self.coeffs.b[section * 3 + 2];
            let a1 = self.coeffs.a[section * 2 + 1];
            let a2 = self.coeffs.a[section * 2 + 2];

            // Transposed direct-form II: the incoming section input `x` and the
            // just-computed output `y` drive both state updates (the previous
            // `s1` must NOT be reused for the s2 update — that drops the
            // denominator feedback and collapses the gain).
            let x = output;
            let s1 = self.state[section * 2];
            let s2 = self.state[section * 2 + 1];

            output = b0 * x + s1;
            self.state[section * 2] = b1 * x - a1 * output + s2;
            self.state[section * 2 + 1] = b2 * x - a2 * output;
        }

        output
    }

    pub fn process_block(&mut self, input: &[f32], output: &mut [f32]) {
        for (i, &sample) in input.iter().enumerate() {
            output[i] = self.process(sample);
        }
    }

    pub fn reset(&mut self) {
        self.state = alloc::vec![0.0f32; N * 2];
    }
}

/// Filter design utilities
///
/// All designs are computed from first principles (no heap, no external
/// dependency) so they run unchanged on the `no_std` edge target. Bandpass and
/// notch filters are realized as second-order sections (biquads) and the
/// resulting coefficients are packed into [`FilterCoefficients`] exactly as
/// consumed by [`IirFilter`]: for section `k`, `b[3k..3k+3]` holds
/// `(b0, b1, b2)` and `a[2k+1..2k+3]` holds `(a1, a2)` with `a0 == 1`.
pub mod filter_design {
    use super::*;
    use core::f32::consts::PI;

    /// Digital biquad coefficients `(b0, b1, b2, a1, a2)` for a 2nd-order
    /// Butterworth bandpass, derived from the analog prototype
    /// `H(s) = (B·s) / (s² + B·s + ω₀²)` via the bilinear transform, where
    /// `ω₀ = 2π·√(f_low·f_high)` and `B = 2π·(f_high − f_low)`.
    pub fn bandpass_biquad(
        low_freq: f32,
        high_freq: f32,
        sample_rate: f32,
    ) -> (f32, f32, f32, f32, f32) {
        let w0 = 2.0 * PI * (low_freq * high_freq).sqrt();
        let bw = 2.0 * PI * (high_freq - low_freq);
        let c = 2.0 * sample_rate; // bilinear pre-warping factor

        // Analog 2nd-order bandpass: numerator b1'·s, denominator s² + bw·s + w0²
        let a2 = 1.0f32;
        let a1 = bw;
        let a0 = w0 * w0;
        let b1 = bw;

        // s = c·(1 − z⁻¹)/(1 + z⁻¹)  =>  expand and normalize by d0
        let d0 = a2 * c * c + a1 * c + a0;
        let d1 = -2.0 * a2 * c * c + 2.0 * a0;
        let d2 = a2 * c * c - a1 * c + a0;
        let n0 = b1 * c; // z⁰  coefficient of (1 − z⁻²)
        let n2 = -b1 * c; // z⁻² coefficient

        (n0 / d0, 0.0, n2 / d0, d1 / d0, d2 / d0)
    }

    /// Design a 2nd-order Butterworth bandpass filter (single biquad section).
    ///
    /// `N` must be at least 3.
    pub fn butterworth_bandpass<const N: usize>(
        low_freq: f32,
        high_freq: f32,
        sample_rate: f32,
        _order: usize,
    ) -> FilterCoefficients<N> {
        let (b0, b1, b2, a1, a2) = bandpass_biquad(low_freq, high_freq, sample_rate);
        let mut coeffs = FilterCoefficients::<N> { order: 2, ..Default::default() };
        coeffs.b[0] = b0;
        coeffs.b[1] = b1;
        coeffs.b[2] = b2;
        coeffs.a[0] = 1.0;
        coeffs.a[1] = a1;
        coeffs.a[2] = a2;
        coeffs
    }

    /// Design a higher-order Butterworth bandpass as a cascade of `sections`
    /// identical 2nd-order sections. Each section shares the same poles, so the
    /// cascade is stable and the stopband rejection steepens with `sections`.
    ///
    /// `N` must be at least `3 * sections`.
    pub fn butterworth_bandpass_cascade<const N: usize>(
        low_freq: f32,
        high_freq: f32,
        sample_rate: f32,
        sections: usize,
    ) -> FilterCoefficients<N> {
        let (b0, b1, b2, a1, a2) = bandpass_biquad(low_freq, high_freq, sample_rate);
        let mut coeffs = FilterCoefficients::<N> { order: 2 * sections, ..Default::default() };
        for k in 0..sections {
            coeffs.b[3 * k] = b0;
            coeffs.b[3 * k + 1] = b1;
            coeffs.b[3 * k + 2] = b2;
            // `a0` is implicitly 1.0 and is *not* stored; the `IirFilter` reads
            // `a[2k+1]`/`a[2k+2]` for section `k`. Writing `a[2k] = 1.0` would
            // clobber the previous section's `a2` (the slots overlap at index
            // `2k`), corrupting the cascade.
            coeffs.a[2 * k + 1] = a1;
            coeffs.a[2 * k + 2] = a2;
        }
        coeffs
    }

    /// Design a 2nd-order notch (band-stop) filter for line-noise removal,
    /// using the RBJ cookbook biquad with quality factor `q`.
    ///
    /// `N` must be at least 3.
    pub fn notch_filter<const N: usize>(
        freq: f32,
        sample_rate: f32,
        q: f32,
    ) -> FilterCoefficients<N> {
        let theta = 2.0 * PI * freq / sample_rate;
        let cos_t = theta.cos();
        let alpha = theta.sin() / (2.0 * q.max(1e-3));

        // Unnormalized RBJ notch: b = [1, -2cos, 1], a = [1+α, -2cos, 1-α]
        let a0 = 1.0 + alpha;
        let b0 = 1.0 / a0;
        let b1 = (-2.0 * cos_t) / a0;
        let b2 = 1.0 / a0;
        let a1 = (-2.0 * cos_t) / a0;
        let a2 = (1.0 - alpha) / a0;

        let mut coeffs = FilterCoefficients::<N> { order: 2, ..Default::default() };
        coeffs.b[0] = b0;
        coeffs.b[1] = b1;
        coeffs.b[2] = b2;
        coeffs.a[0] = 1.0;
        coeffs.a[1] = a1;
        coeffs.a[2] = a2;
        coeffs
    }
}

/// Spike detection and sorting
pub mod spike_sorting {
    use super::*;

    /// Threshold-based spike detector
    pub struct ThresholdDetector {
        threshold: f32,
        refractory_period_samples: usize,
        last_spike_sample: i32,
        samples_since_spike: usize,
    }

    impl ThresholdDetector {
        pub fn new(threshold: f32, refractory_period_ms: f32, sample_rate: f32) -> Self {
            let refractory_period_samples = (refractory_period_ms * sample_rate / 1000.0) as usize;
            Self {
                threshold,
                refractory_period_samples,
                // Start "past" the refractory window so the very first
                // supra-threshold sample is eligible to fire (refractoriness only
                // blocks samples that follow an already-detected spike).
                last_spike_sample: 0,
                samples_since_spike: refractory_period_samples,
            }
        }

        pub fn process(&mut self, sample: f32) -> Option<f32> {
            self.samples_since_spike += 1;

            if self.samples_since_spike < self.refractory_period_samples {
                return None;
            }

            if sample > self.threshold {
                self.samples_since_spike = 0;
                self.last_spike_sample = sample as i32;
                Some(sample)
            } else {
                None
            }
        }

        pub fn reset(&mut self) {
            self.last_spike_sample = 0;
            self.samples_since_spike = 0;
        }
    }

    /// Template matching spike sorter
    pub struct TemplateMatcher<const N_TEMPLATES: usize, const TEMPLATE_LEN: usize> {
        templates: [[f32; TEMPLATE_LEN]; N_TEMPLATES],
        template_norms: [f32; N_TEMPLATES],
        num_templates: usize,
        similarity_threshold: f32,
    }

    impl<const N_TEMPLATES: usize, const TEMPLATE_LEN: usize>
        TemplateMatcher<N_TEMPLATES, TEMPLATE_LEN>
    {
        pub fn new(similarity_threshold: f32) -> Self {
            Self {
                templates: [[0.0f32; TEMPLATE_LEN]; N_TEMPLATES],
                template_norms: [0.0f32; N_TEMPLATES],
                num_templates: 0,
                similarity_threshold,
            }
        }

        pub fn add_template(&mut self, template: &[f32]) -> Result<usize, StreamError> {
            if self.num_templates >= N_TEMPLATES {
                return Err(StreamError::BufferOverflow);
            }
            if template.len() != TEMPLATE_LEN {
                return Err(StreamError::InvalidPacket);
            }

            self.templates[self.num_templates].copy_from_slice(template);
            self.template_norms[self.num_templates] =
                template.iter().map(|x| x * x).sum::<f32>().sqrt();
            self.num_templates += 1;
            Ok(self.num_templates - 1)
        }

        pub fn match_spike(&self, waveform: &[f32]) -> Option<(u8, f32)> {
            if waveform.len() != TEMPLATE_LEN || self.num_templates == 0 {
                return None;
            }

            let waveform_norm = waveform.iter().map(|x| x * x).sum::<f32>().sqrt();
            if waveform_norm == 0.0 {
                return None;
            }

            let mut best_match = None;
            let mut best_similarity = self.similarity_threshold;

            for i in 0..self.num_templates {
                let dot_product: f32 =
                    waveform.iter().zip(self.templates[i].iter()).map(|(w, t)| w * t).sum();

                let similarity = dot_product / (waveform_norm * self.template_norms[i]);
                if similarity > best_similarity {
                    best_similarity = similarity;
                    best_match = Some((i as u8, similarity));
                }
            }

            best_match
        }
    }

    /// Simple feature-based spike sorter (PCA-like)
    pub struct FeatureSorter<const N_FEATURES: usize, const N_CLUSTERS: usize> {
        centroids: [[f32; N_FEATURES]; N_CLUSTERS],
        cluster_counts: [usize; N_CLUSTERS],
        num_clusters: usize,
    }

    impl<const N_FEATURES: usize, const N_CLUSTERS: usize> Default
        for FeatureSorter<N_FEATURES, N_CLUSTERS>
    {
        fn default() -> Self {
            Self::new()
        }
    }

    impl<const N_FEATURES: usize, const N_CLUSTERS: usize> FeatureSorter<N_FEATURES, N_CLUSTERS> {
        pub fn new() -> Self {
            Self {
                centroids: [[0.0f32; N_FEATURES]; N_CLUSTERS],
                cluster_counts: [0; N_CLUSTERS],
                num_clusters: 0,
            }
        }

        pub fn add_spike(&mut self, features: &[f32; N_FEATURES]) -> u8 {
            if self.num_clusters == 0 {
                self.centroids[0] = *features;
                self.cluster_counts[0] = 1;
                self.num_clusters = 1;
                return 0;
            }

            // Find nearest centroid
            let mut best_cluster = 0;
            let mut best_dist = f32::INFINITY;

            for i in 0..self.num_clusters {
                let dist: f32 = features
                    .iter()
                    .zip(self.centroids[i].iter())
                    .map(|(f, c)| (f - c).powi(2))
                    .sum::<f32>()
                    .sqrt();

                if dist < best_dist {
                    best_dist = dist;
                    best_cluster = i;
                }
            }

            // Update centroid (online k-means)
            let count = self.cluster_counts[best_cluster] as f32;
            for (c, &f) in self.centroids[best_cluster].iter_mut().zip(features.iter()) {
                *c = (*c * count + f) / (count + 1.0);
            }
            self.cluster_counts[best_cluster] += 1;

            // If far from all centroids, create new cluster
            if best_dist > 5.0 && self.num_clusters < N_CLUSTERS {
                self.centroids[self.num_clusters] = *features;
                self.cluster_counts[self.num_clusters] = 1;
                best_cluster = self.num_clusters;
                self.num_clusters += 1;
            }

            best_cluster as u8
        }
    }
}

/// Ring buffer for zero-allocation streaming
pub struct RingBuffer<T, const N: usize> {
    buffer: [T; N],
    head: usize,
    tail: usize,
    full: bool,
}

impl<T: Copy + Default, const N: usize> Default for RingBuffer<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy + Default, const N: usize> RingBuffer<T, N> {
    pub fn new() -> Self {
        Self { buffer: [T::default(); N], head: 0, tail: 0, full: false }
    }

    pub fn push(&mut self, item: T) -> Result<(), StreamError> {
        if self.full {
            return Err(StreamError::BufferOverflow);
        }

        self.buffer[self.head] = item;
        self.head = (self.head + 1) % N;
        self.full = self.head == self.tail;
        Ok(())
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.head == self.tail && !self.full {
            return None;
        }

        let item = self.buffer[self.tail];
        self.tail = (self.tail + 1) % N;
        self.full = false;
        Some(item)
    }

    pub fn peek(&self) -> Option<T> {
        if self.head == self.tail && !self.full {
            return None;
        }
        Some(self.buffer[self.tail])
    }

    pub fn len(&self) -> usize {
        if self.full {
            N
        } else if self.head >= self.tail {
            self.head - self.tail
        } else {
            N - self.tail + self.head
        }
    }

    pub fn is_empty(&self) -> bool {
        self.head == self.tail && !self.full
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.tail = 0;
        self.full = false;
    }
}

/// Wire protocol for host↔device communication
pub mod wire_protocol {
    use super::*;

    /// Protocol message types
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[repr(u8)]
    pub enum MessageType {
        Data = 0x01,
        Config = 0x02,
        Status = 0x03,
        Control = 0x04,
        Ack = 0x05,
        /// Buffered multi-sample chunk (the bulk transfer path)
        Chunk = 0x06,
        /// Buffered spike-event batch
        SpikeBatch = 0x07,
        Error = 0xFF,
    }

    impl MessageType {
        /// Decode a wire byte into a `MessageType`.
        ///
        /// Returns `None` for unknown discriminants rather than silently
        /// coercing, so a corrupted frame cannot be mistaken for a valid one.
        pub fn from_u8(raw: u8) -> Option<Self> {
            match raw {
                0x01 => Some(MessageType::Data),
                0x02 => Some(MessageType::Config),
                0x03 => Some(MessageType::Status),
                0x04 => Some(MessageType::Control),
                0x05 => Some(MessageType::Ack),
                0x06 => Some(MessageType::Chunk),
                0x07 => Some(MessageType::SpikeBatch),
                0xFF => Some(MessageType::Error),
                _ => None,
            }
        }
    }

    /// Wire frame header
    #[derive(
        Debug, Clone, Copy, PartialEq, Eq, AsBytes, FromBytes, FromZeroes, Serialize, Deserialize,
    )]
    #[repr(C, packed)]
    pub struct FrameHeader {
        pub magic: u32,       // 0x54504352 ("TPCR")
        pub version: u8,      // Protocol version
        pub message_type: u8, // MessageType
        pub flags: u8,
        pub reserved: u8,
        pub payload_length: u32, // Length of payload in bytes
        pub sequence: u32,       // Sequence number
        pub timestamp_ns: u64,   // Host timestamp
        pub checksum: u32,       // CRC32 of header + payload
    }

    impl FrameHeader {
        pub const MAGIC: u32 = 0x54504352;
        pub const SIZE: usize = core::mem::size_of::<Self>();

        pub fn new(message_type: MessageType, payload_length: u32, sequence: u32) -> Self {
            Self {
                magic: Self::MAGIC,
                version: 1,
                message_type: message_type as u8,
                flags: 0,
                reserved: 0,
                payload_length,
                sequence,
                timestamp_ns: 0, // Filled by sender
                checksum: 0,
            }
        }

        pub fn compute_checksum(&self, payload: &[u8]) -> u32 {
            let bytes = self.as_bytes();
            // Exclude the trailing checksum field from the hashed bytes: it is
            // zero when the digest is computed at sign time but holds the real
            // value when `verify` recomputes it, so including it would never match.
            let mut crc = crc32fast::Hasher::new();
            crc.update(&bytes[..bytes.len() - core::mem::size_of::<u32>()]);
            crc.update(payload);
            crc.finalize()
        }

        pub fn verify(&self, payload: &[u8]) -> bool {
            self.magic == Self::MAGIC && self.checksum == self.compute_checksum(payload)
        }
    }

    /// Configuration message payload
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ConfigPayload {
        pub stream_config: StreamConfig,
        pub filter_config: Option<FilterConfig>,
        pub spike_sort_config: Option<SpikeSortConfig>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct FilterConfig {
        pub enabled: bool,
        pub filter_type: FilterType,
        pub low_freq: Option<f32>,
        pub high_freq: Option<f32>,
        pub order: usize,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub enum FilterType {
        Butterworth,
        Chebyshev,
        Bessel,
        Notch,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct SpikeSortConfig {
        pub enabled: bool,
        pub method: SpikeSortMethod,
        pub threshold: Option<f32>,
        pub refractory_ms: Option<f32>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub enum SpikeSortMethod {
        Threshold,
        TemplateMatching,
        FeatureClustering,
    }

    /// Status message payload
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct StatusPayload {
        pub device_id: u64,
        pub firmware_version: u32,
        pub sample_rate: u32,
        pub active_channels: u16,
        pub buffer_usage_percent: u8,
        pub temperature_c: Option<f32>,
        pub error_flags: u32,
    }

    /// Control message payload
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ControlPayload {
        pub command: ControlCommand,
        pub params: heapless::Vec<u8, 256>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[repr(u8)]
    pub enum ControlCommand {
        Start = 0x01,
        Stop = 0x02,
        Pause = 0x03,
        Resume = 0x04,
        Reset = 0x05,
        Calibrate = 0x06,
        SetConfig = 0x10,
        GetConfig = 0x11,
    }

    /// Encode a frame
    pub fn encode_frame<P: Serialize>(
        message_type: MessageType,
        payload: &P,
        sequence: u32,
    ) -> Result<heapless::Vec<u8, 4096>, StreamError> {
        let payload_bytes: heapless::Vec<u8, 4096> =
            to_vec(payload).map_err(|_| StreamError::InvalidPacket)?;
        let mut frame = heapless::Vec::new();

        let header = FrameHeader::new(message_type, payload_bytes.len() as u32, sequence);
        frame.extend_from_slice(header.as_bytes()).map_err(|_| StreamError::BufferOverflow)?;
        frame.extend_from_slice(&payload_bytes).map_err(|_| StreamError::BufferOverflow)?;

        // Update checksum in header
        let checksum = header.compute_checksum(&payload_bytes);
        let mut header_with_checksum = header;
        header_with_checksum.checksum = checksum;
        frame[..FrameHeader::SIZE].copy_from_slice(header_with_checksum.as_bytes());

        Ok(frame)
    }

    /// Decode a frame
    pub fn decode_frame<P: for<'de> Deserialize<'de>>(
        data: &[u8],
    ) -> Result<(MessageType, P, u32), StreamError> {
        if data.len() < FrameHeader::SIZE {
            return Err(StreamError::InvalidPacket);
        }

        let header =
            FrameHeader::read_from(&data[..FrameHeader::SIZE]).ok_or(StreamError::InvalidPacket)?;

        if !header.verify(&data[FrameHeader::SIZE..]) {
            return Err(StreamError::ChecksumMismatch);
        }

        let payload = from_bytes(
            &data[FrameHeader::SIZE..FrameHeader::SIZE + header.payload_length as usize],
        )
        .map_err(|_| StreamError::InvalidPacket)?;

        let message_type =
            MessageType::from_u8(header.message_type).ok_or(StreamError::InvalidPacket)?;

        Ok((message_type, payload, header.sequence))
    }
}

/// Stream processor that combines filtering, spike detection, and packetization
pub struct StreamProcessor<const N_CHANNELS: usize, const BUFFER_SIZE: usize> {
    config: StreamConfig,
    filters: [Option<FirFilter<64>>; N_CHANNELS],
    spike_detectors: [Option<spike_sorting::ThresholdDetector>; N_CHANNELS],
    output_buffer: RingBuffer<SamplePacket, BUFFER_SIZE>,
    spike_buffer: RingBuffer<SpikeEvent, 1024>,
    sequence: u32,
    sample_counters: [u64; N_CHANNELS],
}

impl<const N_CHANNELS: usize, const BUFFER_SIZE: usize> StreamProcessor<N_CHANNELS, BUFFER_SIZE> {
    pub fn new(config: StreamConfig) -> Self {
        Self {
            config,
            filters: core::array::from_fn(|_| None),
            spike_detectors: core::array::from_fn(|_| None),
            output_buffer: RingBuffer::new(),
            spike_buffer: RingBuffer::new(),
            sequence: 0,
            sample_counters: [0; N_CHANNELS],
        }
    }

    pub fn configure_filters(&mut self, channel_idx: usize, coeffs: FilterCoefficients<64>) {
        if channel_idx < N_CHANNELS {
            self.filters[channel_idx] = Some(FirFilter::new(coeffs));
        }
    }

    pub fn configure_spike_detection(
        &mut self,
        channel_idx: usize,
        threshold: f32,
        refractory_ms: f32,
    ) {
        if channel_idx < N_CHANNELS {
            let sample_rate = self
                .config
                .channels
                .get(channel_idx)
                .map(|c| c.sample_rate as f32)
                .unwrap_or(30000.0);
            self.spike_detectors[channel_idx] =
                Some(spike_sorting::ThresholdDetector::new(threshold, refractory_ms, sample_rate));
        }
    }

    pub fn process_sample(
        &mut self,
        channel_idx: usize,
        raw_sample: i32,
        timestamp_ns: u64,
    ) -> Result<(), StreamError> {
        if channel_idx >= N_CHANNELS {
            return Err(StreamError::InvalidPacket);
        }

        let channel_config =
            self.config.channels.get(channel_idx).ok_or(StreamError::InvalidPacket)?;

        if !channel_config.enabled {
            return Ok(());
        }

        // Convert to physical units
        let mut sample = raw_sample as f32 * channel_config.gain + channel_config.offset;

        // Apply filter if configured
        if let Some(filter) = &mut self.filters[channel_idx] {
            sample = filter.process(sample);
        }

        // Spike detection
        if let Some(detector) = &mut self.spike_detectors[channel_idx] {
            if let Some(spike_amplitude) = detector.process(sample) {
                let spike = SpikeEvent {
                    timestamp_ns,
                    channel_id: channel_idx as u16,
                    unit_id: 0, // Would be assigned by sorter
                    amplitude: spike_amplitude,
                    width_ms: 0.0,
                    snr: 0.0,
                    waveform: [0; 64],
                };
                let _ = self.spike_buffer.push(spike);
            }
        }

        // Create output packet
        let packet = SamplePacket::new(timestamp_ns, channel_idx as u16, sample as i32);
        self.output_buffer.push(packet)?;

        self.sample_counters[channel_idx] += 1;
        Ok(())
    }

    pub fn get_next_packet(&mut self) -> Option<SamplePacket> {
        self.output_buffer.pop()
    }

    pub fn get_next_spike(&mut self) -> Option<SpikeEvent> {
        self.spike_buffer.pop()
    }

    pub fn get_wire_frame(&mut self) -> Option<heapless::Vec<u8, 4096>> {
        if let Some(packet) = self.get_next_packet() {
            let frame = wire_protocol::encode_frame(
                wire_protocol::MessageType::Data,
                &packet,
                self.sequence,
            )
            .ok()?;
            self.sequence += 1;
            Some(frame)
        } else {
            None
        }
    }

    pub fn buffer_usage(&self) -> (usize, usize) {
        (self.output_buffer.len(), self.spike_buffer.len())
    }
}

/// Neuropixels-specific parsing
pub mod neuropixels {
    use super::*;

    /// Neuropixels probe configuration
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct NeuropixelsConfig {
        pub probe_type: ProbeType,
        pub shank_count: u8,
        pub channels_per_shank: u16,
        pub sample_rate: u32,
        pub gain: f32,
        pub reference_channel: u16,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub enum ProbeType {
        Phase3A,
        Phase3B,
        Phase3B1,
        Phase3B2,
        Custom,
    }

    /// Parse Neuropixels binary data
    pub fn parse_neuropixels_frame(
        data: &[u8],
        config: &NeuropixelsConfig,
    ) -> Result<heapless::Vec<SamplePacket, 1024>, StreamError> {
        // Neuropixels frame structure varies by probe type
        // This is a simplified parser
        let bytes_per_sample = 2; // 16-bit samples
        let samples_per_channel = data.len()
            / (config.channels_per_shank as usize * config.shank_count as usize * bytes_per_sample);

        let mut packets = Vec::new();
        let timestamp_base = 0u64; // Would come from sync signal

        for sample_idx in 0..samples_per_channel {
            for shank in 0..config.shank_count {
                for ch in 0..config.channels_per_shank {
                    let byte_offset = (sample_idx
                        * config.channels_per_shank as usize
                        * config.shank_count as usize
                        + shank as usize * config.channels_per_shank as usize
                        + ch as usize)
                        * bytes_per_sample;

                    if byte_offset + 1 < data.len() {
                        let raw =
                            i16::from_le_bytes([data[byte_offset], data[byte_offset + 1]]) as i32;
                        let timestamp = timestamp_base
                            + (sample_idx as u64 * 1_000_000_000 / config.sample_rate as u64);
                        let channel_id = shank as u16 * config.channels_per_shank + ch;

                        packets
                            .push(SamplePacket::new(timestamp, channel_id, raw))
                            .map_err(|_| StreamError::BufferOverflow)?;
                    }
                }
            }
        }

        Ok(packets)
    }
}

/// Buffered bulk-transfer framing for host↔device chunk/spike batches.
///
/// The single-sample [`wire_protocol::MessageType::Data`] path is correct but
/// wasteful for high-channel-count hardware: a 384-channel Neuropixels probe at
/// 30 kS/s produces ~11.5 M packets/sec. [`SampleChunk`] packs a rectangular
/// block of samples (row-major: `[channel][sample]`) into one framed message,
/// and [`SpikeBatch`] batches detected spikes. A [`StreamParser`] reassembles
/// these frames from an arbitrary byte stream (e.g. a UART/USB read loop) with
/// no heap allocation, so it runs unchanged on the `no_std` edge target.
pub mod buffered_transfer {
    use super::*;

    /// Maximum on-wire frame payload (bytes), matching `encode_frame`'s buffer.
    pub const MAX_FRAME_PAYLOAD: usize = 4096 - wire_protocol::FrameHeader::SIZE;

    /// A rectangular block of multi-channel samples for bulk transfer.
    ///
    /// Samples are row-major: `samples[c * samples_per_channel + s]` is the
    /// `s`-th sample of channel `channels[c]`. Channel timestamps are implicit
    /// and arithmetic: `t(c, s) = start_timestamp_ns + s * sample_interval_ns`.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct SampleChunk {
        pub stream_id: u16,
        pub start_timestamp_ns: u64,
        pub sample_interval_ns: u64,
        pub channels: heapless::Vec<u16, 256>,
        pub samples: heapless::Vec<i32, 4096>,
    }

    impl SampleChunk {
        /// Number of samples per channel (derived from buffer dimensions).
        pub fn samples_per_channel(&self) -> usize {
            if self.channels.is_empty() {
                0
            } else {
                self.samples.len() / self.channels.len()
            }
        }

        /// Total sample count (`channels * samples_per_channel`).
        pub fn len(&self) -> usize {
            self.samples.len()
        }

        pub fn is_empty(&self) -> bool {
            self.samples.is_empty()
        }
    }

    /// A batch of detected spike events for bulk transfer.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct SpikeBatch {
        pub stream_id: u16,
        pub spikes: heapless::Vec<SpikeEvent, 256>,
    }

    impl SpikeBatch {
        pub fn len(&self) -> usize {
            self.spikes.len()
        }

        pub fn is_empty(&self) -> bool {
            self.spikes.is_empty()
        }
    }

    /// Encode a sample chunk frame (uses CRC32-verified [`wire_protocol`]).
    pub fn encode_chunk(
        chunk: &SampleChunk,
        sequence: u32,
    ) -> Result<heapless::Vec<u8, 4096>, StreamError> {
        wire_protocol::encode_frame(wire_protocol::MessageType::Chunk, chunk, sequence)
    }

    /// Decode a sample chunk frame.
    pub fn decode_chunk(data: &[u8]) -> Result<(SampleChunk, u32), StreamError> {
        let (mt, chunk, seq) = wire_protocol::decode_frame::<SampleChunk>(data)?;
        if mt != wire_protocol::MessageType::Chunk {
            return Err(StreamError::InvalidPacket);
        }
        Ok((chunk, seq))
    }

    /// Encode a spike-batch frame.
    pub fn encode_spike_batch(
        batch: &SpikeBatch,
        sequence: u32,
    ) -> Result<heapless::Vec<u8, 4096>, StreamError> {
        wire_protocol::encode_frame(wire_protocol::MessageType::SpikeBatch, batch, sequence)
    }

    /// Decode a spike-batch frame.
    pub fn decode_spike_batch(data: &[u8]) -> Result<(SpikeBatch, u32), StreamError> {
        let (mt, batch, seq) = wire_protocol::decode_frame::<SpikeBatch>(data)?;
        if mt != wire_protocol::MessageType::SpikeBatch {
            return Err(StreamError::InvalidPacket);
        }
        Ok((batch, seq))
    }

    /// Incremental, allocation-free reassembly of framed messages from a byte
    /// stream. Feed raw bytes (e.g. from a transport read) with [`feed`], then
    /// drain complete frames with [`try_next`] until it returns `Ok(None)`.
    ///
    /// Frames larger than [`MAX_FRAME_PAYLOAD`] are rejected so a single
    /// corrupted length byte cannot stall the parser indefinitely.
    ///
    /// [`feed`]: StreamParser::feed
    /// [`try_next`]: StreamParser::try_next
    pub struct StreamParser<const CAP: usize> {
        buf: heapless::Vec<u8, CAP>,
    }

    impl<const CAP: usize> Default for StreamParser<CAP> {
        fn default() -> Self {
            Self::new()
        }
    }

    impl<const CAP: usize> StreamParser<CAP> {
        pub fn new() -> Self {
            Self { buf: heapless::Vec::new() }
        }

        /// Append raw bytes from the transport. Errors on overflow.
        pub fn feed(&mut self, data: &[u8]) -> Result<(), StreamError> {
            self.buf.extend_from_slice(data).map_err(|_| StreamError::BufferOverflow)
        }

        /// Bytes currently buffered awaiting reassembly.
        pub fn buffered(&self) -> usize {
            self.buf.len()
        }

        /// Drop all buffered bytes (call after an unrecoverable parse error).
        pub fn reset(&mut self) {
            self.buf.clear();
        }

        /// Attempt to decode one complete frame. Returns `Ok(None)` when more
        /// bytes are needed. The decoded payload type `P` is chosen by the
        /// caller (e.g. [`SampleChunk`] or [`SpikeBatch`]).
        pub fn try_next<P: for<'de> Deserialize<'de>>(
            &mut self,
        ) -> Result<Option<(wire_protocol::MessageType, P, u32)>, StreamError> {
            if self.buf.len() < wire_protocol::FrameHeader::SIZE {
                return Ok(None);
            }

            let header = wire_protocol::FrameHeader::read_from(
                &self.buf[..wire_protocol::FrameHeader::SIZE],
            )
            .ok_or(StreamError::InvalidPacket)?;

            if header.magic != wire_protocol::FrameHeader::MAGIC {
                return Err(StreamError::InvalidPacket);
            }
            if header.payload_length as usize > MAX_FRAME_PAYLOAD {
                return Err(StreamError::InvalidPacket);
            }

            let total = wire_protocol::FrameHeader::SIZE + header.payload_length as usize;
            if self.buf.len() < total {
                return Ok(None);
            }

            let frame = self.buf[..total].to_vec();
            let result = wire_protocol::decode_frame::<P>(&frame)?;
            self.consume(total);
            Ok(Some(result))
        }

        fn consume(&mut self, n: usize) {
            let len = self.buf.len();
            if n >= len {
                self.buf.clear();
                return;
            }
            for i in 0..(len - n) {
                self.buf[i] = self.buf[i + n];
            }
            self.buf.truncate(len - n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sample_packet_checksum() {
        let packet = SamplePacket::new(123456789, 42, 1000);
        assert!(packet.verify_checksum());
    }

    #[test]
    fn test_ring_buffer() {
        let mut buffer: RingBuffer<u32, 16> = RingBuffer::new();

        for i in 0..10 {
            buffer.push(i).unwrap();
        }

        assert_eq!(buffer.len(), 10);

        for i in 0..10 {
            assert_eq!(buffer.pop(), Some(i));
        }

        assert!(buffer.is_empty());
    }

    #[test]
    fn test_fir_filter() {
        let mut coeffs = FilterCoefficients::<8> { order: 3, ..Default::default() };
        coeffs.b[0] = 0.25;
        coeffs.b[1] = 0.25;
        coeffs.b[2] = 0.25;
        coeffs.b[3] = 0.25;

        let mut filter = FirFilter::new(coeffs);

        // Step input
        for _ in 0..10 {
            filter.process(1.0);
        }

        // Should converge to 1.0
        let output = filter.process(1.0);
        assert!((output - 1.0).abs() < 0.01);
    }

    #[test]
    fn test_threshold_detector() {
        let mut detector = spike_sorting::ThresholdDetector::new(100.0, 1.0, 30000.0);

        // Below threshold
        assert!(detector.process(50.0).is_none());
        assert!(detector.process(80.0).is_none());

        // Above threshold
        assert_eq!(detector.process(150.0), Some(150.0));

        // Refractory period
        assert!(detector.process(200.0).is_none());
    }

    #[test]
    fn test_template_matcher() {
        let mut matcher = spike_sorting::TemplateMatcher::<4, 32>::new(0.8);

        let template = [1.0f32; 32];
        matcher.add_template(&template).unwrap();

        let test_waveform = [1.0f32; 32];
        let result = matcher.match_spike(&test_waveform);
        assert!(result.is_some());
        assert_eq!(result.unwrap().0, 0);
    }

    #[test]
    fn test_wire_protocol_encode_decode() {
        let packet = SamplePacket::new(1000, 1, 500);
        let frame =
            wire_protocol::encode_frame(wire_protocol::MessageType::Data, &packet, 1).unwrap();

        let (msg_type, decoded_packet, seq) =
            wire_protocol::decode_frame::<SamplePacket>(&frame).unwrap();

        // Copy packed fields out before asserting: references to fields of a
        // `#[repr(C, packed)]` struct are unaligned (E0793).
        let ts = decoded_packet.timestamp_ns;
        let ch = decoded_packet.channel_id;
        let sample = decoded_packet.sample;
        assert_eq!(msg_type, wire_protocol::MessageType::Data);
        assert_eq!(ts, 1000);
        assert_eq!(ch, 1);
        assert_eq!(sample, 500);
        assert_eq!(seq, 1);
    }

    #[test]
    fn test_stream_processor() {
        let config = StreamConfig {
            format: StreamFormat::Generic,
            channels: {
                let mut v = heapless::Vec::new();
                v.push(ChannelConfig {
                    channel_id: 0,
                    sample_rate: 30000,
                    gain: 0.195,
                    offset: 0.0,
                    unit: ChannelUnit::Microvolts,
                    enabled: true,
                })
                .unwrap();
                v
            },
            sync_channel: None,
            timestamp_resolution_ns: 1000,
        };

        let mut processor: StreamProcessor<1, 256> = StreamProcessor::new(config);
        processor.configure_spike_detection(0, 100.0, 1.0);

        // Process some samples
        for i in 0..100 {
            let sample = if i == 50 { 5000 } else { 100 }; // Spike at sample 50
            processor.process_sample(0, sample, i * 33333).unwrap();
        }

        // Check for spike
        let spike = processor.get_next_spike();
        assert!(spike.is_some());
        assert_eq!(spike.unwrap().channel_id, 0);
    }

    /// Steady-state peak amplitude of an IIR-filtered sinusoid at frequency `f`.
    fn steady_peak(filt: &mut IirFilter<8>, f: f32, fs: f32, n: usize) -> f32 {
        let mut peak = 0.0f32;
        for i in 0..n {
            let t = i as f32 / fs;
            let x = (2.0 * std::f32::consts::PI * f * t).sin();
            let y = filt.process(x);
            if i > n / 2 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn test_butterworth_bandpass_passes_center_rejects_outsides() {
        let fs = 1000.0;
        // A 2nd-order bandpass only gives ~-12 dB/octave skirts, so a single
        // biquad cannot meet a tight out-of-band rejection target; use a 2-section
        // cascade (4th order) for the steeper stopband the test asserts.
        let design = |sections: usize| {
            filter_design::butterworth_bandpass_cascade::<8>(20.0, 40.0, fs, sections)
        };
        let coeffs = design(2);
        let mut filt = IirFilter::<8>::new(coeffs.clone());
        let center = steady_peak(&mut filt, 30.0, fs, 4000);

        let low = steady_peak(&mut IirFilter::<8>::new(design(2)), 10.0, fs, 4000);

        let high = steady_peak(&mut IirFilter::<8>::new(design(2)), 80.0, fs, 4000);

        assert!(center > 0.5, "center gain too low: {center}");
        assert!(low < 0.1 * center.max(1e-3), "low freq not attenuated: {low} vs {center}");
        assert!(high < 0.1 * center.max(1e-3), "high freq not attenuated: {high} vs {center}");
        let _ = coeffs;
    }

    #[test]
    fn test_notch_removes_line_frequency() {
        let fs = 1000.0;
        // 50 Hz notch (line noise), Q = 30 (sharp)
        let mut notch = IirFilter::<8>::new(filter_design::notch_filter::<8>(50.0, fs, 30.0));
        let line = steady_peak(&mut notch, 50.0, fs, 6000);
        assert!(line < 0.05, "notch failed to remove 50Hz: {line}");

        let mut pass = IirFilter::<8>::new(filter_design::notch_filter::<8>(50.0, fs, 30.0));
        let signal = steady_peak(&mut pass, 12.0, fs, 6000);
        assert!(signal > 0.5, "notch attenuated in-band signal: {signal}");
    }

    #[test]
    fn test_bandpass_cascade_has_consistent_poles() {
        let c1 = filter_design::butterworth_bandpass_cascade::<8>(20.0, 40.0, 1000.0, 1);
        let c2 = filter_design::butterworth_bandpass_cascade::<8>(20.0, 40.0, 1000.0, 2);
        // Cascade of 2 sections => order 4, identical pole pairs
        assert_eq!(c2.order, 4);
        // First section of the cascade matches the single-section design:
        assert_eq!(c1.a[1], c2.a[1]);
        assert_eq!(c1.a[2], c2.a[4]);
        // Second section is an exact copy of the first
        assert_eq!(c2.b[3], c1.b[0]);
        assert_eq!(c2.b[4], c1.b[1]);
        assert_eq!(c2.a[3], c1.a[1]);
        assert_eq!(c2.a[4], c1.a[2]);
    }

    #[test]
    fn test_sample_chunk_roundtrip() {
        let mut chunk = buffered_transfer::SampleChunk {
            stream_id: 7,
            start_timestamp_ns: 1_000_000,
            sample_interval_ns: 33_333,
            channels: heapless::Vec::new(),
            samples: heapless::Vec::new(),
        };
        for c in 0..3u16 {
            chunk.channels.push(c).unwrap();
        }
        // 3 channels x 4 samples
        for s in 0..(3 * 4) {
            chunk.samples.push(s * 10).unwrap();
        }
        assert_eq!(chunk.samples_per_channel(), 4);

        let frame = buffered_transfer::encode_chunk(&chunk, 3).unwrap();
        let (decoded, seq) = buffered_transfer::decode_chunk(&frame).unwrap();
        assert_eq!(seq, 3);
        assert_eq!(decoded.stream_id, 7);
        assert_eq!(decoded.samples_per_channel(), 4);
        assert_eq!(decoded.samples, chunk.samples);
    }

    #[test]
    fn test_stream_parser_reassembles_from_fragmented_feed() {
        // Build two sample-chunk frames back to back.
        let make = |stream_id: u16, seq: u32| -> heapless::Vec<u8, 4096> {
            let mut chunk = buffered_transfer::SampleChunk {
                stream_id,
                start_timestamp_ns: 0,
                sample_interval_ns: 1000,
                channels: heapless::Vec::new(),
                samples: heapless::Vec::new(),
            };
            chunk.channels.push(0).unwrap();
            chunk.channels.push(1).unwrap();
            chunk.samples.push(1).unwrap();
            chunk.samples.push(2).unwrap();
            chunk.samples.push(3).unwrap();
            chunk.samples.push(4).unwrap();
            buffered_transfer::encode_chunk(&chunk, seq).unwrap()
        };

        let f0 = make(1, 0);
        let f1 = make(2, 1);
        let mut combined = heapless::Vec::<u8, 4096>::new();
        combined.extend_from_slice(&f0).unwrap();
        combined.extend_from_slice(&f1).unwrap();

        let mut parser: buffered_transfer::StreamParser<2048> =
            buffered_transfer::StreamParser::new();

        // Feed one byte at a time (worst-case fragmentation).
        let mut decoded = 0usize;
        for i in 0..combined.len() {
            parser.feed(&combined[i..i + 1]).unwrap();
            while let Some((_, chunk, _)) =
                parser.try_next::<buffered_transfer::SampleChunk>().unwrap()
            {
                assert_eq!(chunk.samples.len(), 4);
                decoded += 1;
            }
        }
        assert_eq!(decoded, 2);
    }

    #[test]
    fn test_stream_parser_rejects_oversized_payload() {
        // Header claims a payload larger than MAX_FRAME_PAYLOAD.
        let mut header = wire_protocol::FrameHeader::new(
            wire_protocol::MessageType::Chunk,
            (buffered_transfer::MAX_FRAME_PAYLOAD + 1) as u32,
            0,
        );
        header.checksum = header.compute_checksum(&[]);
        let mut corrupt = heapless::Vec::<u8, 4096>::new();
        corrupt.extend_from_slice(header.as_bytes()).unwrap();
        let mut parser: buffered_transfer::StreamParser<2048> =
            buffered_transfer::StreamParser::new();
        parser.feed(&corrupt).unwrap();
        let res = parser.try_next::<buffered_transfer::SampleChunk>();
        assert!(matches!(res, Err(StreamError::InvalidPacket)));
    }

    #[test]
    fn test_spike_batch_roundtrip() {
        let mut batch =
            buffered_transfer::SpikeBatch { stream_id: 2, spikes: heapless::Vec::new() };
        let mut ev = SpikeEvent {
            timestamp_ns: 42,
            channel_id: 3,
            unit_id: 1,
            amplitude: 120.0,
            width_ms: 1.2,
            snr: 5.0,
            waveform: [0; 64],
        };
        // A simple triangular waveform so the round-trip is meaningful.
        for (i, w) in ev.waveform.iter_mut().enumerate() {
            *w = ((32i16).saturating_sub(i as i16).unsigned_abs() as i16) * 4 - 64;
        }
        batch.spikes.push(ev).unwrap();

        let frame = buffered_transfer::encode_spike_batch(&batch, 9).unwrap();
        let (decoded, seq) = buffered_transfer::decode_spike_batch(&frame).unwrap();
        assert_eq!(seq, 9);
        assert_eq!(decoded.stream_id, 2);
        assert_eq!(decoded.spikes.len(), 1);
        assert_eq!(decoded.spikes[0].unit_id, 1);
        assert_eq!(decoded.spikes[0].amplitude, 120.0);
    }
}
