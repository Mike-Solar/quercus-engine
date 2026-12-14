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

//! Value system and keyframe contract tests.

use std::sync::atomic::Ordering;

use quercus_core::Rational;
use quercus_node::handle::{self, CHandle, RefBox};
use quercus_node::keyframe::{
	ExtrapolationMode, Interpolation, Keyframe, KeyframeMathError, KeyframeTrack, TrackBehavior,
};
use quercus_node::value::{NodeValue, NodeValueTable, ValueType};

/// NodeValueTable: last-push-wins per type, tag preserved, `get` of an
/// absent type returns None (C++ NodeValueTable semantics).
#[test]
fn value_table_last_push_wins() {
	let mut t = NodeValueTable::default();
	assert!(t.is_empty());
	assert!(t.get(ValueType::Float).is_none());

	t.push(
		ValueType::Float,
		NodeValue::Float(1.0),
		Some("a".to_string()),
	);
	t.push(
		ValueType::Float,
		NodeValue::Float(2.0),
		Some("b".to_string()),
	);
	t.push(ValueType::Int, NodeValue::Int(7), None);

	assert_eq!(t.count(), 3);
	assert_eq!(t.get(ValueType::Float), Some(&NodeValue::Float(2.0)));
	assert_eq!(t.get(ValueType::Int), Some(&NodeValue::Int(7)));

	t.clear();
	assert!(t.is_empty());
	assert!(t.get(ValueType::Int).is_none());
}

/// Texture values release their handle reference on drop (refcount
/// discipline: no C++ Variant shared_ptr aliasing exists here).
#[test]
fn texture_value_drop_releases() {
	let h = handle::make_owned(7u32);
	// Add one reference for the texture payload (CHandle copies are
	// bitwise; addref is the caller's contract).
	unsafe { (h.addref.unwrap())(h.ctx) };
	let refs = |h: &CHandle| -> u32 {
		unsafe {
			(*(h.ctx as *const RefBox<u32>))
				.refs
				.load(Ordering::Relaxed)
		}
	};
	assert_eq!(refs(&h), 2);

	{
		let v = NodeValue::Texture(h);
		assert_eq!(refs(&h), 2, "no extra reference taken on clone");
		drop(v); // must release the payload's reference
		assert_eq!(refs(&h), 1);
	}

	// Dropping the payload twice would underflow the counter — the
	// single release above is the whole contract.
	unsafe { (h.release.unwrap())(h.ctx) }; // back to 0, box freed
}

/// NodeValue::clone addrefs texture handles (C++ shared_ptr-in-Variant
/// semantics): each clone owns one reference, so clone + double drop is
/// balanced. A bitwise clone would double-release the box.
#[test]
fn texture_value_clone_addrefs() {
	let h = handle::make_owned(7u32);
	let refs = |h: &CHandle| -> u32 {
		unsafe {
			(*(h.ctx as *const RefBox<u32>))
				.refs
				.load(Ordering::Relaxed)
		}
	};
	assert_eq!(refs(&h), 1);

	{
		let a = NodeValue::Texture(h);
		assert_eq!(refs(&h), 1, "construction takes the caller's reference");
		{
			let b = a.clone();
			assert_eq!(refs(&h), 2, "clone addrefs");
			drop(b);
			assert_eq!(refs(&h), 1);
		}
		// Dropping `a` must release the last reference and free the box
		// exactly once — a bitwise clone would have made refs hit zero
		// too early and double-released here (use-after-free).
		drop(a);
	}
}

/// KeyframeTrack: insert keeps order; replace at same time overwrites;
/// remove missing key returns false.
#[test]
fn keyframe_track_ordering() {
	let mut track = KeyframeTrack::default();
	assert!(track.keys().is_empty());

	track.set_key(key(10, 1.0));
	track.set_key(key(0, 0.0));
	track.set_key(key(5, 0.5));
	assert_eq!(
		times(&track),
		vec![
			Rational::new(0, 1),
			Rational::new(5, 1),
			Rational::new(10, 1)
		]
	);

	// Replace at an existing time overwrites in place (still sorted).
	track.set_key(key(5, 9.0));
	assert_eq!(track.keys().len(), 3);
	assert_eq!(
		track.value_at(Rational::new(5, 1)),
		Some(NodeValue::Float(9.0))
	);

	// Remove: existing key true, missing false.
	assert!(track.remove_key(Rational::new(10, 1)));
	assert!(!track.remove_key(Rational::new(10, 1)));
	assert_eq!(track.keys().len(), 2);
}

/// Interpolation parity: linear/bezier/hold values at sampled times
/// match the C++ lerp/bezier math within 1e-9 (control points and the
/// bisection solver included — `// CPP-PARITY: node.cpp:465`,
/// `// CPP-PARITY: core/src/util/bezier.cpp`).
#[test]
fn interpolation_matches_cpp() {
	let eps = 1e-9;

	// Linear between (0, 0) and (10, 1): t=5 -> 0.5 exactly
	// (lerp(a,b,t) = a*(1-t)+b*t).
	let mut track = KeyframeTrack::default();
	track.set_key(key(0, 0.0));
	track.set_key(key(10, 1.0));
	assert!(track.value_at(Rational::new(5, 1)).is_some());
	let v = track.value_at(Rational::new(5, 1)).unwrap();
	assert!((v.to_double() - 0.5).abs() < eps);
	assert!((track.value_at(Rational::new(3, 1)).unwrap().to_double() - 0.3).abs() < eps);

	// Hold: the first key's value holds until the next key.
	let mut hold = KeyframeTrack::default();
	hold.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(2.0),
		interpolation: Interpolation::Hold,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	hold.set_key(key(10, 9.0));
	assert_eq!(
		hold.value_at(Rational::new(7, 1)),
		Some(NodeValue::Float(2.0)),
		"hold keeps the before value"
	);

	// Cubic bezier with symmetric handles: at the curve's midpoint the
	// value equals the exact cubic evaluation (5.0 by symmetry).
	let mut cubic = KeyframeTrack::default();
	cubic.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (10.0 / 3.0, 1.0),
	});
	cubic.set_key(Keyframe {
		time: Rational::new(10, 1),
		value: NodeValue::Float(10.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (-10.0 / 3.0, -1.0),
		bezier_out: (0.0, 0.0),
	});
	let v = cubic.value_at(Rational::new(5, 1)).unwrap();
	assert!(
		(v.to_double() - 5.0).abs() < eps,
		"cubic midpoint: {}",
		v.to_double()
	);

	// Quadratic bezier with a linear x map: before=(0,0) bezier with
	// out=(2,2), after=(4,4) linear. x(t)=4t so x=2 -> t=0.5 and
	// y(0.5)=2.0 exactly.
	let mut quad = KeyframeTrack::default();
	quad.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (2.0, 2.0),
	});
	quad.set_key(key(4, 4.0));
	let v = quad.value_at(Rational::new(2, 1)).unwrap();
	assert!(
		(v.to_double() - 2.0).abs() < eps,
		"quadratic midpoint: {}",
		v.to_double()
	);

	// Rational type re-quantizes through Rational::from_double.
	let mut rt = KeyframeTrack::default();
	rt.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Rational(Rational::new(0, 1)),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	rt.set_key(Keyframe {
		time: Rational::new(10, 1),
		value: NodeValue::Rational(Rational::new(1, 1)),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	match rt.value_at(Rational::new(5, 1)) {
		Some(NodeValue::Rational(r)) => assert!((r.to_f64() - 0.5).abs() < eps),
		other => panic!("expected rational, got {:?}", other),
	}

	// Vec2 interpolates component-wise.
	let mut vec = KeyframeTrack::default();
	vec.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Vec2([0.0, 0.0]),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	vec.set_key(Keyframe {
		time: Rational::new(10, 1),
		value: NodeValue::Vec2([10.0, 20.0]),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	match vec.value_at(Rational::new(5, 1)) {
		Some(NodeValue::Vec2(v)) => {
			assert!((v[0] - 5.0).abs() < eps);
			assert!((v[1] - 10.0).abs() < eps);
		}
		other => panic!("expected vec2, got {:?}", other),
	}
}

/// Empty track value_at returns None; single-key track holds
/// constant before and after the key.
#[test]
fn keyframe_edge_cases() {
	let empty = KeyframeTrack::default();
	assert_eq!(empty.value_at(Rational::new(0, 1)), None);

	let mut one = KeyframeTrack::default();
	one.set_key(key(5, 3.0));
	assert_eq!(
		one.value_at(Rational::new(0, 1)),
		Some(NodeValue::Float(3.0))
	);
	assert_eq!(
		one.value_at(Rational::new(5, 1)),
		Some(NodeValue::Float(3.0))
	);
	assert_eq!(
		one.value_at(Rational::new(99, 1)),
		Some(NodeValue::Float(3.0))
	);

	// Exact key time returns the exact key value (before-holds branch).
	let mut two = KeyframeTrack::default();
	two.set_key(key(0, 1.0));
	two.set_key(key(10, 2.0));
	assert_eq!(
		two.value_at(Rational::new(0, 1)),
		Some(NodeValue::Float(1.0))
	);
	assert_eq!(
		two.value_at(Rational::new(10, 1)),
		Some(NodeValue::Float(2.0))
	);
}

#[test]
fn derivative_and_integral_empty_single_and_reverse() {
	let empty = KeyframeTrack::default();
	assert_eq!(empty.derivative_at(Rational::new(0, 1), 0), Ok(None));
	assert_eq!(
		empty.integral(Rational::new(-1, 1), Rational::new(1, 1), 0),
		Ok(None)
	);

	let mut single = KeyframeTrack::default();
	single.set_key(key(2, 3.0));
	for time in [-1, 2, 9] {
		assert_eq!(
			single.derivative_at(Rational::new(time, 1), 0),
			Ok(Some(0.0))
		);
	}
	assert_eq!(
		single.integral(Rational::new(-1, 1), Rational::new(1, 2), 0),
		Ok(Some(4.5))
	);
	assert_eq!(
		single.integral(Rational::new(1, 2), Rational::new(-1, 1), 0),
		Ok(Some(-4.5))
	);
	assert_eq!(
		single.integral(Rational::new(0, 1), Rational::new(0, 1), 0),
		Ok(Some(0.0))
	);
	assert_eq!(
		single.derivative_at(Rational::new(0, 1), 1),
		Err(KeyframeMathError::InvalidComponent)
	);
}

#[test]
fn derivative_and_integral_hold_linear_boundaries() {
	let mut track = KeyframeTrack::default();
	track.set_key(Keyframe {
		interpolation: Interpolation::Hold,
		..key(-1, 2.0)
	});
	track.set_key(key(1, 4.0));
	track.set_key(key(3, 8.0));

	assert_eq!(track.derivative_at(Rational::new(-2, 1), 0), Ok(Some(0.0)));
	assert_eq!(track.derivative_at(Rational::new(0, 1), 0), Ok(Some(0.0)));
	assert_eq!(track.derivative_at(Rational::new(1, 1), 0), Ok(Some(2.0)));
	assert_eq!(track.derivative_at(Rational::new(3, 1), 0), Ok(Some(2.0)));
	assert_eq!(track.derivative_at(Rational::new(4, 1), 0), Ok(Some(0.0)));

	let integral = track
		.integral(Rational::new(-2, 1), Rational::new(4, 1), 0)
		.unwrap()
		.unwrap();
	assert!((integral - 26.0).abs() < 1e-9);
	let reverse = track
		.integral(Rational::new(4, 1), Rational::new(-2, 1), 0)
		.unwrap()
		.unwrap();
	assert!((reverse + 26.0).abs() < 1e-9);
}

#[test]
fn derivative_and_integral_bezier_analytic_smoothstep() {
	let mut track = KeyframeTrack::default();
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (1.0 / 3.0, 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (-1.0 / 3.0, 0.0),
		bezier_out: (0.0, 0.0),
	});

	let derivative = track
		.derivative_at(Rational::new(1, 2), 0)
		.unwrap()
		.unwrap();
	assert!((derivative - 1.5).abs() < 1e-6);
	let half_integral = track
		.integral(Rational::new(0, 1), Rational::new(1, 2), 0)
		.unwrap()
		.unwrap();
	assert!((half_integral - 3.0 / 32.0).abs() < 1e-6);
	let full_integral = track
		.integral(Rational::new(0, 1), Rational::new(1, 1), 0)
		.unwrap()
		.unwrap();
	assert!((full_integral - 0.5).abs() < 1e-6);
}

#[test]
fn derivative_and_integral_single_sided_bezier() {
	for before_control in [true, false] {
		let mut track = KeyframeTrack::default();
		track.set_key(Keyframe {
			time: Rational::new(0, 1),
			value: NodeValue::Float(0.0),
			interpolation: if before_control {
				Interpolation::Bezier
			} else {
				Interpolation::Linear
			},
			bezier_in: (0.0, 0.0),
			bezier_out: if before_control {
				(0.5, 0.0)
			} else {
				(0.0, 0.0)
			},
		});
		track.set_key(Keyframe {
			time: Rational::new(1, 1),
			value: NodeValue::Float(1.0),
			interpolation: if before_control {
				Interpolation::Linear
			} else {
				Interpolation::Bezier
			},
			bezier_in: if before_control {
				(0.0, 0.0)
			} else {
				(-0.5, 0.0)
			},
			bezier_out: (0.0, 0.0),
		});

		let derivative = track
			.derivative_at(Rational::new(1, 2), 0)
			.unwrap()
			.unwrap();
		assert!((derivative - 1.0).abs() < 1e-6);
		let integral = track
			.integral(Rational::new(0, 1), Rational::new(1, 1), 0)
			.unwrap()
			.unwrap();
		let expected = if before_control { 1.0 / 3.0 } else { 2.0 / 3.0 };
		assert!((integral - expected).abs() < 1e-6);
	}
}

#[test]
fn derivative_and_integral_color_components() {
	let mut track = KeyframeTrack::default();
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Color([0.0, 2.0, 4.0, 1.0]),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(2, 1),
		value: NodeValue::Color([2.0, 4.0, 8.0, 3.0]),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	for (component, (slope, area)) in [(1.0, 2.0), (1.0, 6.0), (2.0, 12.0), (1.0, 4.0)]
		.into_iter()
		.enumerate()
	{
		assert_eq!(
			track.derivative_at(Rational::new(1, 1), component),
			Ok(Some(slope))
		);
		assert_eq!(
			track.integral(Rational::new(0, 1), Rational::new(2, 1), component),
			Ok(Some(area))
		);
	}
}

#[test]
fn bezier_short_interval_uses_normalized_time_inversion() {
	let duration = 1_000_000_000;
	let mut track = KeyframeTrack::default();
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (1.0 / (3.0 * duration as f64), 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(1, duration),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (-1.0 / (3.0 * duration as f64), 0.0),
		bezier_out: (0.0, 0.0),
	});

	assert_eq!(
		track.value_at(Rational::new(1, duration)),
		Some(NodeValue::Float(1.0))
	);
	let half_integral = track
		.integral(Rational::new(0, 1), Rational::new(1, 2 * duration), 0)
		.unwrap()
		.unwrap();
	assert!((half_integral - 3.0 / (32.0 * duration as f64)).abs() < 1e-15);
}

#[test]
fn bezier_rejects_non_monotonic_time_and_value_falls_back_to_linear() {
	let mut track = KeyframeTrack::default();
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (-0.5, 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (-1.0 / 3.0, 0.0),
		bezier_out: (0.0, 0.0),
	});

	assert_eq!(
		track.derivative_at(Rational::new(1, 2), 0),
		Err(KeyframeMathError::NonMonotonicTime)
	);
	assert_eq!(
		track.value_at(Rational::new(1, 2)),
		Some(NodeValue::Float(0.5))
	);
}

#[test]
fn bezier_derivative_uses_removable_zero_over_zero_limit() {
	let mut track = KeyframeTrack::default();
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});

	assert_eq!(track.derivative_at(Rational::new(0, 1), 0), Ok(Some(1.0)));
	assert_eq!(track.derivative_at(Rational::new(1, 1), 0), Ok(Some(1.0)));
}

#[test]
fn derivative_rejects_singular_and_non_finite_curves() {
	let mut singular = KeyframeTrack::default();
	singular.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 1.0),
	});
	singular.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	assert_eq!(
		singular.derivative_at(Rational::new(0, 1), 0),
		Err(KeyframeMathError::SingularDerivative)
	);

	let mut non_finite = KeyframeTrack::default();
	non_finite.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (1.0 / 3.0, f64::NAN),
	});
	non_finite.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (-1.0 / 3.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	assert_eq!(
		non_finite.derivative_at(Rational::new(1, 2), 0),
		Err(KeyframeMathError::NonFiniteValue)
	);
}

fn linear_track_with_behavior(pre: ExtrapolationMode, post: ExtrapolationMode) -> KeyframeTrack {
	let mut track = KeyframeTrack::default();
	track.behavior = TrackBehavior { pre, post };
	track.set_key(key(0, 0.0));
	track.set_key(key(1, 1.0));
	track
}

#[test]
fn loop_extrapolation_repeats_values_derivative_and_integral() {
	let track = linear_track_with_behavior(ExtrapolationMode::Loop, ExtrapolationMode::Loop);
	assert_eq!(
		track.value_at(Rational::new(-1, 4)),
		Some(NodeValue::Float(0.75))
	);
	assert_eq!(
		track.value_at(Rational::new(5, 4)),
		Some(NodeValue::Float(0.25))
	);
	assert_eq!(
		track.value_at(Rational::new(2, 1)),
		Some(NodeValue::Float(0.0))
	);
	assert_eq!(track.derivative_at(Rational::new(5, 4), 0), Ok(Some(1.0)));
	let integral = track
		.integral(Rational::new(-1, 1), Rational::new(2, 1), 0)
		.unwrap()
		.unwrap();
	assert!((integral - 1.5).abs() < 1e-9);
	assert_eq!(
		track.integral(Rational::new(2, 1), Rational::new(-1, 1), 0),
		Ok(Some(-1.5))
	);
}

#[test]
fn ping_pong_extrapolation_reverses_direction_and_integral() {
	let track =
		linear_track_with_behavior(ExtrapolationMode::PingPong, ExtrapolationMode::PingPong);
	assert_eq!(
		track.value_at(Rational::new(5, 4)),
		Some(NodeValue::Float(0.75))
	);
	assert_eq!(track.derivative_at(Rational::new(5, 4), 0), Ok(Some(-1.0)));
	let integral = track
		.integral(Rational::new(0, 1), Rational::new(2, 1), 0)
		.unwrap()
		.unwrap();
	assert!((integral - 1.0).abs() < 1e-9);
	let two_cycles = track
		.integral(Rational::new(0, 1), Rational::new(4, 1), 0)
		.unwrap()
		.unwrap();
	assert!((two_cycles - 2.0).abs() < 1e-9);
	let reverse = track
		.integral(Rational::new(1, 1), Rational::new(2, 1), 0)
		.unwrap()
		.unwrap();
	assert!((reverse - 0.5).abs() < 1e-9);
	let negative = track
		.integral(Rational::new(-1, 1), Rational::new(0, 1), 0)
		.unwrap()
		.unwrap();
	assert!((negative - 0.5).abs() < 1e-9);
}

#[test]
fn extrapolated_integrals_are_closed_form_on_tiny_and_huge_spans() {
	let mut track = linear_track_with_behavior(ExtrapolationMode::Loop, ExtrapolationMode::Loop);
	track.remove_key(Rational::new(1, 1));
	track.set_key(Keyframe {
		time: Rational::new(1, 1_000_000_000),
		..key(0, 1.0)
	});
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		..key(0, 0.0)
	});
	for (start, end) in [(10, 11), (2_000_000_000, 2_000_000_001)] {
		let area = track
			.integral(Rational::new(start, 1), Rational::new(end, 1), 0)
			.unwrap()
			.unwrap();
		assert!((area - 0.5).abs() < 1e-9);
	}
	let tiny = track
		.integral(
			Rational::new(1, 1),
			Rational::new(2_000_000_001, 2_000_000_000),
			0,
		)
		.unwrap()
		.unwrap();
	assert!((tiny - 1.25e-10).abs() < 1e-15);
}

#[test]
fn exact_cycle_mapping_handles_non_dyadic_periods() {
	let mut track =
		linear_track_with_behavior(ExtrapolationMode::Loop, ExtrapolationMode::Relative);
	track.remove_key(Rational::new(1, 1));
	track.set_key(Keyframe {
		time: Rational::new(1, 10),
		..key(0, 1.0)
	});
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		..key(0, 0.0)
	});
	assert_eq!(
		track.value_at(Rational::new(1, 1)),
		Some(NodeValue::Float(10.0))
	);
	track.behavior.post = ExtrapolationMode::Loop;
	assert_eq!(
		track.value_at(Rational::new(1, 1)),
		Some(NodeValue::Float(0.0))
	);
}

#[test]
fn crossed_bezier_handles_can_still_define_monotonic_time() {
	let mut track = KeyframeTrack::default();
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.8, 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (-0.8, 0.0),
		bezier_out: (0.0, 0.0),
	});
	let value = track.value_at(Rational::new(1, 2)).unwrap().to_double();
	assert!((value - 0.5).abs() < 1e-9, "{value}");
	let derivative = track
		.derivative_at(Rational::new(1, 2), 0)
		.unwrap()
		.unwrap();
	assert!((derivative - 5.0).abs() < 1e-6, "{derivative}");
}

#[test]
fn bezier_handles_keep_precision_at_large_time_origins() {
	fn track(origin: i64) -> KeyframeTrack {
		let mut track = KeyframeTrack::default();
		track.set_key(Keyframe {
			time: Rational::new(origin, 1),
			value: NodeValue::Float(0.0),
			interpolation: Interpolation::Bezier,
			bezier_in: (0.0, 0.0),
			bezier_out: (1e-8, 0.25),
		});
		track.set_key(Keyframe {
			time: Rational::new(2 * origin + 1, 2),
			value: NodeValue::Float(1.0),
			interpolation: Interpolation::Bezier,
			bezier_in: (-1e-8, -0.25),
			bezier_out: (0.0, 0.0),
		});
		track
	}
	let small = track(0);
	let large = track(100_000_000);
	let small_time = Rational::new(1, 4);
	let large_time = Rational::new(400_000_001, 4);
	let small_derivative = small.derivative_at(small_time, 0).unwrap().unwrap();
	let large_derivative = large.derivative_at(large_time, 0).unwrap().unwrap();
	assert!(
		(small_derivative - large_derivative).abs() < 1e-6,
		"small={small_derivative}, large={large_derivative}"
	);
	let small_integral = small
		.integral(Rational::new(0, 1), small_time, 0)
		.unwrap()
		.unwrap();
	let large_integral = large
		.integral(Rational::new(100_000_000, 1), large_time, 0)
		.unwrap()
		.unwrap();
	assert!((small_integral - large_integral).abs() < 1e-9);
}

#[test]
fn later_bezier_segments_use_local_time_controls_at_large_origins() {
	fn track(origin: i64) -> KeyframeTrack {
		let mut track = KeyframeTrack::default();
		track.set_key(Keyframe {
			time: Rational::new(origin - 1, 1),
			value: NodeValue::Float(-1.0),
			interpolation: Interpolation::Linear,
			bezier_in: (0.0, 0.0),
			bezier_out: (0.0, 0.0),
		});
		track.set_key(Keyframe {
			time: Rational::new(origin, 1),
			value: NodeValue::Float(0.0),
			interpolation: Interpolation::Bezier,
			bezier_in: (0.0, 0.0),
			bezier_out: (1e-8, 0.25),
		});
		track.set_key(Keyframe {
			time: Rational::new(2 * origin + 1, 2),
			value: NodeValue::Float(1.0),
			interpolation: Interpolation::Bezier,
			bezier_in: (-1e-8, -0.25),
			bezier_out: (0.0, 0.0),
		});
		track
	}
	let small = track(0);
	let large = track(100_000_000);
	let small_time = Rational::new(1, 4);
	let large_time = Rational::new(400_000_001, 4);
	let small_derivative = small.derivative_at(small_time, 0).unwrap().unwrap();
	let large_derivative = large.derivative_at(large_time, 0).unwrap().unwrap();
	assert!(
		(small_derivative - large_derivative).abs() < 1e-6,
		"small={small_derivative}, large={large_derivative}"
	);
	let small_integral = small
		.integral(Rational::new(0, 1), small_time, 0)
		.unwrap()
		.unwrap();
	let large_integral = large
		.integral(Rational::new(100_000_000, 1), large_time, 0)
		.unwrap()
		.unwrap();
	assert!((small_integral - large_integral).abs() < 1e-9);
}

#[test]
fn hold_derivative_non_finite_x_handles_and_int_overflow_are_safe() {
	let mut track = KeyframeTrack::default();
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 1.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	assert_eq!(track.derivative_at(Rational::new(-1, 1), 0), Ok(Some(0.0)));
	track.remove_key(Rational::new(0, 1));
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (f64::NAN, 1.0),
	});
	assert_eq!(
		track.derivative_at(Rational::new(1, 2), 0),
		Err(KeyframeMathError::NonFiniteValue)
	);

	let mut integers = KeyframeTrack::default();
	integers.behavior.post = ExtrapolationMode::Relative;
	integers.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Int(0),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	integers.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Int(i64::MAX),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	assert_eq!(
		integers.value_at(Rational::new(3, 2)),
		Some(NodeValue::Int(i64::MAX))
	);
	assert_eq!(integers.value_at(Rational::new(2, 1)), None);
}

#[test]
fn relative_short_period_integral_keeps_large_offset_precision() {
	let mut track = KeyframeTrack::default();
	track.behavior.pre = ExtrapolationMode::Relative;
	track.set_key(Keyframe {
		time: Rational::new(2_000, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(2_000_000_001, 1_000_000),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	let third = track
		.integral(Rational::new(0, 1), Rational::new(1, 3_000_000), 0)
		.unwrap()
		.unwrap();
	let half = track
		.integral(Rational::new(0, 1), Rational::new(1, 2_000_000), 0)
		.unwrap()
		.unwrap();
	assert!((third + 2_000.0 / 3.0).abs() < 1e-6, "{third}");
	assert!((half + 1_000.0).abs() < 1e-6, "{half}");
}

#[test]
fn non_finite_cycle_time_is_rejected_without_panicking() {
	let track = linear_track_with_behavior(ExtrapolationMode::Loop, ExtrapolationMode::Relative);
	assert_eq!(track.value_at(Rational::NULL), None);
	assert_eq!(
		track.derivative_at(Rational::NULL, 0),
		Err(KeyframeMathError::NonFiniteValue)
	);
	assert_eq!(
		track.integral(Rational::NULL, Rational::new(1, 1), 0),
		Err(KeyframeMathError::NonFiniteValue)
	);
	let hold = linear_track_with_behavior(ExtrapolationMode::Hold, ExtrapolationMode::Hold);
	assert_eq!(hold.value_at(Rational::NULL), None);
	assert_eq!(
		hold.derivative_at(Rational::NULL, 0),
		Err(KeyframeMathError::NonFiniteValue)
	);
	assert_eq!(
		hold.integral(Rational::NULL, Rational::NULL, 0),
		Err(KeyframeMathError::NonFiniteValue)
	);
}

#[test]
fn relative_extrapolation_accumulates_delta_and_integral() {
	let track =
		linear_track_with_behavior(ExtrapolationMode::Relative, ExtrapolationMode::Relative);
	assert_eq!(
		track.value_at(Rational::new(5, 4)),
		Some(NodeValue::Float(1.25))
	);
	assert_eq!(
		track.value_at(Rational::new(-1, 4)),
		Some(NodeValue::Float(-0.25))
	);
	let integral = track
		.integral(Rational::new(0, 1), Rational::new(2, 1), 0)
		.unwrap()
		.unwrap();
	assert!((integral - 2.0).abs() < 1e-9);
	let partial = track
		.integral(Rational::new(3, 2), Rational::new(7, 2), 0)
		.unwrap()
		.unwrap();
	assert!((partial - 5.0).abs() < 1e-9);
}

#[test]
fn bezier_extrapolation_reuses_base_curve_math() {
	let mut track = KeyframeTrack::default();
	track.behavior = TrackBehavior {
		pre: ExtrapolationMode::Loop,
		post: ExtrapolationMode::Loop,
	};
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Float(0.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (0.0, 0.0),
		bezier_out: (1.0 / 3.0, 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Float(1.0),
		interpolation: Interpolation::Bezier,
		bezier_in: (-1.0 / 3.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	assert_eq!(track.derivative_at(Rational::new(3, 2), 0), Ok(Some(1.5)));
	let integral = track
		.integral(Rational::new(0, 1), Rational::new(2, 1), 0)
		.unwrap()
		.unwrap();
	assert!((integral - 1.0).abs() < 1e-6);
}

#[test]
fn pre_and_post_modes_are_independent() {
	let track = linear_track_with_behavior(ExtrapolationMode::Hold, ExtrapolationMode::Loop);
	assert_eq!(
		track.value_at(Rational::new(-1, 4)),
		Some(NodeValue::Float(0.0))
	);
	assert_eq!(
		track.value_at(Rational::new(5, 4)),
		Some(NodeValue::Float(0.25))
	);
	let relative = linear_track_with_behavior(ExtrapolationMode::Relative, ExtrapolationMode::Hold);
	assert_eq!(
		relative.value_at(Rational::new(-1, 4)),
		Some(NodeValue::Float(-0.25))
	);
	assert_eq!(
		relative.value_at(Rational::new(5, 4)),
		Some(NodeValue::Float(1.0))
	);
}

#[test]
fn relative_color_offsets_are_component_wise() {
	let mut track = KeyframeTrack::default();
	track.behavior = TrackBehavior {
		pre: ExtrapolationMode::Relative,
		post: ExtrapolationMode::Relative,
	};
	track.set_key(Keyframe {
		time: Rational::new(0, 1),
		value: NodeValue::Color([0.0, 1.0, 2.0, 1.0]),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	track.set_key(Keyframe {
		time: Rational::new(1, 1),
		value: NodeValue::Color([1.0, 3.0, 5.0, 2.0]),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	});
	assert_eq!(
		track.value_at(Rational::new(2, 1)),
		Some(NodeValue::Color([2.0, 5.0, 8.0, 3.0]))
	);
	let integral = track
		.integral(Rational::new(0, 1), Rational::new(2, 1), 1)
		.unwrap()
		.unwrap();
	assert!((integral - 6.0).abs() < 1e-9);
}

#[test]
fn extrapolated_empty_and_single_key_tracks_remain_constant() {
	let mut empty = KeyframeTrack::default();
	empty.behavior = TrackBehavior {
		pre: ExtrapolationMode::Loop,
		post: ExtrapolationMode::PingPong,
	};
	assert_eq!(empty.value_at(Rational::new(-10, 1)), None);
	let mut single =
		linear_track_with_behavior(ExtrapolationMode::Relative, ExtrapolationMode::Relative);
	single.remove_key(Rational::new(1, 1));
	assert_eq!(
		single.value_at(Rational::new(100, 1)),
		Some(NodeValue::Float(0.0))
	);
	assert_eq!(
		single.derivative_at(Rational::new(100, 1), 0),
		Ok(Some(0.0))
	);
	assert_eq!(
		single.integral(Rational::new(-1, 1), Rational::new(1, 1), 0),
		Ok(Some(0.0))
	);
}

fn key(time: i64, value: f64) -> Keyframe {
	Keyframe {
		time: Rational::new(time, 1),
		value: NodeValue::Float(value),
		interpolation: Interpolation::Linear,
		bezier_in: (0.0, 0.0),
		bezier_out: (0.0, 0.0),
	}
}

fn times(track: &KeyframeTrack) -> Vec<Rational> {
	track.keys().iter().map(|k| k.time).collect()
}
