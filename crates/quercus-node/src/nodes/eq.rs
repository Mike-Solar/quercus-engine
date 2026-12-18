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

//! Three-band EQ audio effect (`org.olivevideoeditor.Olive.eq`).

use crate::block::{
	AUDIO_EFFECT_EQ_TYPE_ID, AUDIO_EQ_HIGH_GAIN_INPUT, AUDIO_EQ_LOW_GAIN_INPUT,
	AUDIO_EQ_MID_GAIN_INPUT,
};
use crate::factory::NodeMeta;
use crate::node::{Category, NodeBehavior, NodeCore};
use crate::value::{NodeValue, NodeValueRow, NodeValueTable, SampleBuffer, ValueType};

use super::audio_dsp::{self, EqParams, DEFAULT_SAMPLE_RATE, EQ_GAIN_MAX_DB, EQ_GAIN_MIN_DB};

/// Samples input id. Type: samples; flags: not-keyframable; effect input.
pub const SAMPLES_INPUT: &str = audio_dsp::SAMPLES_INPUT;

/// Low-band gain input id (`low_gain_db`). Type: float; default `0.0`;
/// range `[-24.0, 24.0]` dB.
pub const LOW_GAIN_INPUT: &str = AUDIO_EQ_LOW_GAIN_INPUT;

/// Mid-band gain input id (`mid_gain_db`). Type: float; default `0.0`;
/// range `[-24.0, 24.0]` dB.
pub const MID_GAIN_INPUT: &str = AUDIO_EQ_MID_GAIN_INPUT;

/// High-band gain input id (`high_gain_db`). Type: float; default `0.0`;
/// range `[-24.0, 24.0]` dB.
pub const HIGH_GAIN_INPUT: &str = AUDIO_EQ_HIGH_GAIN_INPUT;

/// Three-band audio equalizer node.
pub struct EqNode;

impl EqNode {
	fn read_params(
		core: &NodeCore,
		inputs: &NodeValueRow,
		time: quercus_core::Rational,
	) -> EqParams {
		EqParams {
			low_gain_db: audio_dsp::read_param(core, inputs, LOW_GAIN_INPUT, time, 0.0),
			mid_gain_db: audio_dsp::read_param(core, inputs, MID_GAIN_INPUT, time, 0.0),
			high_gain_db: audio_dsp::read_param(core, inputs, HIGH_GAIN_INPUT, time, 0.0),
		}
	}
}

impl NodeBehavior for EqNode {
	fn name(&self) -> &str {
		"EQ"
	}

	fn type_id(&self) -> &str {
		AUDIO_EFFECT_EQ_TYPE_ID
	}

	fn categories(&self) -> &[Category] {
		&[Category::Filter]
	}

	fn description(&self) -> &str {
		"Three-band audio equalizer with low, mid, and high dB gain controls."
	}

	fn input_name<'a>(&self, id: &'a str) -> &'a str {
		match id {
			SAMPLES_INPUT => "Samples",
			LOW_GAIN_INPUT => "Low Gain (dB)",
			MID_GAIN_INPUT => "Mid Gain (dB)",
			HIGH_GAIN_INPUT => "High Gain (dB)",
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

		let all_static = core.is_input_static(inputs, LOW_GAIN_INPUT, -1)
			&& core.is_input_static(inputs, MID_GAIN_INPUT, -1)
			&& core.is_input_static(inputs, HIGH_GAIN_INPUT, -1);
		if all_static {
			let params = Self::read_params(core, inputs, time);
			// shortcut: SampleBuffer carries no sample rate, so value() uses 48 kHz; upgrade when SampleBuffer stores AudioParams.
			audio_dsp::run_on_sample_buffer(
				&mut buffer,
				DEFAULT_SAMPLE_RATE,
				|buf, frames, ch, r| {
					audio_dsp::process_eq_interleaved(buf, frames, ch, r, params);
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
			audio_dsp::process_eq_interleaved(buf, frames, ch, rate, params);
		});
	}

	fn duplicate(&self, _core: &NodeCore) -> Option<Box<dyn NodeBehavior>> {
		Some(Box::new(EqNode))
	}
}

/// Construct an [`EqNode`] with `samples_in` and low/mid/high dB gain inputs.
pub fn create() -> (NodeCore, Box<dyn NodeBehavior>) {
	let mut core = audio_dsp::init_audio_effect_core();
	audio_dsp::add_float_input(
		&mut core,
		LOW_GAIN_INPUT,
		0.0,
		EQ_GAIN_MIN_DB,
		EQ_GAIN_MAX_DB,
	);
	audio_dsp::add_float_input(
		&mut core,
		MID_GAIN_INPUT,
		0.0,
		EQ_GAIN_MIN_DB,
		EQ_GAIN_MAX_DB,
	);
	audio_dsp::add_float_input(
		&mut core,
		HIGH_GAIN_INPUT,
		0.0,
		EQ_GAIN_MIN_DB,
		EQ_GAIN_MAX_DB,
	);
	(core, Box::new(EqNode))
}

/// Append the EQ node type to the built-in factory table.
pub fn register(meta: &mut Vec<NodeMeta>) {
	meta.push(NodeMeta {
		type_id: AUDIO_EFFECT_EQ_TYPE_ID,
		name: "EQ",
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
		let n = EqNode;
		assert_eq!(n.input_name(SAMPLES_INPUT), "Samples");
		assert_eq!(n.input_name(LOW_GAIN_INPUT), "Low Gain (dB)");
		assert_eq!(n.input_name(MID_GAIN_INPUT), "Mid Gain (dB)");
		assert_eq!(n.input_name(HIGH_GAIN_INPUT), "High Gain (dB)");
		assert_eq!(n.input_name("other"), "other");
	}

	#[test]
	fn create_wires_inputs_and_flags() {
		let (core, behavior) = create();
		assert_eq!(behavior.name(), "EQ");
		assert_eq!(behavior.type_id(), AUDIO_EFFECT_EQ_TYPE_ID);
		assert_eq!(behavior.categories(), &[Category::Filter]);
		assert!(!behavior.description().is_empty());
		assert_eq!(core.effect_input, SAMPLES_INPUT);
		assert_ne!(core.flags & crate::node::flags::AUDIO_EFFECT, 0);
		assert_eq!(
			core.get_input(SAMPLES_INPUT).unwrap().flags & crate::input::flags::NOT_KEYFRAMABLE,
			crate::input::flags::NOT_KEYFRAMABLE
		);
		for id in [LOW_GAIN_INPUT, MID_GAIN_INPUT, HIGH_GAIN_INPUT] {
			let inp = core.get_input(id).unwrap();
			assert_eq!(inp.default, NodeValue::Float(0.0));
			assert!(inp
				.properties
				.contains(&("min".to_string(), NodeValue::Float(-24.0))));
			assert!(inp
				.properties
				.contains(&("max".to_string(), NodeValue::Float(24.0))));
		}
	}

	#[test]
	fn value_unallocated_pushes_nothing() {
		let (core, behavior) = create();
		let mut table = NodeValueTable::default();
		behavior.value(&core, &NodeValueRow::new(), Rational::new(0, 1), &mut table);
		assert!(table.is_empty());
	}

	#[test]
	fn value_static_neutral_and_low_boost() {
		let (mut core, behavior) = create();
		let buf = test_planar(1, 2400, &vec![0.25; 2400]);
		let inputs =
			NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(buf.clone()))]);

		// Neutral 0 dB passes through unchanged.
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert_eq!(out.sample_value(0, 2399), 0.25);

		// +12 dB low boost raises DC/low-frequency level without mutating input.
		core.set_standard_value(LOW_GAIN_INPUT, -1, NodeValue::Float(12.0));
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert!(out.sample_value(0, 2399) > 0.75);
		assert_eq!(buf.sample_value(0, 2399), 0.25);
	}

	#[test]
	fn value_dynamic_param_pushes_through() {
		let (mut core, behavior) = create();
		core.keyframe_track_mut(LOW_GAIN_INPUT, -1)
			.set_key(crate::keyframe::Keyframe {
				time: Rational::new(0, 1),
				value: NodeValue::Float(12.0),
				interpolation: crate::keyframe::Interpolation::Linear,
				bezier_in: (0.0, 0.0),
				bezier_out: (0.0, 0.0),
			});
		let buf = test_planar(1, 16, &[0.5; 16]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(buf))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert_eq!(out.sample_value(0, 15), 0.5);
	}

	#[test]
	fn process_samples_stereo_silence_and_nan_clamping() {
		let (core, behavior) = create();
		let frames = 4800;
		let range = TimeRange::new(Rational::new(0, 1), Rational::new(1, 10));

		// Stereo DC with extreme boost clamps to +24 dB (~15.85x) and NaN falls back to 0 dB.
		let mut values = vec![0.1; frames * 2];
		for i in 0..frames {
			values[frames + i] = -0.1;
		}
		let input = test_planar(2, frames, &values);
		let inputs = NodeValueRow::from([
			(SAMPLES_INPUT.to_string(), NodeValue::Samples(input)),
			(LOW_GAIN_INPUT.to_string(), NodeValue::Float(100.0)),
			(MID_GAIN_INPUT.to_string(), NodeValue::Float(f64::NAN)),
			(HIGH_GAIN_INPUT.to_string(), NodeValue::Float(f64::INFINITY)),
		]);
		let mut out = test_planar(2, frames, &vec![0.0; frames * 2]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		let l = out.sample_value(0, frames - 1);
		let r = out.sample_value(1, frames - 1);
		assert!(
			l.is_finite() && l > 1.0 && l < 1.7,
			"clamped +24 dB left={l}"
		);
		assert!(
			(r + l).abs() < 1e-4,
			"stereo channels symmetric: l={l}, r={r}"
		);

		// Silence stays silent.
		let silence = test_planar(1, 128, &[0.0; 128]);
		let inputs = NodeValueRow::from([
			(SAMPLES_INPUT.to_string(), NodeValue::Samples(silence)),
			(LOW_GAIN_INPUT.to_string(), NodeValue::Float(12.0)),
		]);
		let mut out = test_planar(1, 128, &[1.0; 128]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		assert_eq!(out.sample_value(0, 127), 0.0);
	}

	#[test]
	fn duplicate_clones() {
		let (core, behavior) = create();
		let dup = behavior.duplicate(&core).unwrap();
		assert_eq!(dup.name(), "EQ");
		assert_eq!(dup.type_id(), AUDIO_EFFECT_EQ_TYPE_ID);
	}
}
