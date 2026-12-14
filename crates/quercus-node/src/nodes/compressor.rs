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

//! Feed-forward dynamics compressor audio effect
//! (`org.olivevideoeditor.Olive.compressor`).

use crate::block::{
	AUDIO_COMP_ATTACK_INPUT, AUDIO_COMP_MAKEUP_INPUT, AUDIO_COMP_RATIO_INPUT,
	AUDIO_COMP_RELEASE_INPUT, AUDIO_COMP_THRESHOLD_INPUT, AUDIO_EFFECT_COMPRESSOR_TYPE_ID,
};
use crate::factory::NodeMeta;
use crate::node::{Category, NodeBehavior, NodeCore};
use crate::value::{NodeValue, NodeValueRow, NodeValueTable, SampleBuffer, ValueType};

use super::audio_dsp::{
	self, CompressorParams, COMP_ATTACK_DEFAULT_MS, COMP_ATTACK_MAX_MS, COMP_ATTACK_MIN_MS,
	COMP_MAKEUP_DEFAULT_DB, COMP_MAKEUP_MAX_DB, COMP_MAKEUP_MIN_DB, COMP_RATIO_DEFAULT,
	COMP_RATIO_MAX, COMP_RATIO_MIN, COMP_RELEASE_DEFAULT_MS, COMP_RELEASE_MAX_MS,
	COMP_RELEASE_MIN_MS, COMP_THRESHOLD_DEFAULT_DB, COMP_THRESHOLD_MAX_DB, COMP_THRESHOLD_MIN_DB,
	DEFAULT_SAMPLE_RATE,
};

/// Samples input id. Type: samples; flags: not-keyframable; effect input.
pub const SAMPLES_INPUT: &str = audio_dsp::SAMPLES_INPUT;

/// Threshold input id (`threshold_db`). Default `-24.0`, range `[-80.0, 0.0]` dBFS.
pub const THRESHOLD_INPUT: &str = AUDIO_COMP_THRESHOLD_INPUT;

/// Ratio input id (`ratio`). Default `4.0`, range `[1.0, 40.0]`.
pub const RATIO_INPUT: &str = AUDIO_COMP_RATIO_INPUT;

/// Attack input id (`attack_ms`). Default `10.0`, range `[0.1, 1000.0]` ms.
pub const ATTACK_INPUT: &str = AUDIO_COMP_ATTACK_INPUT;

/// Release input id (`release_ms`). Default `100.0`, range `[1.0, 5000.0]` ms.
pub const RELEASE_INPUT: &str = AUDIO_COMP_RELEASE_INPUT;

/// Makeup gain input id (`makeup_db`). Default `0.0`, range `[-24.0, 24.0]` dB.
pub const MAKEUP_INPUT: &str = AUDIO_COMP_MAKEUP_INPUT;

/// Feed-forward dynamics compressor node.
pub struct CompressorNode;

impl CompressorNode {
	fn read_params(
		core: &NodeCore,
		inputs: &NodeValueRow,
		time: quercus_core::Rational,
	) -> CompressorParams {
		CompressorParams {
			threshold_db: audio_dsp::read_param(
				core,
				inputs,
				THRESHOLD_INPUT,
				time,
				COMP_THRESHOLD_DEFAULT_DB,
			),
			ratio: audio_dsp::read_param(core, inputs, RATIO_INPUT, time, COMP_RATIO_DEFAULT),
			attack_ms: audio_dsp::read_param(
				core,
				inputs,
				ATTACK_INPUT,
				time,
				COMP_ATTACK_DEFAULT_MS,
			),
			release_ms: audio_dsp::read_param(
				core,
				inputs,
				RELEASE_INPUT,
				time,
				COMP_RELEASE_DEFAULT_MS,
			),
			makeup_db: audio_dsp::read_param(
				core,
				inputs,
				MAKEUP_INPUT,
				time,
				COMP_MAKEUP_DEFAULT_DB,
			),
		}
	}
}

impl NodeBehavior for CompressorNode {
	fn name(&self) -> &str {
		"Compressor"
	}

	fn type_id(&self) -> &str {
		AUDIO_EFFECT_COMPRESSOR_TYPE_ID
	}

	fn categories(&self) -> &[Category] {
		&[Category::Filter]
	}

	fn description(&self) -> &str {
		"Feed-forward dynamics compressor with threshold, ratio, attack, release, and makeup gain."
	}

	fn input_name<'a>(&self, id: &'a str) -> &'a str {
		match id {
			SAMPLES_INPUT => "Samples",
			THRESHOLD_INPUT => "Threshold (dB)",
			RATIO_INPUT => "Ratio",
			ATTACK_INPUT => "Attack (ms)",
			RELEASE_INPUT => "Release (ms)",
			MAKEUP_INPUT => "Makeup Gain (dB)",
			_ => id,
		}
	}

	fn value(
		&self,
		core: &NodeCore,
		inputs: &NodeValueRow,
		time: quercus_core::Rational,
		table: &mut NodeValueTable,
	) {
		let mut buffer = match inputs.get(SAMPLES_INPUT) {
			Some(NodeValue::Samples(b)) if b.is_allocated() => b.clone(),
			_ => return,
		};

		let all_static = core.is_input_static(inputs, THRESHOLD_INPUT, -1)
			&& core.is_input_static(inputs, RATIO_INPUT, -1)
			&& core.is_input_static(inputs, ATTACK_INPUT, -1)
			&& core.is_input_static(inputs, RELEASE_INPUT, -1)
			&& core.is_input_static(inputs, MAKEUP_INPUT, -1);
		if all_static {
			let params = Self::read_params(core, inputs, time);
			// shortcut: SampleBuffer carries no sample rate, so value() uses 48 kHz; upgrade when SampleBuffer stores AudioParams.
			audio_dsp::run_on_sample_buffer(
				&mut buffer,
				DEFAULT_SAMPLE_RATE,
				|buf, frames, ch, r| {
					audio_dsp::process_compressor_interleaved(buf, frames, ch, r, params);
				},
			);
		}
		table.push(ValueType::Samples, NodeValue::Samples(buffer), None);
	}

	fn process_samples(
		&self,
		core: &NodeCore,
		inputs: &NodeValueRow,
		range: quercus_core::TimeRange,
		output: &mut SampleBuffer,
	) {
		let input = match inputs.get(SAMPLES_INPUT) {
			Some(NodeValue::Samples(b)) => b,
			_ => return,
		};
		let params = Self::read_params(core, inputs, range.in_());
		audio_dsp::process_samples_with(input, output, range, |buf, frames, ch, rate| {
			audio_dsp::process_compressor_interleaved(buf, frames, ch, rate, params);
		});
	}

	fn duplicate(&self, _core: &NodeCore) -> Option<Box<dyn NodeBehavior>> {
		Some(Box::new(CompressorNode))
	}
}

/// Construct a [`CompressorNode`] with `samples_in` and dynamics parameters.
pub fn create() -> (NodeCore, Box<dyn NodeBehavior>) {
	let mut core = audio_dsp::init_audio_effect_core();
	audio_dsp::add_float_input(
		&mut core,
		THRESHOLD_INPUT,
		COMP_THRESHOLD_DEFAULT_DB,
		COMP_THRESHOLD_MIN_DB,
		COMP_THRESHOLD_MAX_DB,
	);
	audio_dsp::add_float_input(
		&mut core,
		RATIO_INPUT,
		COMP_RATIO_DEFAULT,
		COMP_RATIO_MIN,
		COMP_RATIO_MAX,
	);
	audio_dsp::add_float_input(
		&mut core,
		ATTACK_INPUT,
		COMP_ATTACK_DEFAULT_MS,
		COMP_ATTACK_MIN_MS,
		COMP_ATTACK_MAX_MS,
	);
	audio_dsp::add_float_input(
		&mut core,
		RELEASE_INPUT,
		COMP_RELEASE_DEFAULT_MS,
		COMP_RELEASE_MIN_MS,
		COMP_RELEASE_MAX_MS,
	);
	audio_dsp::add_float_input(
		&mut core,
		MAKEUP_INPUT,
		COMP_MAKEUP_DEFAULT_DB,
		COMP_MAKEUP_MIN_DB,
		COMP_MAKEUP_MAX_DB,
	);
	(core, Box::new(CompressorNode))
}

/// Append the Compressor node type to the built-in factory table.
pub fn register(meta: &mut Vec<NodeMeta>) {
	meta.push(NodeMeta {
		type_id: AUDIO_EFFECT_COMPRESSOR_TYPE_ID,
		name: "Compressor",
		categories: &[Category::Filter],
		create,
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::nodes::audio_dsp::test_planar;
	use quercus_core::{Rational, TimeRange};

	#[test]
	fn input_names() {
		let n = CompressorNode;
		assert_eq!(n.input_name(SAMPLES_INPUT), "Samples");
		assert_eq!(n.input_name(THRESHOLD_INPUT), "Threshold (dB)");
		assert_eq!(n.input_name(RATIO_INPUT), "Ratio");
		assert_eq!(n.input_name(ATTACK_INPUT), "Attack (ms)");
		assert_eq!(n.input_name(RELEASE_INPUT), "Release (ms)");
		assert_eq!(n.input_name(MAKEUP_INPUT), "Makeup Gain (dB)");
		assert_eq!(n.input_name("other"), "other");
	}

	#[test]
	fn create_wires_inputs_and_flags() {
		let (core, behavior) = create();
		assert_eq!(behavior.name(), "Compressor");
		assert_eq!(behavior.type_id(), AUDIO_EFFECT_COMPRESSOR_TYPE_ID);
		assert_eq!(behavior.categories(), &[Category::Filter]);
		assert!(!behavior.description().is_empty());
		assert_eq!(core.effect_input, SAMPLES_INPUT);
		assert_ne!(core.flags & crate::node::flags::AUDIO_EFFECT, 0);
		assert_eq!(
			core.get_input(THRESHOLD_INPUT).unwrap().default,
			NodeValue::Float(-24.0)
		);
		assert_eq!(
			core.get_input(RATIO_INPUT).unwrap().default,
			NodeValue::Float(4.0)
		);
		assert_eq!(
			core.get_input(ATTACK_INPUT).unwrap().default,
			NodeValue::Float(10.0)
		);
		assert_eq!(
			core.get_input(RELEASE_INPUT).unwrap().default,
			NodeValue::Float(100.0)
		);
		assert_eq!(
			core.get_input(MAKEUP_INPUT).unwrap().default,
			NodeValue::Float(0.0)
		);
	}

	#[test]
	fn value_unallocated_pushes_nothing() {
		let (core, behavior) = create();
		let mut table = NodeValueTable::default();
		behavior.value(&core, &NodeValueRow::new(), Rational::new(0, 1), &mut table);
		assert!(table.is_empty());
	}

	#[test]
	fn value_static_compresses_loud_and_passes_neutral_ratio() {
		let (mut core, behavior) = create();
		let buf = test_planar(1, 4800, &vec![1.0; 4800]);
		let inputs =
			NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(buf.clone()))]);

		// Default -24 dB / 4:1 reduces 0 dBFS signal.
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert!(out.sample_value(0, 4799) < 0.3);
		assert_eq!(buf.sample_value(0, 4799), 1.0);

		// 1:1 ratio with 0 dB makeup is unity passthrough.
		core.set_standard_value(RATIO_INPUT, -1, NodeValue::Float(1.0));
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert!((out.sample_value(0, 4799) - 1.0).abs() < 1e-6);
	}

	#[test]
	fn value_dynamic_param_pushes_through() {
		let (mut core, behavior) = create();
		core.keyframe_track_mut(THRESHOLD_INPUT, -1)
			.set_key(crate::keyframe::Keyframe {
				time: Rational::new(0, 1),
				value: NodeValue::Float(-20.0),
				interpolation: crate::keyframe::Interpolation::Linear,
				bezier_in: (0.0, 0.0),
				bezier_out: (0.0, 0.0),
			});
		let buf = test_planar(1, 32, &[1.0; 32]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(buf))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert_eq!(out.sample_value(0, 31), 1.0);
	}

	#[test]
	fn process_samples_stereo_linked_silence_and_nan_params() {
		let (core, behavior) = create();
		let frames = 4800;
		let range = TimeRange::new(Rational::new(0, 1), Rational::new(1, 10));

		// Stereo linked detector: loud left channel compresses quiet right channel by the same gain.
		let mut values = vec![0.0; frames * 2];
		for i in 0..frames {
			values[i] = 1.0;
			values[frames + i] = 0.2;
		}
		let input = test_planar(2, frames, &values);
		let inputs = NodeValueRow::from([
			(SAMPLES_INPUT.to_string(), NodeValue::Samples(input)),
			(THRESHOLD_INPUT.to_string(), NodeValue::Float(-20.0)),
			(RATIO_INPUT.to_string(), NodeValue::Float(4.0)),
			(ATTACK_INPUT.to_string(), NodeValue::Float(0.1)),
			(RELEASE_INPUT.to_string(), NodeValue::Float(f64::NAN)),
			(
				MAKEUP_INPUT.to_string(),
				NodeValue::Float(f64::NEG_INFINITY),
			),
		]);
		let mut out = test_planar(2, frames, &vec![0.0; frames * 2]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		let l = out.sample_value(0, frames - 1);
		let r = out.sample_value(1, frames - 1);
		assert!(l.is_finite() && l < 0.25, "compressed left={l}");
		assert!(
			(r / l - 0.2).abs() < 1e-4,
			"linked gain ratio preserved: l={l}, r={r}"
		);

		// Silence stays silent.
		let silence = test_planar(1, 128, &[0.0; 128]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(silence))]);
		let mut out = test_planar(1, 128, &[1.0; 128]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		assert_eq!(out.sample_value(0, 127), 0.0);
	}

	#[test]
	fn duplicate_clones() {
		let (core, behavior) = create();
		let dup = behavior.duplicate(&core).unwrap();
		assert_eq!(dup.name(), "Compressor");
		assert_eq!(dup.type_id(), AUDIO_EFFECT_COMPRESSOR_TYPE_ID);
	}
}
