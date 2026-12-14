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

//! Sidechain ducking audio effect (`org.olivevideoeditor.Olive.ducking`).

use crate::block::{
	AUDIO_DUCKING_AMOUNT_INPUT, AUDIO_DUCKING_ATTACK_INPUT, AUDIO_DUCKING_RELEASE_INPUT,
	AUDIO_DUCKING_THRESHOLD_INPUT, AUDIO_EFFECT_DUCKING_TYPE_ID,
};
use crate::factory::NodeMeta;
use crate::node::{Category, NodeBehavior, NodeCore};
use crate::value::{NodeValue, NodeValueRow, NodeValueTable, SampleBuffer, ValueType};

use super::audio_dsp::{
	self, DuckingParams, DEFAULT_SAMPLE_RATE, DUCKING_AMOUNT_DEFAULT_DB, DUCKING_AMOUNT_MAX_DB,
	DUCKING_AMOUNT_MIN_DB, DUCKING_ATTACK_DEFAULT_MS, DUCKING_ATTACK_MAX_MS, DUCKING_ATTACK_MIN_MS,
	DUCKING_RELEASE_DEFAULT_MS, DUCKING_RELEASE_MAX_MS, DUCKING_RELEASE_MIN_MS,
	DUCKING_THRESHOLD_DEFAULT_DB, DUCKING_THRESHOLD_MAX_DB, DUCKING_THRESHOLD_MIN_DB,
};

/// Samples input id. Type: samples; flags: not-keyframable; effect input.
pub const SAMPLES_INPUT: &str = audio_dsp::SAMPLES_INPUT;

/// Optional sidechain detector input id (`sidechain_in`). Type: samples;
/// flags: not-keyframable. When absent or unallocated, ducking bypasses
/// unchanged (matching the mixer's master-bus behavior).
pub const SIDECHAIN_INPUT: &str = "sidechain_in";

/// Threshold input id (`threshold_db`). Default `-30.0`, range `[-100.0, 0.0]` dBFS.
pub const THRESHOLD_INPUT: &str = AUDIO_DUCKING_THRESHOLD_INPUT;

/// Ducking reduction input id (`amount_db`). Default `-12.0`, range `[-60.0, 0.0]` dB.
pub const AMOUNT_INPUT: &str = AUDIO_DUCKING_AMOUNT_INPUT;

/// Attack input id (`attack_ms`). Default `50.0`, range `[0.1, 5000.0]` ms.
pub const ATTACK_INPUT: &str = AUDIO_DUCKING_ATTACK_INPUT;

/// Release input id (`release_ms`). Default `300.0`, range `[1.0, 10000.0]` ms.
pub const RELEASE_INPUT: &str = AUDIO_DUCKING_RELEASE_INPUT;

/// Sidechain ducking node.
pub struct DuckingNode;

impl DuckingNode {
	fn read_params(
		core: &NodeCore,
		inputs: &NodeValueRow,
		time: quercus_core::Rational,
	) -> DuckingParams {
		DuckingParams {
			threshold_db: audio_dsp::read_param(
				core,
				inputs,
				THRESHOLD_INPUT,
				time,
				DUCKING_THRESHOLD_DEFAULT_DB,
			),
			amount_db: audio_dsp::read_param(
				core,
				inputs,
				AMOUNT_INPUT,
				time,
				DUCKING_AMOUNT_DEFAULT_DB,
			),
			attack_ms: audio_dsp::read_param(
				core,
				inputs,
				ATTACK_INPUT,
				time,
				DUCKING_ATTACK_DEFAULT_MS,
			),
			release_ms: audio_dsp::read_param(
				core,
				inputs,
				RELEASE_INPUT,
				time,
				DUCKING_RELEASE_DEFAULT_MS,
			),
		}
	}
}

impl NodeBehavior for DuckingNode {
	fn name(&self) -> &str {
		"Ducking"
	}

	fn type_id(&self) -> &str {
		AUDIO_EFFECT_DUCKING_TYPE_ID
	}

	fn categories(&self) -> &[Category] {
		&[Category::Filter]
	}

	fn description(&self) -> &str {
		"Sidechain ducker that attenuates audio when the sidechain detector exceeds a threshold."
	}

	fn input_name<'a>(&self, id: &'a str) -> &'a str {
		match id {
			SAMPLES_INPUT => "Samples",
			SIDECHAIN_INPUT => "Sidechain",
			THRESHOLD_INPUT => "Threshold (dB)",
			AMOUNT_INPUT => "Amount (dB)",
			ATTACK_INPUT => "Attack (ms)",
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

		let all_static = core.is_input_static(inputs, THRESHOLD_INPUT, -1)
			&& core.is_input_static(inputs, AMOUNT_INPUT, -1)
			&& core.is_input_static(inputs, ATTACK_INPUT, -1)
			&& core.is_input_static(inputs, RELEASE_INPUT, -1);
		if all_static {
			if let Some(NodeValue::Samples(sc)) = inputs.get(SIDECHAIN_INPUT) {
				if sc.is_allocated() {
					let params = Self::read_params(core, inputs, time);
					// shortcut: SampleBuffer carries no sample rate, so value() uses 48 kHz; upgrade when SampleBuffer stores AudioParams.
					audio_dsp::run_on_sample_buffer(
						&mut buffer,
						DEFAULT_SAMPLE_RATE,
						|buf, frames, ch, r| {
							let sidechain = audio_dsp::sidechain_to_interleaved(sc, frames, ch);
							audio_dsp::process_ducking_interleaved(
								buf, frames, ch, r, params, &sidechain,
							);
						},
					);
				}
			}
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
		let sc = match inputs.get(SIDECHAIN_INPUT) {
			Some(NodeValue::Samples(b)) if b.is_allocated() => Some(b),
			_ => None,
		};
		audio_dsp::process_samples_with(input, output, range, |buf, frames, ch, rate| {
			if let Some(sc) = sc {
				let sidechain = audio_dsp::sidechain_to_interleaved(sc, frames, ch);
				audio_dsp::process_ducking_interleaved(buf, frames, ch, rate, params, &sidechain);
			}
		});
	}

	fn duplicate(&self, _core: &NodeCore) -> Option<Box<dyn NodeBehavior>> {
		Some(Box::new(DuckingNode))
	}
}

/// Construct a [`DuckingNode`] with `samples_in`, `sidechain_in`, and ducking
/// threshold/amount/attack/release inputs.
pub fn create() -> (NodeCore, Box<dyn NodeBehavior>) {
	let mut core = audio_dsp::init_audio_effect_core();
	audio_dsp::add_samples_input(&mut core, SIDECHAIN_INPUT);
	audio_dsp::add_float_input(
		&mut core,
		THRESHOLD_INPUT,
		DUCKING_THRESHOLD_DEFAULT_DB,
		DUCKING_THRESHOLD_MIN_DB,
		DUCKING_THRESHOLD_MAX_DB,
	);
	audio_dsp::add_float_input(
		&mut core,
		AMOUNT_INPUT,
		DUCKING_AMOUNT_DEFAULT_DB,
		DUCKING_AMOUNT_MIN_DB,
		DUCKING_AMOUNT_MAX_DB,
	);
	audio_dsp::add_float_input(
		&mut core,
		ATTACK_INPUT,
		DUCKING_ATTACK_DEFAULT_MS,
		DUCKING_ATTACK_MIN_MS,
		DUCKING_ATTACK_MAX_MS,
	);
	audio_dsp::add_float_input(
		&mut core,
		RELEASE_INPUT,
		DUCKING_RELEASE_DEFAULT_MS,
		DUCKING_RELEASE_MIN_MS,
		DUCKING_RELEASE_MAX_MS,
	);
	(core, Box::new(DuckingNode))
}

/// Append the Ducking node type to the built-in factory table.
pub fn register(meta: &mut Vec<NodeMeta>) {
	meta.push(NodeMeta {
		type_id: AUDIO_EFFECT_DUCKING_TYPE_ID,
		name: "Ducking",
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
		let n = DuckingNode;
		assert_eq!(n.input_name(SAMPLES_INPUT), "Samples");
		assert_eq!(n.input_name(SIDECHAIN_INPUT), "Sidechain");
		assert_eq!(n.input_name(THRESHOLD_INPUT), "Threshold (dB)");
		assert_eq!(n.input_name(AMOUNT_INPUT), "Amount (dB)");
		assert_eq!(n.input_name(ATTACK_INPUT), "Attack (ms)");
		assert_eq!(n.input_name(RELEASE_INPUT), "Release (ms)");
		assert_eq!(n.input_name("other"), "other");
	}

	#[test]
	fn create_wires_inputs_and_flags() {
		let (core, behavior) = create();
		assert_eq!(behavior.name(), "Ducking");
		assert_eq!(behavior.type_id(), AUDIO_EFFECT_DUCKING_TYPE_ID);
		assert_eq!(behavior.categories(), &[Category::Filter]);
		assert!(!behavior.description().is_empty());
		assert_eq!(core.effect_input, SAMPLES_INPUT);
		assert_ne!(core.flags & crate::node::flags::AUDIO_EFFECT, 0);
		assert_eq!(
			core.get_input(SIDECHAIN_INPUT).unwrap().flags & crate::input::flags::NOT_KEYFRAMABLE,
			crate::input::flags::NOT_KEYFRAMABLE
		);
		assert_eq!(
			core.get_input(THRESHOLD_INPUT).unwrap().default,
			NodeValue::Float(-30.0)
		);
		assert_eq!(
			core.get_input(AMOUNT_INPUT).unwrap().default,
			NodeValue::Float(-12.0)
		);
		assert_eq!(
			core.get_input(ATTACK_INPUT).unwrap().default,
			NodeValue::Float(50.0)
		);
		assert_eq!(
			core.get_input(RELEASE_INPUT).unwrap().default,
			NodeValue::Float(300.0)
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
	fn value_without_sidechain_bypasses_and_with_sidechain_ducks() {
		let (mut core, behavior) = create();
		core.set_standard_value(ATTACK_INPUT, -1, NodeValue::Float(1.0));
		core.set_standard_value(RELEASE_INPUT, -1, NodeValue::Float(20.0));

		let frames = 24_000;
		let music = test_planar(1, frames, &vec![0.5; frames]);

		// Missing sidechain bypasses untouched (matching master-bus behavior in eval/audio.rs).
		let inputs =
			NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(music.clone()))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert_eq!(out.sample_value(0, frames / 4), 0.5);

		// Dialogue in the first half ducks the music, then music recovers in the second half.
		let mut sc_vals = vec![0.0; frames];
		for v in &mut sc_vals[..frames / 2] {
			*v = 0.5;
		}
		let sc = test_planar(1, frames, &sc_vals);
		let inputs = NodeValueRow::from([
			(SAMPLES_INPUT.to_string(), NodeValue::Samples(music.clone())),
			(SIDECHAIN_INPUT.to_string(), NodeValue::Samples(sc)),
		]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert!(out.sample_value(0, frames / 4) < 0.2);
		assert!(out.sample_value(0, frames - 1) > 0.45);
		assert_eq!(music.sample_value(0, frames / 4), 0.5);
	}

	#[test]
	fn value_dynamic_param_pushes_through() {
		let (mut core, behavior) = create();
		core.keyframe_track_mut(AMOUNT_INPUT, -1)
			.set_key(crate::keyframe::Keyframe {
				time: Rational::new(0, 1),
				value: NodeValue::Float(-24.0),
				interpolation: crate::keyframe::Interpolation::Linear,
				bezier_in: (0.0, 0.0),
				bezier_out: (0.0, 0.0),
			});
		let music = test_planar(1, 256, &[0.5; 256]);
		let sc = test_planar(1, 256, &[0.5; 256]);
		let inputs = NodeValueRow::from([
			(SAMPLES_INPUT.to_string(), NodeValue::Samples(music)),
			(SIDECHAIN_INPUT.to_string(), NodeValue::Samples(sc)),
		]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert_eq!(out.sample_value(0, 255), 0.5);
	}

	#[test]
	fn process_samples_sidechain_channel_mismatch_and_nan_params() {
		let (core, behavior) = create();
		let frames = 4800;
		let range = TimeRange::new(Rational::new(0, 1), Rational::new(1, 10));

		// Mono music ducked by a stereo sidechain whose activity is only on channel 1.
		let music = test_planar(1, frames, &vec![0.5; frames]);
		let mut sc_vals = vec![0.0; frames * 2];
		for i in 0..frames {
			sc_vals[frames + i] = 0.5;
		}
		let sc = test_planar(2, frames, &sc_vals);
		let inputs = NodeValueRow::from([
			(SAMPLES_INPUT.to_string(), NodeValue::Samples(music)),
			(SIDECHAIN_INPUT.to_string(), NodeValue::Samples(sc)),
			(THRESHOLD_INPUT.to_string(), NodeValue::Float(-30.0)),
			(AMOUNT_INPUT.to_string(), NodeValue::Float(-12.0)),
			(ATTACK_INPUT.to_string(), NodeValue::Float(1.0)),
			(RELEASE_INPUT.to_string(), NodeValue::Float(f64::NAN)),
		]);
		let mut out = test_planar(1, frames, &vec![0.0; frames]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		assert!(out.sample_value(0, frames - 1) < 0.2);

		// Without sidechain, process_samples copies input untouched.
		let music = test_planar(2, 64, &[0.5; 128]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(music))]);
		let mut out = test_planar(2, 64, &[0.0; 128]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		assert_eq!(out.sample_value(0, 63), 0.5);
		assert_eq!(out.sample_value(1, 63), 0.5);
	}

	#[test]
	fn duplicate_clones() {
		let (core, behavior) = create();
		let dup = behavior.duplicate(&core).unwrap();
		assert_eq!(dup.name(), "Ducking");
		assert_eq!(dup.type_id(), AUDIO_EFFECT_DUCKING_TYPE_ID);
	}
}
