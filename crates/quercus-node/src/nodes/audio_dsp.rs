// Quercus Video Editor - Non-Linear Video Editor
// Copyright (C) 2026 Quercus Team
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.

//! Shared audio DSP kernels and node helpers for the built-in audio effect
//! nodes (`EQ`, `Compressor`, `Limiter`, `Gate`, `Ducking`).
//!
//! Both the `quercus-node` behaviors (`value` / `process_samples`) and the
//! `quercus-render` clip/bus mixer execute these kernels directly so static
//! effect chains and node-graph evaluations share identical math, defaults,
//! and parameter clamping.

use crate::input;
use crate::node::NodeCore;
use crate::value::{NodeValue, NodeValueRow, SampleBuffer, ValueType};

/// Standard samples input id shared by all built-in audio effect nodes.
pub const SAMPLES_INPUT: &str = "samples_in";

/// Fallback sample rate (Hz) used when a [`SampleBuffer`] has no accompanying
/// duration to infer the rate from.
pub const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;

/// Minimum EQ band gain in dB.
pub const EQ_GAIN_MIN_DB: f64 = -24.0;
/// Maximum EQ band gain in dB.
pub const EQ_GAIN_MAX_DB: f64 = 24.0;

/// Default compressor threshold in dBFS.
pub const COMP_THRESHOLD_DEFAULT_DB: f64 = -24.0;
/// Minimum compressor threshold in dBFS.
pub const COMP_THRESHOLD_MIN_DB: f64 = -80.0;
/// Maximum compressor threshold in dBFS.
pub const COMP_THRESHOLD_MAX_DB: f64 = 0.0;
/// Default compressor ratio (n:1).
pub const COMP_RATIO_DEFAULT: f64 = 4.0;
/// Minimum compressor ratio.
pub const COMP_RATIO_MIN: f64 = 1.0;
/// Maximum compressor ratio.
pub const COMP_RATIO_MAX: f64 = 40.0;
/// Default compressor attack time in milliseconds.
pub const COMP_ATTACK_DEFAULT_MS: f64 = 10.0;
/// Minimum compressor attack time in milliseconds.
pub const COMP_ATTACK_MIN_MS: f64 = 0.1;
/// Maximum compressor attack time in milliseconds.
pub const COMP_ATTACK_MAX_MS: f64 = 1_000.0;
/// Default compressor release time in milliseconds.
pub const COMP_RELEASE_DEFAULT_MS: f64 = 100.0;
/// Minimum compressor release time in milliseconds.
pub const COMP_RELEASE_MIN_MS: f64 = 1.0;
/// Maximum compressor release time in milliseconds.
pub const COMP_RELEASE_MAX_MS: f64 = 5_000.0;
/// Default compressor makeup gain in dB.
pub const COMP_MAKEUP_DEFAULT_DB: f64 = 0.0;
/// Minimum compressor makeup gain in dB.
pub const COMP_MAKEUP_MIN_DB: f64 = -24.0;
/// Maximum compressor makeup gain in dB.
pub const COMP_MAKEUP_MAX_DB: f64 = 24.0;

/// Default limiter ceiling in dBFS.
pub const LIMITER_CEILING_DEFAULT_DB: f64 = -1.0;
/// Minimum limiter ceiling in dBFS.
pub const LIMITER_CEILING_MIN_DB: f64 = -60.0;
/// Maximum limiter ceiling in dBFS.
pub const LIMITER_CEILING_MAX_DB: f64 = 0.0;
/// Default limiter release time in milliseconds.
pub const LIMITER_RELEASE_DEFAULT_MS: f64 = 50.0;
/// Minimum limiter release time in milliseconds.
pub const LIMITER_RELEASE_MIN_MS: f64 = 1.0;
/// Maximum limiter release time in milliseconds.
pub const LIMITER_RELEASE_MAX_MS: f64 = 5_000.0;

/// Default noise-gate threshold in dBFS.
pub const GATE_THRESHOLD_DEFAULT_DB: f64 = -40.0;
/// Minimum noise-gate threshold in dBFS.
pub const GATE_THRESHOLD_MIN_DB: f64 = -100.0;
/// Maximum noise-gate threshold in dBFS.
pub const GATE_THRESHOLD_MAX_DB: f64 = 0.0;
/// Default noise-gate attack time in milliseconds.
pub const GATE_ATTACK_DEFAULT_MS: f64 = 5.0;
/// Minimum noise-gate attack time in milliseconds.
pub const GATE_ATTACK_MIN_MS: f64 = 0.1;
/// Maximum noise-gate attack time in milliseconds.
pub const GATE_ATTACK_MAX_MS: f64 = 1_000.0;
/// Default noise-gate release time in milliseconds.
pub const GATE_RELEASE_DEFAULT_MS: f64 = 100.0;
/// Minimum noise-gate release time in milliseconds.
pub const GATE_RELEASE_MIN_MS: f64 = 1.0;
/// Maximum noise-gate release time in milliseconds.
pub const GATE_RELEASE_MAX_MS: f64 = 5_000.0;
/// Default noise-gate hold time in milliseconds.
pub const GATE_HOLD_DEFAULT_MS: f64 = 20.0;
/// Minimum noise-gate hold time in milliseconds.
pub const GATE_HOLD_MIN_MS: f64 = 0.0;
/// Maximum noise-gate hold time in milliseconds.
pub const GATE_HOLD_MAX_MS: f64 = 5_000.0;

/// Default sidechain-ducking detector threshold in dBFS.
pub const DUCKING_THRESHOLD_DEFAULT_DB: f64 = -30.0;
/// Minimum sidechain-ducking detector threshold in dBFS.
pub const DUCKING_THRESHOLD_MIN_DB: f64 = -100.0;
/// Maximum sidechain-ducking detector threshold in dBFS.
pub const DUCKING_THRESHOLD_MAX_DB: f64 = 0.0;
/// Default sidechain-ducking gain reduction in dB.
pub const DUCKING_AMOUNT_DEFAULT_DB: f64 = -12.0;
/// Minimum sidechain-ducking gain reduction in dB.
pub const DUCKING_AMOUNT_MIN_DB: f64 = -60.0;
/// Maximum sidechain-ducking gain reduction in dB.
pub const DUCKING_AMOUNT_MAX_DB: f64 = 0.0;
/// Default sidechain-ducking attack time in milliseconds.
pub const DUCKING_ATTACK_DEFAULT_MS: f64 = 50.0;
/// Minimum sidechain-ducking attack time in milliseconds.
pub const DUCKING_ATTACK_MIN_MS: f64 = 0.1;
/// Maximum sidechain-ducking attack time in milliseconds.
pub const DUCKING_ATTACK_MAX_MS: f64 = 5_000.0;
/// Default sidechain-ducking release time in milliseconds.
pub const DUCKING_RELEASE_DEFAULT_MS: f64 = 300.0;
/// Minimum sidechain-ducking release time in milliseconds.
pub const DUCKING_RELEASE_MIN_MS: f64 = 1.0;
/// Maximum sidechain-ducking release time in milliseconds.
pub const DUCKING_RELEASE_MAX_MS: f64 = 10_000.0;

/// Parameters for [`process_eq_interleaved`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqParams {
	/// Low-band gain in dB (clamped to `[-24, 24]`).
	pub low_gain_db: f64,
	/// Mid-band gain in dB (clamped to `[-24, 24]`).
	pub mid_gain_db: f64,
	/// High-band gain in dB (clamped to `[-24, 24]`).
	pub high_gain_db: f64,
}

impl Default for EqParams {
	fn default() -> Self {
		Self {
			low_gain_db: 0.0,
			mid_gain_db: 0.0,
			high_gain_db: 0.0,
		}
	}
}

/// Parameters for [`process_compressor_interleaved`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorParams {
	/// Compression threshold in dBFS (clamped to `[-80, 0]`).
	pub threshold_db: f64,
	/// Compression ratio `n:1` (clamped to `[1, 40]`).
	pub ratio: f64,
	/// Attack time in milliseconds (clamped to `[0.1, 1000]`).
	pub attack_ms: f64,
	/// Release time in milliseconds (clamped to `[1, 5000]`).
	pub release_ms: f64,
	/// Post-compression makeup gain in dB (clamped to `[-24, 24]`).
	pub makeup_db: f64,
}

impl Default for CompressorParams {
	fn default() -> Self {
		Self {
			threshold_db: COMP_THRESHOLD_DEFAULT_DB,
			ratio: COMP_RATIO_DEFAULT,
			attack_ms: COMP_ATTACK_DEFAULT_MS,
			release_ms: COMP_RELEASE_DEFAULT_MS,
			makeup_db: COMP_MAKEUP_DEFAULT_DB,
		}
	}
}

/// Parameters for [`process_limiter_interleaved`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimiterParams {
	/// Peak ceiling in dBFS (clamped to `[-60, 0]`).
	pub ceiling_db: f64,
	/// Release time in milliseconds (clamped to `[1, 5000]`).
	pub release_ms: f64,
}

impl Default for LimiterParams {
	fn default() -> Self {
		Self {
			ceiling_db: LIMITER_CEILING_DEFAULT_DB,
			release_ms: LIMITER_RELEASE_DEFAULT_MS,
		}
	}
}

/// Parameters for [`process_gate_interleaved`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateParams {
	/// Gate opening threshold in dBFS (clamped to `[-100, 0]`).
	pub threshold_db: f64,
	/// Attack time in milliseconds (clamped to `[0.1, 1000]`).
	pub attack_ms: f64,
	/// Release time in milliseconds (clamped to `[1, 5000]`).
	pub release_ms: f64,
	/// Hold time in milliseconds (clamped to `[0, 5000]`).
	pub hold_ms: f64,
}

impl Default for GateParams {
	fn default() -> Self {
		Self {
			threshold_db: GATE_THRESHOLD_DEFAULT_DB,
			attack_ms: GATE_ATTACK_DEFAULT_MS,
			release_ms: GATE_RELEASE_DEFAULT_MS,
			hold_ms: GATE_HOLD_DEFAULT_MS,
		}
	}
}

/// Parameters for [`process_ducking_interleaved`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckingParams {
	/// Sidechain detector threshold in dBFS (clamped to `[-100, 0]`).
	pub threshold_db: f64,
	/// Gain reduction applied while ducked, in dB (clamped to `[-60, 0]`).
	pub amount_db: f64,
	/// Attack time in milliseconds (clamped to `[0.1, 5000]`).
	pub attack_ms: f64,
	/// Release time in milliseconds (clamped to `[1, 10000]`).
	pub release_ms: f64,
}

impl Default for DuckingParams {
	fn default() -> Self {
		Self {
			threshold_db: DUCKING_THRESHOLD_DEFAULT_DB,
			amount_db: DUCKING_AMOUNT_DEFAULT_DB,
			attack_ms: DUCKING_ATTACK_DEFAULT_MS,
			release_ms: DUCKING_RELEASE_DEFAULT_MS,
		}
	}
}

/// Fall back to `default` when `value` is non-finite, then clamp to `[min, max]`.
fn sanitize_param(value: f64, default: f64, min: f64, max: f64) -> f64 {
	if value.is_finite() {
		value.clamp(min, max)
	} else {
		default.clamp(min, max)
	}
}

/// Replace non-finite (`NaN`/`±Inf`) audio samples with silence so IIR/envelope
/// states cannot be poisoned across subsequent frames.
#[inline]
fn sanitize_sample(sample: f32) -> f32 {
	if sample.is_finite() {
		sample
	} else {
		0.0
	}
}

/// Three-band EQ: one-pole low/high split with per-band dB gains.
///
/// `buf` holds `frames * channels` interleaved F32 samples and is modified in
/// place; `rate` is the sample rate in Hz (clamped to at least 1). The low
/// band is a one-pole low-pass at 200 Hz, the high band is the residual above
/// a 4 kHz low-pass, and the mid band is the remainder.
pub fn process_eq_interleaved(
	buf: &mut [f32],
	frames: usize,
	channels: usize,
	rate: f64,
	params: EqParams,
) {
	if channels == 0 || frames == 0 {
		return;
	}
	let frames = frames.min(buf.len() / channels);
	if frames == 0 {
		return;
	}
	let low_db = sanitize_param(params.low_gain_db, 0.0, EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB);
	let mid_db = sanitize_param(params.mid_gain_db, 0.0, EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB);
	let high_db = sanitize_param(params.high_gain_db, 0.0, EQ_GAIN_MIN_DB, EQ_GAIN_MAX_DB);
	if low_db == 0.0 && mid_db == 0.0 && high_db == 0.0 {
		return;
	}
	let rate = if rate.is_finite() {
		rate.max(1.0)
	} else {
		DEFAULT_SAMPLE_RATE
	};
	let low_gain = 10f64.powf(low_db / 20.0) as f32;
	let mid_gain = 10f64.powf(mid_db / 20.0) as f32;
	let high_gain = 10f64.powf(high_db / 20.0) as f32;
	let low_alpha = (1.0 - (-std::f64::consts::TAU * 200.0 / rate).exp()) as f32;
	let high_alpha = (1.0 - (-std::f64::consts::TAU * 4_000.0 / rate).exp()) as f32;
	let mut low = vec![0.0f32; channels];
	let mut high_lp = vec![0.0f32; channels];
	for frame in 0..frames {
		for channel in 0..channels {
			let idx = frame * channels + channel;
			let x = sanitize_sample(buf[idx]);
			low[channel] += low_alpha * (x - low[channel]);
			high_lp[channel] += high_alpha * (x - high_lp[channel]);
			let low_band = low[channel];
			let high_band = x - high_lp[channel];
			let mid_band = x - low_band - high_band;
			buf[idx] = low_band * low_gain + mid_band * mid_gain + high_band * high_gain;
		}
	}
}

/// Feed-forward compressor with a sample-peak detector and exponential
/// attack/release smoothing.
///
/// `buf` holds `frames * channels` interleaved F32 samples and is modified in
/// place; `rate` is the sample rate in Hz (clamped to at least 1). The
/// detector peak is linked across channels and makeup gain is applied after
/// the envelope.
pub fn process_compressor_interleaved(
	buf: &mut [f32],
	frames: usize,
	channels: usize,
	rate: f64,
	params: CompressorParams,
) {
	if channels == 0 || frames == 0 {
		return;
	}
	let frames = frames.min(buf.len() / channels);
	if frames == 0 {
		return;
	}
	let rate = if rate.is_finite() {
		rate.max(1.0)
	} else {
		DEFAULT_SAMPLE_RATE
	};
	let threshold = sanitize_param(
		params.threshold_db,
		COMP_THRESHOLD_DEFAULT_DB,
		COMP_THRESHOLD_MIN_DB,
		COMP_THRESHOLD_MAX_DB,
	);
	let ratio = sanitize_param(
		params.ratio,
		COMP_RATIO_DEFAULT,
		COMP_RATIO_MIN,
		COMP_RATIO_MAX,
	);
	let attack_ms = sanitize_param(
		params.attack_ms,
		COMP_ATTACK_DEFAULT_MS,
		COMP_ATTACK_MIN_MS,
		COMP_ATTACK_MAX_MS,
	);
	let release_ms = sanitize_param(
		params.release_ms,
		COMP_RELEASE_DEFAULT_MS,
		COMP_RELEASE_MIN_MS,
		COMP_RELEASE_MAX_MS,
	);
	let makeup_db = sanitize_param(
		params.makeup_db,
		COMP_MAKEUP_DEFAULT_DB,
		COMP_MAKEUP_MIN_DB,
		COMP_MAKEUP_MAX_DB,
	);
	let makeup = 10f64.powf(makeup_db / 20.0) as f32;
	let attack = (-1.0f64 / (rate * attack_ms / 1_000.0)).exp() as f32;
	let release = (-1.0f64 / (rate * release_ms / 1_000.0)).exp() as f32;
	let mut envelope = 1.0f32;
	for frame in 0..frames {
		let mut peak = 0.0f32;
		for channel in 0..channels {
			let idx = frame * channels + channel;
			let s = sanitize_sample(buf[idx]);
			buf[idx] = s;
			peak = peak.max(s.abs());
		}
		let peak_db = 20.0 * (peak.max(1e-9) as f64).log10();
		let target_db = if peak_db > threshold {
			threshold + (peak_db - threshold) / ratio
		} else {
			peak_db
		};
		let target = 10f32.powf(((target_db - peak_db) / 20.0) as f32);
		let coeff = if target < envelope { attack } else { release };
		envelope = coeff * envelope + (1.0 - coeff) * target;
		let gain = envelope * makeup;
		for channel in 0..channels {
			buf[frame * channels + channel] *= gain;
		}
	}
}

/// Brick-wall peak limiter with instantaneous attack and exponential release.
///
/// `buf` holds `frames * channels` interleaved F32 samples and is modified in
/// place; `rate` is the sample rate in Hz (clamped to at least 1). The
/// detector is linked across channels and a final clamp guarantees the output
/// never exceeds `ceiling_db` even after `f32` rounding.
pub fn process_limiter_interleaved(
	buf: &mut [f32],
	frames: usize,
	channels: usize,
	rate: f64,
	params: LimiterParams,
) {
	if channels == 0 || frames == 0 {
		return;
	}
	let frames = frames.min(buf.len() / channels);
	if frames == 0 {
		return;
	}
	let rate = if rate.is_finite() {
		rate.max(1.0)
	} else {
		DEFAULT_SAMPLE_RATE
	};
	let ceiling_db = sanitize_param(
		params.ceiling_db,
		LIMITER_CEILING_DEFAULT_DB,
		LIMITER_CEILING_MIN_DB,
		LIMITER_CEILING_MAX_DB,
	);
	let release_ms = sanitize_param(
		params.release_ms,
		LIMITER_RELEASE_DEFAULT_MS,
		LIMITER_RELEASE_MIN_MS,
		LIMITER_RELEASE_MAX_MS,
	);
	let ceiling = 10f64.powf(ceiling_db / 20.0) as f32;
	let release = (-1.0f64 / (rate * release_ms / 1_000.0)).exp() as f32;
	let mut envelope = 1.0f32;
	for frame in 0..frames {
		let mut peak = 0.0f32;
		for channel in 0..channels {
			let idx = frame * channels + channel;
			let s = sanitize_sample(buf[idx]);
			buf[idx] = s;
			peak = peak.max(s.abs());
		}
		let required = if peak > ceiling { ceiling / peak } else { 1.0 };
		if required < envelope {
			// Instant attack: reduce the gain on this sample.
			envelope = required;
		} else {
			envelope = release * envelope + (1.0 - release) * 1.0;
		}
		for channel in 0..channels {
			let index = frame * channels + channel;
			buf[index] = (buf[index] * envelope).clamp(-ceiling, ceiling);
		}
	}
}

/// Sample-peak noise gate with attack/release smoothing and a hold time.
///
/// The detector is linked across channels (the frame peak). A frame at or
/// above `threshold_db` opens the gate and resets the hold counter; frames
/// below threshold stay open until the hold expires, then the gain releases
/// toward silence. The gate starts open so the first transient is not
/// swallowed.
pub fn process_gate_interleaved(
	buf: &mut [f32],
	frames: usize,
	channels: usize,
	rate: f64,
	params: GateParams,
) {
	if channels == 0 || frames == 0 {
		return;
	}
	let frames = frames.min(buf.len() / channels);
	if frames == 0 {
		return;
	}
	let rate = if rate.is_finite() {
		rate.max(1.0)
	} else {
		DEFAULT_SAMPLE_RATE
	};
	let threshold_db = sanitize_param(
		params.threshold_db,
		GATE_THRESHOLD_DEFAULT_DB,
		GATE_THRESHOLD_MIN_DB,
		GATE_THRESHOLD_MAX_DB,
	);
	let attack_ms = sanitize_param(
		params.attack_ms,
		GATE_ATTACK_DEFAULT_MS,
		GATE_ATTACK_MIN_MS,
		GATE_ATTACK_MAX_MS,
	);
	let release_ms = sanitize_param(
		params.release_ms,
		GATE_RELEASE_DEFAULT_MS,
		GATE_RELEASE_MIN_MS,
		GATE_RELEASE_MAX_MS,
	);
	let hold_ms = sanitize_param(
		params.hold_ms,
		GATE_HOLD_DEFAULT_MS,
		GATE_HOLD_MIN_MS,
		GATE_HOLD_MAX_MS,
	);
	let threshold = 10f64.powf(threshold_db / 20.0) as f32;
	let attack = (-1.0f64 / (rate * attack_ms / 1_000.0)).exp() as f32;
	let release = (-1.0f64 / (rate * release_ms / 1_000.0)).exp() as f32;
	let hold_frames = (rate * hold_ms / 1_000.0).round() as usize;
	let mut hold = 0usize;
	let mut gain = 1.0f32;
	for frame in 0..frames {
		let mut peak = 0.0f32;
		for channel in 0..channels {
			let idx = frame * channels + channel;
			let s = sanitize_sample(buf[idx]);
			buf[idx] = s;
			peak = peak.max(s.abs());
		}
		let target = if peak >= threshold {
			hold = hold_frames;
			1.0
		} else if hold > 0 {
			hold -= 1;
			1.0
		} else {
			0.0
		};
		let coeff = if target > gain { attack } else { release };
		gain = coeff * gain + (1.0 - coeff) * target;
		for channel in 0..channels {
			buf[frame * channels + channel] *= gain;
		}
	}
}

/// Sidechain ducker: when `sidechain` is at or above `threshold_db`, `buf` is
/// attenuated by `amount_db` with exponential attack/release smoothing.
///
/// Both `buf` and `sidechain` hold interleaved F32 frames of `channels`
/// samples; missing tail samples in `sidechain` read as silence (`0.0`).
pub fn process_ducking_interleaved(
	buf: &mut [f32],
	frames: usize,
	channels: usize,
	rate: f64,
	params: DuckingParams,
	sidechain: &[f32],
) {
	if channels == 0 || frames == 0 {
		return;
	}
	let frames = frames.min(buf.len() / channels);
	if frames == 0 {
		return;
	}
	let rate = if rate.is_finite() {
		rate.max(1.0)
	} else {
		DEFAULT_SAMPLE_RATE
	};
	let threshold_db = sanitize_param(
		params.threshold_db,
		DUCKING_THRESHOLD_DEFAULT_DB,
		DUCKING_THRESHOLD_MIN_DB,
		DUCKING_THRESHOLD_MAX_DB,
	);
	let amount_db = sanitize_param(
		params.amount_db,
		DUCKING_AMOUNT_DEFAULT_DB,
		DUCKING_AMOUNT_MIN_DB,
		DUCKING_AMOUNT_MAX_DB,
	);
	let attack_ms = sanitize_param(
		params.attack_ms,
		DUCKING_ATTACK_DEFAULT_MS,
		DUCKING_ATTACK_MIN_MS,
		DUCKING_ATTACK_MAX_MS,
	);
	let release_ms = sanitize_param(
		params.release_ms,
		DUCKING_RELEASE_DEFAULT_MS,
		DUCKING_RELEASE_MIN_MS,
		DUCKING_RELEASE_MAX_MS,
	);
	let threshold = 10f64.powf(threshold_db / 20.0) as f32;
	let amount = 10f64.powf(amount_db / 20.0) as f32;
	let attack = (-1.0f64 / (rate * attack_ms / 1_000.0)).exp() as f32;
	let release = (-1.0f64 / (rate * release_ms / 1_000.0)).exp() as f32;
	let mut envelope = 1.0f32;
	for frame in 0..frames {
		let mut detector = 0.0f32;
		for channel in 0..channels {
			if let Some(&value) = sidechain.get(frame * channels + channel) {
				detector = detector.max(sanitize_sample(value).abs());
			}
		}
		let target = if detector >= threshold { amount } else { 1.0 };
		let coeff = if target < envelope { attack } else { release };
		envelope = coeff * envelope + (1.0 - coeff) * target;
		for channel in 0..channels {
			let idx = frame * channels + channel;
			buf[idx] = sanitize_sample(buf[idx]) * envelope;
		}
	}
}

/// Create a [`NodeCore`] configured as an audio effect with a non-keyframable
/// `samples_in` effect input.
pub(crate) fn init_audio_effect_core() -> NodeCore {
	let mut core = NodeCore::new();
	add_samples_input(&mut core, SAMPLES_INPUT);
	core.flags |= crate::node::flags::AUDIO_EFFECT;
	core.effect_input = SAMPLES_INPUT.to_string();
	core
}

/// Add a non-keyframable `ValueType::Samples` input to `core`.
pub(crate) fn add_samples_input(core: &mut NodeCore, id: &str) {
	let mut samples = input::Input::new(id, ValueType::Samples, NodeValue::None);
	samples.flags |= input::flags::NOT_KEYFRAMABLE;
	core.add_input(samples);
}

/// Add a float parameter input with its default and `min`/`max`/`view`
/// properties.
pub(crate) fn add_float_input(core: &mut NodeCore, id: &str, default: f64, min: f64, max: f64) {
	let mut param = input::Input::new(id, ValueType::Float, NodeValue::Float(default));
	param.properties = vec![
		("min".to_string(), NodeValue::Float(min)),
		("max".to_string(), NodeValue::Float(max)),
		("view".to_string(), NodeValue::Text("normal".into())),
	];
	core.add_input(param);
}

/// Resolve a float parameter from `inputs` (if supplied) or `core` at `time`,
/// falling back to `default` when non-finite.
pub(crate) fn read_param(
	core: &NodeCore,
	inputs: &NodeValueRow,
	id: &str,
	time: quercus_core::Rational,
	default: f64,
) -> f64 {
	let value = match inputs.get(id) {
		Some(v) => v.to_double(),
		None => core.value_at_time(id, -1, time).to_double(),
	};
	if value.is_finite() {
		value
	} else {
		default
	}
}

/// Infer the sample rate from a frame count and [`quercus_core::TimeRange`],
/// falling back to [`DEFAULT_SAMPLE_RATE`] when the range has no positive
/// duration.
pub(crate) fn infer_sample_rate(sample_count: usize, range: quercus_core::TimeRange) -> f64 {
	let duration = range.length().to_f64();
	if sample_count > 0 && duration.is_finite() && duration > 0.0 {
		let rate = sample_count as f64 / duration;
		if rate.is_finite() {
			return rate.max(1.0);
		}
	}
	DEFAULT_SAMPLE_RATE
}

/// Copy `frames * channels` samples from `buf` into an interleaved `Vec<f32>`.
pub(crate) fn buffer_to_interleaved(
	buf: &SampleBuffer,
	frames: usize,
	channels: usize,
) -> Vec<f32> {
	let Some(total) = frames.checked_mul(channels) else {
		return Vec::new();
	};
	let mut out = vec![0.0f32; total];
	for frame in 0..frames {
		for channel in 0..channels {
			out[frame * channels + channel] = buf.sample_value(channel, frame) as f32;
		}
	}
	out
}

/// Copy an interleaved `f32` buffer back into `dst`.
pub(crate) fn write_interleaved_to_buffer(
	src: &[f32],
	frames: usize,
	channels: usize,
	dst: &mut SampleBuffer,
) {
	if channels == 0 || frames == 0 {
		return;
	}
	let frames = frames.min(src.len() / channels);
	for frame in 0..frames {
		for channel in 0..channels {
			dst.set_sample_value(channel, frame, src[frame * channels + channel] as f64);
		}
	}
}

/// Convert a sidechain [`SampleBuffer`] into an interleaved slice matching
/// `frames * channels`, preserving the linked peak when the sidechain has more
/// channels than the target buffer.
pub(crate) fn sidechain_to_interleaved(
	sc: &SampleBuffer,
	frames: usize,
	channels: usize,
) -> Vec<f32> {
	if channels == 0 || frames == 0 || frames.checked_mul(channels).is_none() {
		return Vec::new();
	}
	let mut out = buffer_to_interleaved(sc, frames, channels);
	if sc.channels > channels {
		for frame in 0..frames {
			let mut peak = sanitize_sample(out[frame * channels]).abs();
			for c in channels..sc.channels {
				peak = peak.max(sanitize_sample(sc.sample_value(c, frame) as f32).abs());
			}
			out[frame * channels] = peak;
		}
	}
	out
}

/// Run an interleaved DSP kernel in place on a [`SampleBuffer`].
pub(crate) fn run_on_sample_buffer(
	buf: &mut SampleBuffer,
	rate: f64,
	kernel: impl FnOnce(&mut [f32], usize, usize, f64),
) {
	if !buf.is_allocated()
		|| buf.format == quercus_core::SampleFormat::Invalid
		|| buf.channels == 0
		|| buf.sample_count == 0
	{
		return;
	}
	let frames = buf.sample_count;
	let channels = buf.channels;
	if frames.checked_mul(channels).is_none() {
		return;
	}
	let mut interleaved = buffer_to_interleaved(buf, frames, channels);
	kernel(&mut interleaved, frames, channels, rate);
	write_interleaved_to_buffer(&interleaved, frames, channels, buf);
}

/// Run an interleaved DSP kernel from `input` into `output` over `range`.
pub(crate) fn process_samples_with(
	input: &SampleBuffer,
	output: &mut SampleBuffer,
	range: quercus_core::TimeRange,
	kernel: impl FnOnce(&mut [f32], usize, usize, f64),
) {
	if !output.is_allocated()
		|| output.format == quercus_core::SampleFormat::Invalid
		|| output.channels == 0
		|| output.sample_count == 0
	{
		return;
	}
	let frames = output.sample_count;
	let channels = output.channels;
	if frames.checked_mul(channels).is_none() {
		return;
	}
	let rate = infer_sample_rate(frames, range);
	let mut interleaved = buffer_to_interleaved(input, frames, channels);
	kernel(&mut interleaved, frames, channels, rate);
	write_interleaved_to_buffer(&interleaved, frames, channels, output);
}

#[cfg(test)]
pub(crate) fn test_planar(channels: usize, count: usize, values: &[f64]) -> SampleBuffer {
	let mut buf = SampleBuffer {
		format: quercus_core::SampleFormat::F32Planar,
		channels,
		sample_count: count,
		data: vec![0u8; channels * count * 4],
	};
	for c in 0..channels {
		for i in 0..count {
			buf.set_sample_value(c, i, values[c * count + i]);
		}
	}
	buf
}

#[cfg(test)]
mod tests {
	use super::*;
	use quercus_core::{Rational, SampleFormat, TimeRange};

	#[test]
	fn kernels_handle_zero_dims_short_buffers_and_invalid_rates() {
		for rate in [0.0, -48_000.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
			let mut empty = Vec::<f32>::new();
			process_eq_interleaved(
				&mut empty,
				0,
				0,
				rate,
				EqParams {
					low_gain_db: 6.0,
					..Default::default()
				},
			);
			process_compressor_interleaved(&mut empty, 4, 0, rate, CompressorParams::default());
			process_limiter_interleaved(&mut empty, 0, 2, rate, LimiterParams::default());
			process_gate_interleaved(&mut empty, 4, 2, rate, GateParams::default());
			process_ducking_interleaved(&mut empty, 4, 2, rate, DuckingParams::default(), &[]);

			// Buffer shorter than frames * channels must not panic and must stay finite.
			let mut short = vec![0.5f32; 3];
			process_eq_interleaved(
				&mut short,
				10,
				2,
				rate,
				EqParams {
					low_gain_db: 6.0,
					..Default::default()
				},
			);
			process_compressor_interleaved(&mut short, 10, 2, rate, CompressorParams::default());
			process_limiter_interleaved(&mut short, 10, 2, rate, LimiterParams::default());
			process_gate_interleaved(&mut short, 10, 2, rate, GateParams::default());
			process_ducking_interleaved(&mut short, 10, 2, rate, DuckingParams::default(), &[0.5]);
			assert!(
				short.iter().all(|s| s.is_finite()),
				"rate={rate}: {short:?}"
			);
		}
	}

	#[test]
	fn kernels_do_not_poison_state_on_non_finite_samples() {
		let seed = [
			f32::NAN,
			f32::INFINITY,
			f32::NEG_INFINITY,
			0.5,
			0.5,
			0.5,
			0.5,
			0.5,
		];

		let mut eq_buf = seed.to_vec();
		process_eq_interleaved(
			&mut eq_buf,
			seed.len(),
			1,
			48_000.0,
			EqParams {
				low_gain_db: 6.0,
				..Default::default()
			},
		);
		assert!(eq_buf.iter().all(|s| s.is_finite()), "eq={eq_buf:?}");
		assert!(eq_buf[7] > 0.0);

		let mut comp_buf = seed.to_vec();
		process_compressor_interleaved(
			&mut comp_buf,
			seed.len(),
			1,
			48_000.0,
			CompressorParams::default(),
		);
		assert!(comp_buf.iter().all(|s| s.is_finite()), "comp={comp_buf:?}");
		assert!(comp_buf[7] > 0.0);

		let ceiling_db = -6.0;
		let ceiling = 10f64.powf(ceiling_db / 20.0) as f32;
		let mut lim_buf = seed.to_vec();
		process_limiter_interleaved(
			&mut lim_buf,
			seed.len(),
			1,
			48_000.0,
			LimiterParams {
				ceiling_db,
				..Default::default()
			},
		);
		assert!(
			lim_buf
				.iter()
				.all(|s| s.is_finite() && s.abs() <= ceiling + 1e-6),
			"lim={lim_buf:?}"
		);

		let mut gate_buf = seed.to_vec();
		process_gate_interleaved(
			&mut gate_buf,
			seed.len(),
			1,
			48_000.0,
			GateParams::default(),
		);
		assert!(gate_buf.iter().all(|s| s.is_finite()), "gate={gate_buf:?}");
		assert!(gate_buf[7] > 0.0);

		let mut duck_buf = seed.to_vec();
		let sc = [
			f32::NAN,
			f32::INFINITY,
			f32::NEG_INFINITY,
			0.5,
			0.5,
			0.5,
			0.5,
			0.5,
		];
		process_ducking_interleaved(
			&mut duck_buf,
			seed.len(),
			1,
			48_000.0,
			DuckingParams::default(),
			&sc,
		);
		assert!(duck_buf.iter().all(|s| s.is_finite()), "duck={duck_buf:?}");
		assert!(duck_buf[7] > 0.0);
	}

	#[test]
	fn helpers_guard_invalid_ranges_and_malformed_buffers() {
		assert_eq!(
			infer_sample_rate(
				480,
				TimeRange::new(Rational::new(0, 1), Rational::new(0, 1))
			),
			DEFAULT_SAMPLE_RATE
		);
		assert_eq!(
			infer_sample_rate(0, TimeRange::new(Rational::new(0, 1), Rational::new(1, 1))),
			DEFAULT_SAMPLE_RATE
		);
		assert_eq!(
			infer_sample_rate(
				480,
				TimeRange::new(Rational::new(0, 0), Rational::new(1, 1))
			),
			DEFAULT_SAMPLE_RATE
		);

		let mut malformed = SampleBuffer {
			format: SampleFormat::F32Planar,
			channels: usize::MAX,
			sample_count: 2,
			data: vec![0u8; 8],
		};
		let mut called = false;
		run_on_sample_buffer(&mut malformed, 48_000.0, |_, _, _, _| {
			called = true;
		});
		assert!(!called);

		let mut invalid_fmt = SampleBuffer {
			format: SampleFormat::Invalid,
			channels: 1,
			sample_count: 4,
			data: vec![0u8; 16],
		};
		run_on_sample_buffer(&mut invalid_fmt, 48_000.0, |_, _, _, _| {
			called = true;
		});
		assert!(!called);

		let sc = test_planar(2, 2, &[f64::NAN, 0.0, f64::NAN, 0.5]);
		let interleaved = sidechain_to_interleaved(&sc, 2, 1);
		assert_eq!(interleaved, vec![0.0, 0.5]);
	}
}
