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

//! Brick-wall peak limiter audio effect (`org.olivevideoeditor.Olive.limiter`).

use crate::block::{
	AUDIO_EFFECT_LIMITER_TYPE_ID, AUDIO_LIMITER_CEILING_INPUT, AUDIO_LIMITER_RELEASE_INPUT,
};
use crate::factory::NodeMeta;
use crate::node::{Category, NodeBehavior, NodeCore};
use crate::value::{NodeValue, NodeValueRow, NodeValueTable, SampleBuffer, ValueType};

use super::audio_dsp::{
	self, LimiterParams, DEFAULT_SAMPLE_RATE, LIMITER_CEILING_DEFAULT_DB, LIMITER_CEILING_MAX_DB,
	LIMITER_CEILING_MIN_DB, LIMITER_RELEASE_DEFAULT_MS, LIMITER_RELEASE_MAX_MS,
	LIMITER_RELEASE_MIN_MS,
};

/// Samples input id. Type: samples; flags: not-keyframable; effect input.
pub const SAMPLES_INPUT: &str = audio_dsp::SAMPLES_INPUT;

/// Ceiling input id (`ceiling_db`). Default `-1.0`, range `[-60.0, 0.0]` dBFS.
pub const CEILING_INPUT: &str = AUDIO_LIMITER_CEILING_INPUT;

/// Release input id (`release_ms`). Default `50.0`, range `[1.0, 5000.0]` ms.
pub const RELEASE_INPUT: &str = AUDIO_LIMITER_RELEASE_INPUT;

/// Brick-wall peak limiter node.
pub struct LimiterNode;

impl LimiterNode {
	fn read_params(
		core: &NodeCore,
		inputs: &NodeValueRow,
		time: quercus_core::Rational,
	) -> LimiterParams {
		LimiterParams {
			ceiling_db: audio_dsp::read_param(
				core,
				inputs,
				CEILING_INPUT,
				time,
				LIMITER_CEILING_DEFAULT_DB,
			),
			release_ms: audio_dsp::read_param(
				core,
				inputs,
				RELEASE_INPUT,
				time,
				LIMITER_RELEASE_DEFAULT_MS,
			),
		}
	}
}

impl NodeBehavior for LimiterNode {
	fn name(&self) -> &str {
		"Limiter"
	}

	fn type_id(&self) -> &str {
		AUDIO_EFFECT_LIMITER_TYPE_ID
	}

	fn categories(&self) -> &[Category] {
		&[Category::Filter]
	}

	fn description(&self) -> &str {
		"Brick-wall peak limiter that keeps audio samples at or below a ceiling."
	}

	fn input_name<'a>(&self, id: &'a str) -> &'a str {
		match id {
			SAMPLES_INPUT => "Samples",
			CEILING_INPUT => "Ceiling (dB)",
			RELEASE_INPUT => "Release (ms)",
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

		let all_static = core.is_input_static(inputs, CEILING_INPUT, -1)
			&& core.is_input_static(inputs, RELEASE_INPUT, -1);
		if all_static {
			let params = Self::read_params(core, inputs, time);
			// shortcut: SampleBuffer carries no sample rate, so value() uses 48 kHz; upgrade when SampleBuffer stores AudioParams.
			audio_dsp::run_on_sample_buffer(
				&mut buffer,
				DEFAULT_SAMPLE_RATE,
				|buf, frames, ch, r| {
					audio_dsp::process_limiter_interleaved(buf, frames, ch, r, params);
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
			audio_dsp::process_limiter_interleaved(buf, frames, ch, rate, params);
		});
	}

	fn duplicate(&self, _core: &NodeCore) -> Option<Box<dyn NodeBehavior>> {
		Some(Box::new(LimiterNode))
	}
}

/// Construct a [`LimiterNode`] with `samples_in`, `ceiling_db`, and `release_ms`.
pub fn create() -> (NodeCore, Box<dyn NodeBehavior>) {
	let mut core = audio_dsp::init_audio_effect_core();
	audio_dsp::add_float_input(
		&mut core,
		CEILING_INPUT,
		LIMITER_CEILING_DEFAULT_DB,
		LIMITER_CEILING_MIN_DB,
		LIMITER_CEILING_MAX_DB,
	);
	audio_dsp::add_float_input(
		&mut core,
		RELEASE_INPUT,
		LIMITER_RELEASE_DEFAULT_MS,
		LIMITER_RELEASE_MIN_MS,
		LIMITER_RELEASE_MAX_MS,
	);
	(core, Box::new(LimiterNode))
}

/// Append the Limiter node type to the built-in factory table.
pub fn register(meta: &mut Vec<NodeMeta>) {
	meta.push(NodeMeta {
		type_id: AUDIO_EFFECT_LIMITER_TYPE_ID,
		name: "Limiter",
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
		let n = LimiterNode;
		assert_eq!(n.input_name(SAMPLES_INPUT), "Samples");
		assert_eq!(n.input_name(CEILING_INPUT), "Ceiling (dB)");
		assert_eq!(n.input_name(RELEASE_INPUT), "Release (ms)");
		assert_eq!(n.input_name("other"), "other");
	}

	#[test]
	fn create_wires_inputs_and_flags() {
		let (core, behavior) = create();
		assert_eq!(behavior.name(), "Limiter");
		assert_eq!(behavior.type_id(), AUDIO_EFFECT_LIMITER_TYPE_ID);
		assert_eq!(behavior.categories(), &[Category::Filter]);
		assert!(!behavior.description().is_empty());
		assert_eq!(core.effect_input, SAMPLES_INPUT);
		assert_ne!(core.flags & crate::node::flags::AUDIO_EFFECT, 0);
		assert_eq!(
			core.get_input(CEILING_INPUT).unwrap().default,
			NodeValue::Float(-1.0)
		);
		assert_eq!(
			core.get_input(RELEASE_INPUT).unwrap().default,
			NodeValue::Float(50.0)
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
	fn value_static_caps_peak_and_leaves_quiet_untouched() {
		let (core, behavior) = create();
		let ceiling = 10f64.powf(-1.0 / 20.0);

		let loud = test_planar(1, 256, &[1.5; 256]);
		let inputs =
			NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(loud.clone()))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		for i in 0..256 {
			assert!(out.sample_value(0, i).abs() <= ceiling + 1e-5);
		}
		assert_eq!(loud.sample_value(0, 0), 1.5);

		let quiet = test_planar(1, 64, &[0.25; 64]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(quiet))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert!((out.sample_value(0, 63) - 0.25).abs() < 1e-6);
	}

	#[test]
	fn value_dynamic_param_pushes_through() {
		let (mut core, behavior) = create();
		core.keyframe_track_mut(CEILING_INPUT, -1)
			.set_key(crate::keyframe::Keyframe {
				time: Rational::new(0, 1),
				value: NodeValue::Float(-6.0),
				interpolation: crate::keyframe::Interpolation::Linear,
				bezier_in: (0.0, 0.0),
				bezier_out: (0.0, 0.0),
			});
		let buf = test_planar(1, 16, &[1.5; 16]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(buf))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert_eq!(out.sample_value(0, 0), 1.5);
	}

	#[test]
	fn process_samples_stereo_nan_and_silence() {
		let (core, behavior) = create();
		let frames = 1024;
		let range = TimeRange::new(Rational::new(0, 1), Rational::new(frames as i64, 48_000));

		// Positive extreme ceiling clamps to 0 dBFS (1.0); NaN release falls back to default 50 ms.
		let mut values = vec![0.0; frames * 2];
		for i in 0..frames {
			values[i] = 2.0;
			values[frames + i] = -0.5;
		}
		let input = test_planar(2, frames, &values);
		let inputs = NodeValueRow::from([
			(SAMPLES_INPUT.to_string(), NodeValue::Samples(input)),
			(CEILING_INPUT.to_string(), NodeValue::Float(12.0)),
			(RELEASE_INPUT.to_string(), NodeValue::Float(f64::NAN)),
		]);
		let mut out = test_planar(2, frames, &vec![0.0; frames * 2]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		assert!((out.sample_value(0, 0) - 1.0).abs() < 1e-5);
		assert!((out.sample_value(1, 0) - (-0.25)).abs() < 1e-5);

		// Silence stays silent.
		let silence = test_planar(1, 64, &[0.0; 64]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(silence))]);
		let mut out = test_planar(1, 64, &[1.0; 64]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		assert_eq!(out.sample_value(0, 63), 0.0);
	}

	#[test]
	fn duplicate_clones() {
		let (core, behavior) = create();
		let dup = behavior.duplicate(&core).unwrap();
		assert_eq!(dup.name(), "Limiter");
		assert_eq!(dup.type_id(), AUDIO_EFFECT_LIMITER_TYPE_ID);
	}
}
