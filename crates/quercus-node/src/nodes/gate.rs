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

//! Sample-peak noise gate audio effect (`org.olivevideoeditor.Olive.gate`).

use crate::block::{
	AUDIO_EFFECT_GATE_TYPE_ID, AUDIO_GATE_ATTACK_INPUT, AUDIO_GATE_HOLD_INPUT,
	AUDIO_GATE_RELEASE_INPUT, AUDIO_GATE_THRESHOLD_INPUT,
};
use crate::factory::NodeMeta;
use crate::node::{Category, NodeBehavior, NodeCore};
use crate::value::{NodeValue, NodeValueRow, NodeValueTable, SampleBuffer, ValueType};

use super::audio_dsp::{
	self, GateParams, DEFAULT_SAMPLE_RATE, GATE_ATTACK_DEFAULT_MS, GATE_ATTACK_MAX_MS,
	GATE_ATTACK_MIN_MS, GATE_HOLD_DEFAULT_MS, GATE_HOLD_MAX_MS, GATE_HOLD_MIN_MS,
	GATE_RELEASE_DEFAULT_MS, GATE_RELEASE_MAX_MS, GATE_RELEASE_MIN_MS, GATE_THRESHOLD_DEFAULT_DB,
	GATE_THRESHOLD_MAX_DB, GATE_THRESHOLD_MIN_DB,
};

/// Samples input id. Type: samples; flags: not-keyframable; effect input.
pub const SAMPLES_INPUT: &str = audio_dsp::SAMPLES_INPUT;

/// Threshold input id (`threshold_db`). Default `-40.0`, range `[-100.0, 0.0]` dBFS.
pub const THRESHOLD_INPUT: &str = AUDIO_GATE_THRESHOLD_INPUT;

/// Attack input id (`attack_ms`). Default `5.0`, range `[0.1, 1000.0]` ms.
pub const ATTACK_INPUT: &str = AUDIO_GATE_ATTACK_INPUT;

/// Release input id (`release_ms`). Default `100.0`, range `[1.0, 5000.0]` ms.
pub const RELEASE_INPUT: &str = AUDIO_GATE_RELEASE_INPUT;

/// Hold input id (`hold_ms`). Default `20.0`, range `[0.0, 5000.0]` ms.
pub const HOLD_INPUT: &str = AUDIO_GATE_HOLD_INPUT;

/// Sample-peak noise gate node.
pub struct GateNode;

impl GateNode {
	fn read_params(
		core: &NodeCore,
		inputs: &NodeValueRow,
		time: quercus_core::Rational,
	) -> GateParams {
		GateParams {
			threshold_db: audio_dsp::read_param(
				core,
				inputs,
				THRESHOLD_INPUT,
				time,
				GATE_THRESHOLD_DEFAULT_DB,
			),
			attack_ms: audio_dsp::read_param(
				core,
				inputs,
				ATTACK_INPUT,
				time,
				GATE_ATTACK_DEFAULT_MS,
			),
			release_ms: audio_dsp::read_param(
				core,
				inputs,
				RELEASE_INPUT,
				time,
				GATE_RELEASE_DEFAULT_MS,
			),
			hold_ms: audio_dsp::read_param(core, inputs, HOLD_INPUT, time, GATE_HOLD_DEFAULT_MS),
		}
	}
}

impl NodeBehavior for GateNode {
	fn name(&self) -> &str {
		"Gate"
	}

	fn type_id(&self) -> &str {
		AUDIO_EFFECT_GATE_TYPE_ID
	}

	fn categories(&self) -> &[Category] {
		&[Category::Filter]
	}

	fn description(&self) -> &str {
		"Noise gate that attenuates audio below a threshold with attack, hold, and release."
	}

	fn input_name<'a>(&self, id: &'a str) -> &'a str {
		match id {
			SAMPLES_INPUT => "Samples",
			THRESHOLD_INPUT => "Threshold (dB)",
			ATTACK_INPUT => "Attack (ms)",
			RELEASE_INPUT => "Release (ms)",
			HOLD_INPUT => "Hold (ms)",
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
			&& core.is_input_static(inputs, ATTACK_INPUT, -1)
			&& core.is_input_static(inputs, RELEASE_INPUT, -1)
			&& core.is_input_static(inputs, HOLD_INPUT, -1);
		if all_static {
			let params = Self::read_params(core, inputs, time);
			// shortcut: SampleBuffer carries no sample rate, so value() uses 48 kHz; upgrade when SampleBuffer stores AudioParams.
			audio_dsp::run_on_sample_buffer(
				&mut buffer,
				DEFAULT_SAMPLE_RATE,
				|buf, frames, ch, r| {
					audio_dsp::process_gate_interleaved(buf, frames, ch, r, params);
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
			audio_dsp::process_gate_interleaved(buf, frames, ch, rate, params);
		});
	}

	fn duplicate(&self, _core: &NodeCore) -> Option<Box<dyn NodeBehavior>> {
		Some(Box::new(GateNode))
	}
}

/// Construct a [`GateNode`] with `samples_in` and threshold/attack/release/hold.
pub fn create() -> (NodeCore, Box<dyn NodeBehavior>) {
	let mut core = audio_dsp::init_audio_effect_core();
	audio_dsp::add_float_input(
		&mut core,
		THRESHOLD_INPUT,
		GATE_THRESHOLD_DEFAULT_DB,
		GATE_THRESHOLD_MIN_DB,
		GATE_THRESHOLD_MAX_DB,
	);
	audio_dsp::add_float_input(
		&mut core,
		ATTACK_INPUT,
		GATE_ATTACK_DEFAULT_MS,
		GATE_ATTACK_MIN_MS,
		GATE_ATTACK_MAX_MS,
	);
	audio_dsp::add_float_input(
		&mut core,
		RELEASE_INPUT,
		GATE_RELEASE_DEFAULT_MS,
		GATE_RELEASE_MIN_MS,
		GATE_RELEASE_MAX_MS,
	);
	audio_dsp::add_float_input(
		&mut core,
		HOLD_INPUT,
		GATE_HOLD_DEFAULT_MS,
		GATE_HOLD_MIN_MS,
		GATE_HOLD_MAX_MS,
	);
	(core, Box::new(GateNode))
}

/// Append the Gate node type to the built-in factory table.
pub fn register(meta: &mut Vec<NodeMeta>) {
	meta.push(NodeMeta {
		type_id: AUDIO_EFFECT_GATE_TYPE_ID,
		name: "Gate",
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
		let n = GateNode;
		assert_eq!(n.input_name(SAMPLES_INPUT), "Samples");
		assert_eq!(n.input_name(THRESHOLD_INPUT), "Threshold (dB)");
		assert_eq!(n.input_name(ATTACK_INPUT), "Attack (ms)");
		assert_eq!(n.input_name(RELEASE_INPUT), "Release (ms)");
		assert_eq!(n.input_name(HOLD_INPUT), "Hold (ms)");
		assert_eq!(n.input_name("other"), "other");
	}

	#[test]
	fn create_wires_inputs_and_flags() {
		let (core, behavior) = create();
		assert_eq!(behavior.name(), "Gate");
		assert_eq!(behavior.type_id(), AUDIO_EFFECT_GATE_TYPE_ID);
		assert_eq!(behavior.categories(), &[Category::Filter]);
		assert!(!behavior.description().is_empty());
		assert_eq!(core.effect_input, SAMPLES_INPUT);
		assert_ne!(core.flags & crate::node::flags::AUDIO_EFFECT, 0);
		assert_eq!(
			core.get_input(THRESHOLD_INPUT).unwrap().default,
			NodeValue::Float(-40.0)
		);
		assert_eq!(
			core.get_input(ATTACK_INPUT).unwrap().default,
			NodeValue::Float(5.0)
		);
		assert_eq!(
			core.get_input(RELEASE_INPUT).unwrap().default,
			NodeValue::Float(100.0)
		);
		assert_eq!(
			core.get_input(HOLD_INPUT).unwrap().default,
			NodeValue::Float(20.0)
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
	fn value_static_suppresses_quiet_and_passes_loud() {
		let (mut core, behavior) = create();
		core.set_standard_value(RELEASE_INPUT, -1, NodeValue::Float(10.0));
		core.set_standard_value(HOLD_INPUT, -1, NodeValue::Float(0.0));

		let quiet = test_planar(1, 4800, &[0.001; 4800]);
		let inputs =
			NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(quiet.clone()))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert!(out.sample_value(0, 4799) < 1e-4);
		assert!((quiet.sample_value(0, 4799) - 0.001).abs() < 1e-6);

		let loud = test_planar(1, 4800, &[0.5; 4800]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(loud))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert!((out.sample_value(0, 4799) - 0.5).abs() < 1e-5);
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
		let buf = test_planar(1, 64, &[0.001; 64]);
		let inputs = NodeValueRow::from([(SAMPLES_INPUT.to_string(), NodeValue::Samples(buf))]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let out = match table.get(ValueType::Samples).unwrap() {
			NodeValue::Samples(s) => s,
			_ => panic!("samples"),
		};
		assert!((out.sample_value(0, 63) - 0.001).abs() < 1e-6);
	}

	#[test]
	fn process_samples_stereo_hold_and_nan_params() {
		let (core, behavior) = create();
		let frames = 4800;
		let range = TimeRange::new(Rational::new(0, 1), Rational::new(1, 10));

		// Stereo linked: loud left opens gate for quiet right too.
		let mut values = vec![0.0; frames * 2];
		for i in 0..frames {
			values[i] = 0.5;
			values[frames + i] = 0.001;
		}
		let input = test_planar(2, frames, &values);
		let inputs = NodeValueRow::from([
			(SAMPLES_INPUT.to_string(), NodeValue::Samples(input)),
			(THRESHOLD_INPUT.to_string(), NodeValue::Float(-40.0)),
			(ATTACK_INPUT.to_string(), NodeValue::Float(f64::NAN)),
			(RELEASE_INPUT.to_string(), NodeValue::Float(10.0)),
			(HOLD_INPUT.to_string(), NodeValue::Float(-10.0)),
		]);
		let mut out = test_planar(2, frames, &vec![0.0; frames * 2]);
		behavior.process_samples(&core, &inputs, range, &mut out);
		assert!((out.sample_value(1, frames - 1) - 0.001).abs() < 1e-6);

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
		assert_eq!(dup.name(), "Gate");
		assert_eq!(dup.type_id(), AUDIO_EFFECT_GATE_TYPE_ID);
	}
}
