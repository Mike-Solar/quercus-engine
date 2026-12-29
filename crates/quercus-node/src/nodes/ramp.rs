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

//! Linear and radial ramp generator: clean-room reimplementation of the OpenFX-Misc
//! `Ramp` plugin's parameter semantics (upstream github.com/cgvirus/
//! OpenFX-Misc, GPL2; read for behavior only, no upstream code copied).
//!
//! Mode zero preserves the original linear interpolation for saved projects.

use super::generatorwithmerge;
use crate::factory::NodeMeta;
use crate::handle;
use crate::id;
use crate::input;
use crate::jobs::{Job, ShaderJobPayload};
use crate::node::{Category, NodeBehavior, NodeCore};

/// Base texture input id (the shared generator-with-merge base). Type:
/// texture; flags: not-keyframable; this is the generator's effect input.
pub const BASE_INPUT: &str = generatorwithmerge::BASE_INPUT;

/// First point input id (upstream `kParamPoint0` "Point 0"). Type: vec2;
/// default `[-100.0, 0.0]`; units: pixels of the center-origin pixel
/// space (see the shader note).
pub const POINT0_INPUT: &str = "point0_in";

/// Second point input id (upstream `kParamPoint1` "Point 1"). Type: vec2;
/// default `[100.0, 0.0]`; units: pixels of the center-origin pixel
/// space.
pub const POINT1_INPUT: &str = "point1_in";

/// First color input id (upstream `kParamColor0`). Type: color; default
/// `[0.0, 0.0, 0.0, 1.0]` (black); properties: `view = color`.
pub const COLOR0_INPUT: &str = "color0_in";

/// Second color input id (upstream `kParamColor1`). Type: color; default
/// `[1.0, 1.0, 1.0, 1.0]` (white); properties: `view = color`.
pub const COLOR1_INPUT: &str = "color1_in";

/// 0 = linear, 1 = two-color radial, 2 = radial fade to transparent.
pub const MODE_INPUT: &str = "ramp_mode_in";

// Stable input ids let existing project and keyframe storage handle each stop.
// Positions outside (0, 1) are inactive. Slots need not be sorted.
const STOP_COUNT: usize = 8;

/// Ramp generator node.
pub struct RampNode;

/// Fragment shader for the `"ramp"` shader id.
///
/// The gradient parameter `t` is the projection of the pixel onto the
/// `point0_in -> point1_in` axis: `t = dot(px - point0, d) / dot(d, d)`
/// Hold endpoint colors outside the segment. Clamp only the interpolation
/// weight so scene-linear HDR components remain intact. Coincident points
/// use the first color. The merge shader consumes premultiplied RGBA.
///
/// Pixel space: `ove_texcoord * resolution_in - resolution_in * 0.5`,
/// i.e. the center-origin pixel coordinates used by
/// [`super::transformdistortnode`], with y running downward.
const SHADER_FRAG: &str = r#"uniform vec2 resolution_in;
uniform int ramp_mode_in;
uniform int ramp_curve_in;
uniform vec2 point0_in;
uniform vec2 point1_in;
uniform vec4 color0_in;
uniform vec4 color1_in;

// STOP_UNIFORMS
in vec2 ove_texcoord;
out vec4 frag_color;

// Component-wise harmonic mean keeps a common tangent on either side
// of a stop. Sign changes and flat intervals must have zero tangents.
vec4 rampSlope(vec4 a, vec4 b) {
    vec4 magnitude = (2.0 * abs(a) * abs(b)) / max(abs(a) + abs(b), vec4(1e-20));
    return 0.5 * (sign(a) + sign(b)) * magnitude;
}

// Interpolate display-referred SDR colors like GIMP's FG to BG (RGB).
// Only the ramp interpolation changes space. Alpha remains linear and
// the resulting shader output returns to scene-linear ACEScg.
vec3 rampEncode(vec3 c) {
    vec3 v = mat3(1.705051,-0.130257,-0.024003,
                 -0.621792,1.140805,-0.128969,
                 -0.083259,-0.010548,1.152972) * c;
    if (min(min(c.r,c.g),c.b) >= 0.0 && max(max(c.r,c.g),c.b) <= 1.0) {
        v = clamp(v, 0.0, 1.0);
    }
    vec3 a = abs(v);
    return sign(v) * mix(1.055*pow(a,vec3(1.0/2.4))-0.055,12.92*a,lessThanEqual(a,vec3(0.0031308)));
}
vec3 rampDecode(vec3 v) {
    vec3 a = abs(v);
    vec3 c = sign(v) * mix(pow((a+0.055)/1.055,vec3(2.4)),a/12.92,lessThanEqual(a,vec3(0.04045)));
    return mat3(0.6130974,0.0701937,0.0206156,
                0.3395231,0.9163539,0.1095698,
                0.0473795,0.0134524,0.8698146) * c;
}

void main(void) {
    vec2 px = ove_texcoord * resolution_in - resolution_in * 0.5;
    vec2 d = point1_in - point0_in;
    float norm2 = dot(d, d);

    float t = 0.0;
    float weight = 1.0;
    if (norm2 > 0.0) {
        if (ramp_mode_in == 1 || ramp_mode_in == 2) {
            // A linear light ramp cut off at the radius leaves a visible ring
            // after display encoding. Taper with zero slope at both ends and
            // zero curvature at the rim. Keep the small tail in full precision.
            float r = min(length(px - point0_in) / sqrt(norm2), 1.0);
            t = r;
            float u = 1.0 - r;
            weight = u * u * u * (1.0 + 3.0 * r);
        } else {
            t = clamp(dot(px - point0_in, d) / norm2, 0.0, 1.0);
        }
    } else if (ramp_mode_in == 2) {
        t = 1.0;
        weight = 0.0;
    }

    vec4 color = mix(color0_in, color1_in, t);
    if (ramp_mode_in == 1) {
        color = mix(color1_in, color0_in, weight);
    } else if (ramp_mode_in == 2) {
        color = vec4(color0_in.rgb, color0_in.a * weight);
    }
    // Find the stops bracketing this pixel, independent of slot order.
    float lo = 0.0;
    float hi = 1.0;
    vec4 leftColor = color0_in;
    vec4 rightColor = color1_in;
    // STOP_INTERVALS
    bool radial = ramp_mode_in == 1 || ramp_mode_in == 2;
    bool perceptual = ramp_curve_in == 3 ||
        (ramp_curve_in == 0 && ramp_mode_in == 1 && lo == 0.0 && hi == 1.0);
    bool curved = !perceptual && (ramp_curve_in == 2 || (ramp_curve_in == 0 && radial));
    if (lo > 0.0 || hi < 1.0 || !curved || !radial) {
        if (ramp_mode_in == 2 && hi == 1.0) {
            rightColor = vec4(leftColor.rgb, 0.0);
        }
        float span = hi - lo;
        float x = (t - lo) / span;
        color = mix(leftColor, rightColor, x);
        if (perceptual) {
            color.rgb = rampDecode(mix(rampEncode(leftColor.rgb),rampEncode(rightColor.rgb),x));
        }
        if (curved) {
            float beforePos = 0.0;
            float afterPos = 1.0;
            vec4 beforeColor = color0_in;
            vec4 afterColor = color1_in;
            // STOP_NEIGHBORS
            if (ramp_mode_in == 2 && afterPos == 1.0) {
                afterColor = vec4(rightColor.rgb, 0.0);
            }
            vec4 delta = rightColor - leftColor;
            vec4 m0 = vec4(0.0);
            vec4 m1 = vec4(0.0);
            if (lo > 0.0) {
                m0 = rampSlope((leftColor - beforeColor) * (span / (lo - beforePos)), delta);
            }
            if (hi < 1.0) {
                m1 = rampSlope(delta, (afterColor - rightColor) * (span / (afterPos - hi)));
            }
            float u = 1.0 - x;
            color = leftColor + x*x*(3.0 - 2.0*x)*delta + x*u*(u*m0 - x*m1);
            if (radial && hi == 1.0) {
                // Zero slope and curvature at the rim, even after adding stops.
                color = rightColor + u*u*u*(x*m0 - (1.0 + 3.0*x)*delta);
            }
        }
    }
    frag_color = vec4(color.rgb * color.a, color.a);
}
"#;

impl RampNode {
	/// Fragment shader for the `"ramp"` request.
	fn shader_frag() -> String {
		let mut uniforms = String::new();
		let mut intervals = String::new();
		let mut neighbors = String::new();
		for i in 0..STOP_COUNT {
			uniforms.push_str(&format!(
				"uniform float stop{i}_pos_in;\nuniform vec4 stop{i}_color_in;\n"
			));
			neighbors.push_str(&format!(
				r#"
            if (stop{i}_pos_in > beforePos && stop{i}_pos_in < lo) {{
                beforePos = stop{i}_pos_in;
                beforeColor = stop{i}_color_in;
            }}
            if (stop{i}_pos_in < afterPos && stop{i}_pos_in > hi) {{
                afterPos = stop{i}_pos_in;
                afterColor = stop{i}_color_in;
            }}
"#
			));
			intervals.push_str(&format!(
				r#"
    if (stop{i}_pos_in > 0.0 && stop{i}_pos_in < 1.0) {{
        if (stop{i}_pos_in <= t && stop{i}_pos_in > lo) {{
            lo = stop{i}_pos_in;
            leftColor = stop{i}_color_in;
        }} else if (stop{i}_pos_in > t && stop{i}_pos_in < hi) {{
            hi = stop{i}_pos_in;
            rightColor = stop{i}_color_in;
        }}
    }}
"#
			));
		}
		SHADER_FRAG
			.replace("// STOP_UNIFORMS", &uniforms)
			.replace("// STOP_INTERVALS", &intervals)
			.replace("// STOP_NEIGHBORS", &neighbors)
	}
}

impl NodeBehavior for RampNode {
	/// Human-readable name.
	fn name(&self) -> &str {
		"Ramp"
	}

	/// Stable type id.
	fn type_id(&self) -> &str {
		"org.olivevideoeditor.Olive.ramp"
	}

	/// Categories.
	fn categories(&self) -> &[Category] {
		&[Category::Generator]
	}

	/// Description.
	fn description(&self) -> &str {
		"Generate a linear or radial color ramp between two points."
	}

	/// Localized input names: the merge base's `base_in` -> "Base" plus
	/// `point0_in` -> "Point 0", `point1_in` -> "Point 1", `color0_in` ->
	/// "Color 0", `color1_in` -> "Color 1".
	fn input_name<'a>(&self, id: &'a str) -> &'a str {
		match id {
			BASE_INPUT => "Base",
			MODE_INPUT => "Gradient type",
			"ramp_curve_in" => "Interpolation",
			POINT0_INPUT => "Point 0",
			POINT1_INPUT => "Point 1",
			COLOR0_INPUT => "Color 0",
			COLOR1_INPUT => "Color 1",
			_ => id,
		}
	}

	fn input_combo_strings(&self, id: &str) -> Vec<&'static str> {
		if id == "ramp_curve_in" {
			vec!["Auto", "Linear", "Smooth", "Perceptual RGB"]
		} else if id == MODE_INPUT {
			vec!["Linear", "Radial", "Radial fade"]
		} else {
			Vec::new()
		}
	}

	/// Evaluate outputs: a `"ramp"` shader job over the value row, pushed
	/// through `push_mergable_job` — merged alpha-over `base_in` when a
	/// base texture is connected, pushed bare otherwise.
	///
	/// The params row carries the two points and the two colors;
	/// `resolution_in` is filled by the runner from the render target
	/// size, so it is not part of the params here.
	fn value(
		&self,
		core: &NodeCore,
		inputs: &crate::value::NodeValueRow,
		time: quercus_core::Rational,
		table: &mut crate::value::NodeValueTable,
	) {
		let mut params = inputs.clone();
		// The inputs are part of the row in the traverser flow (the bare
		// key is always inserted for an unconnected input); fall back to
		// the node's own values for direct `value()` calls.
		for id in [
			POINT0_INPUT,
			POINT1_INPUT,
			COLOR0_INPUT,
			COLOR1_INPUT,
			MODE_INPUT,
			"ramp_curve_in",
		] {
			if !params.contains_key(id) {
				params.insert(id.to_string(), core.value_at_time(id, -1, time));
			}
		}

		for input in core
			.inputs
			.iter()
			.filter(|input| input.id.starts_with("stop"))
		{
			params
				.entry(input.id.clone())
				.or_insert_with(|| core.value_at_time(&input.id, -1, time));
		}

		let job = handle::make_owned(Job::ShaderJob(ShaderJobPayload {
			node_id: id::NodeId::INVALID,
			time,
			iterations: 1,
			type_id: self.type_id().to_string(),
			shader_id: "ramp".to_string(),
			effect_input: core.effect_input.clone(),
			params,
			iterative_input: String::new(),
		}));
		// The output table retains its own reference to the generator job.
		let _owner = crate::value::NodeValue::Texture(job);
		generatorwithmerge::GeneratorWithMerge::push_mergable_job(inputs, job, table);
	}

	/// Shader code request: `"ramp"` returns this node's shader; the
	/// `"mrg"` request returns the shared alpha-over merge shader;
	/// anything else is unsupported.
	fn shader_code(&self, request: &str) -> Option<String> {
		match request {
			"ramp" => Some(Self::shader_frag()),
			"mrg" => Some(generatorwithmerge::merge_shader_frag().to_string()),
			_ => None,
		}
	}

	/// Deep copy.
	fn duplicate(&self, _core: &NodeCore) -> Option<Box<dyn NodeBehavior>> {
		Some(Box::new(RampNode))
	}
}

/// Constructor: adds `base_in` (not-keyframable), the two points and the
/// two colors with the defaults and properties documented on the
/// constants, sets the video-effect flag and makes `base_in` the effect
/// input (the `GeneratorWithMerge` constructor side effects).
pub fn create() -> (NodeCore, Box<dyn NodeBehavior>) {
	let mut core = NodeCore::new();

	let mut base = input::Input::new(
		BASE_INPUT,
		crate::value::ValueType::Texture,
		crate::value::NodeValue::None,
	);
	base.flags |= input::flags::NOT_KEYFRAMABLE;
	core.add_input(base);

	core.add_input(input::Input::new(
		POINT0_INPUT,
		crate::value::ValueType::Vec2,
		crate::value::NodeValue::Vec2([-100.0, 0.0]),
	));
	core.add_input(input::Input::new(
		POINT1_INPUT,
		crate::value::ValueType::Vec2,
		crate::value::NodeValue::Vec2([100.0, 0.0]),
	));

	for (id, default) in [
		(COLOR0_INPUT, [0.0, 0.0, 0.0, 1.0]),
		(COLOR1_INPUT, [1.0, 1.0, 1.0, 1.0]),
	] {
		let mut color = input::Input::new(
			id,
			crate::value::ValueType::Color,
			crate::value::NodeValue::Color(default),
		);
		color.properties = vec![(
			"view".to_string(),
			crate::value::NodeValue::Text("color".into()),
		)];
		core.add_input(color);
	}

	core.add_input(input::Input::new(
		MODE_INPUT,
		crate::value::ValueType::Combo,
		crate::value::NodeValue::Combo(0),
	));

	for i in 0..STOP_COUNT {
		core.add_input(input::Input::new(
			&format!("stop{i}_pos_in"),
			crate::value::ValueType::Float,
			crate::value::NodeValue::Float(-1.0),
		));
		core.add_input(input::Input::new(
			&format!("stop{i}_color_in"),
			crate::value::ValueType::Color,
			crate::value::NodeValue::Color([1.0; 4]),
		));
	}

	core.add_input(input::Input::new(
		"ramp_curve_in",
		crate::value::ValueType::Combo,
		crate::value::NodeValue::Combo(0),
	));
	core.flags |= crate::node::flags::VIDEO_EFFECT;
	core.effect_input = BASE_INPUT.to_string();

	(core, Box::new(RampNode))
}

/// Register the Ramp node type in the factory's static entry list.
///
/// `meta` is the factory entry vector to append to (type id
/// `org.olivevideoeditor.Olive.ramp`, display name "Ramp", category
/// [`Category::Generator`]). Called once at startup via `nodes::register_all`.
pub fn register(meta: &mut Vec<NodeMeta>) {
	meta.push(NodeMeta {
		type_id: "org.olivevideoeditor.Olive.ramp",
		name: "Ramp",
		categories: &[Category::Generator],
		create,
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::node::NodeBehavior;
	use crate::value::{NodeValue, NodeValueRow, NodeValueTable, ValueType};
	use quercus_core::Rational;

	#[test]
	fn input_names() {
		let n = RampNode;
		assert_eq!(n.input_name(POINT0_INPUT), "Point 0");
		assert_eq!(n.input_name(POINT1_INPUT), "Point 1");
		assert_eq!(n.input_name(COLOR0_INPUT), "Color 0");
		assert_eq!(n.input_name(COLOR1_INPUT), "Color 1");
		assert_eq!(
			n.input_name(super::super::generatorwithmerge::BASE_INPUT),
			"Base"
		);
	}

	#[test]
	fn create_wires_inputs_and_flags() {
		let (core, behavior) = create();
		assert_eq!(behavior.type_id(), "org.olivevideoeditor.Olive.ramp");
		assert_eq!(
			core.get_input(POINT0_INPUT).unwrap().default,
			NodeValue::Vec2([-100.0, 0.0])
		);
		assert_eq!(
			core.get_input(POINT1_INPUT).unwrap().default,
			NodeValue::Vec2([100.0, 0.0])
		);
		assert_eq!(
			core.get_input(COLOR0_INPUT).unwrap().default,
			NodeValue::Color([0.0, 0.0, 0.0, 1.0])
		);
		assert_eq!(
			core.get_input(COLOR1_INPUT).unwrap().default,
			NodeValue::Color([1.0, 1.0, 1.0, 1.0])
		);
		assert!(
			core.get_input(COLOR1_INPUT)
				.unwrap()
				.properties
				.iter()
				.any(|(k, v)| k == "view" && *v == NodeValue::Text("color".into()))
		);
		assert_eq!(core.effect_input, BASE_INPUT);
		assert_ne!(core.flags & crate::node::flags::VIDEO_EFFECT, 0);
	}

	#[test]
	fn value_pushes_generator_job() {
		let (core, behavior) = create();
		let mut table = NodeValueTable::default();
		behavior.value(
			&core,
			&NodeValueRow::default(),
			Rational::new(0, 1),
			&mut table,
		);
		let handle = match table.get(ValueType::Texture) {
			Some(NodeValue::Texture(h)) => *h,
			_ => panic!("texture expected"),
		};
		let payload =
			unsafe { crate::jobs::shader_job(&handle) }.expect("shader job payload expected");
		assert_eq!(payload.type_id, "org.olivevideoeditor.Olive.ramp");
		assert_eq!(payload.shader_id, "ramp");
		assert_eq!(payload.iterations, 1);
		assert_eq!(payload.effect_input, BASE_INPUT);
		assert_eq!(payload.iterative_input, "");
		assert_eq!(
			payload.params.get(POINT0_INPUT),
			Some(&NodeValue::Vec2([-100.0, 0.0]))
		);
		assert_eq!(
			payload.params.get(COLOR1_INPUT),
			Some(&NodeValue::Color([1.0, 1.0, 1.0, 1.0]))
		);
	}

	#[test]
	fn value_row_points_win_over_the_node_defaults() {
		let (core, behavior) = create();
		let inputs = NodeValueRow::from([
			(POINT0_INPUT.to_string(), NodeValue::Vec2([-4.0, 0.0])),
			(POINT1_INPUT.to_string(), NodeValue::Vec2([4.0, 0.0])),
			(
				COLOR0_INPUT.to_string(),
				NodeValue::Color([1.0, 0.0, 0.0, 1.0]),
			),
		]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let handle = match table.get(ValueType::Texture) {
			Some(NodeValue::Texture(h)) => *h,
			_ => panic!("texture expected"),
		};
		let payload =
			unsafe { crate::jobs::shader_job(&handle) }.expect("shader job payload expected");
		assert_eq!(
			payload.params.get(POINT0_INPUT),
			Some(&NodeValue::Vec2([-4.0, 0.0]))
		);
		assert_eq!(
			payload.params.get(COLOR0_INPUT),
			Some(&NodeValue::Color([1.0, 0.0, 0.0, 1.0]))
		);
		// The unset color falls back to the node default.
		assert_eq!(
			payload.params.get(COLOR1_INPUT),
			Some(&NodeValue::Color([1.0, 1.0, 1.0, 1.0]))
		);
	}

	#[test]
	fn dropping_ramp_releases_base_texture() {
		let (core, behavior) = create();
		let base = std::sync::Arc::new(());
		{
			let inputs = NodeValueRow::from([(
				BASE_INPUT.to_string(),
				NodeValue::Texture(crate::handle::make_owned(base.clone())),
			)]);
			let mut table = NodeValueTable::default();
			behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		}
		assert_eq!(std::sync::Arc::strong_count(&base), 1);
	}

	#[test]
	fn value_with_base_merges_nested_job() {
		let (core, behavior) = create();
		let inputs = NodeValueRow::from([(
			BASE_INPUT.to_string(),
			NodeValue::Texture(crate::handle::CHandle::null()),
		)]);
		let mut table = NodeValueTable::default();
		behavior.value(&core, &inputs, Rational::new(0, 1), &mut table);
		let handle = match table.get(ValueType::Texture) {
			Some(NodeValue::Texture(h)) => *h,
			_ => panic!("texture expected"),
		};
		let merge =
			unsafe { crate::jobs::shader_job(&handle) }.expect("merge job payload expected");
		assert_eq!(merge.shader_id, "mrg");
		assert_eq!(merge.effect_input, BASE_INPUT);
		match merge.params.get(crate::nodes::merge::BLEND_INPUT) {
			Some(NodeValue::Texture(blend)) => {
				let nested =
					unsafe { crate::jobs::shader_job(blend) }.expect("nested job payload boxed");
				assert_eq!(nested.shader_id, "ramp");
			}
			_ => panic!("nested blend job expected"),
		}
	}

	#[test]
	fn shader_code_dispatches() {
		let n = RampNode;
		let code = n.shader_code("ramp").unwrap();
		assert!(code.contains("uniform vec2 point0_in;"));
		assert!(code.contains("uniform vec2 point1_in;"));
		assert!(code.contains("uniform vec4 color0_in;"));
		assert!(code.contains("uniform vec4 color1_in;"));
		assert!(code.contains("uniform vec2 resolution_in;"));
		assert!(code.contains("t = clamp(dot(px - point0_in, d) / norm2, 0.0, 1.0);"));
		assert!(!code.contains("switch"));
		assert!(
			n.shader_code("mrg")
				.unwrap()
				.contains("base_col *= 1.0 - blend_col.a;")
		);
		assert!(n.shader_code("other").is_none());
	}

	#[test]
	fn duplicate_clones() {
		let (core, behavior) = create();
		let dup = behavior.duplicate(&core).unwrap();
		assert_eq!(dup.name(), "Ramp");
	}
}
