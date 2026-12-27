use super::Project;
use serde_json::{json, Value};

fn project(layers: Value) -> Result<Project, &'static str> {
	let doc = json!({"version":1,"root":{"size":[2,1],"duration":[4,1],"layers":layers}});
	Project::load(&serde_json::to_vec(&doc).unwrap())
}
fn solid(id: u64, rgba: [u8; 4]) -> Value {
	json!({"id":id,"source":{"solid":{"size":[1,1],"rgba":rgba}}})
}
#[test]
fn parent_motion_and_nested_source_time_survive_save() {
	let doc=project(json!([
 {"id":1,"source":"null","enabled":false,"curves":{"x":[{"time":[0,1],"value":0},{"time":[2,1],"value":2}]}},
 {"id":2,"parent":1,"start":[1,2],"source_in":[1,1],"source":{"comp":{"size":[1,1],"duration":[2,1],"layers":[
 {"id":1,"source":{"media":{"name":"logo","size":[1,1]}},"source_in":[3,1]}]}}}
 ])).unwrap();
	let loaded = Project::load(doc.save()).unwrap();
	assert_eq!(loaded.save(), doc.save());
	let props: Value = serde_json::from_slice(&loaded.properties([1, 1]).unwrap()).unwrap();
	assert_eq!(props[0]["x"], 1.0);
	assert_eq!(props[1]["x"], 0.0);
	assert_eq!(props[1]["source_time"], 1.5);
	let plan: Value = serde_json::from_slice(&loaded.plan([1, 1]).unwrap()).unwrap();
	assert_eq!(
		plan,
		json!({"size":[2,1],"frames":[{"name":"logo","size":[1,1],"time":[9,2]}]})
	);
	assert_eq!(
		loaded.render([1, 1], &[17, 23, 32, 128]).unwrap(),
		[0, 0, 0, 0, 17, 23, 32, 128]
	);
	assert_eq!(loaded.render([3, 2], &[]).unwrap(), [0; 8]);
	assert!(loaded.render([1, 1], &[0; 3]).is_err());
	assert!(loaded.render([1, 1], &[0; 5]).is_err());
}
#[test]
fn matte_is_consumed_in_canvas_space() {
	for (mode, expected) in [
		("alpha", 128),
		("inverted_alpha", 127),
		("luma", 27),
		("inverted_luma", 228),
	] {
		let mut layer = solid(2, [0, 255, 0, 255]);
		layer["matte"] = json!(mode);
		let doc = project(json!([solid(1, [255, 0, 0, 128]), layer])).unwrap();
		assert_eq!(
			doc.render([0, 1], &[]).unwrap(),
			[0, 255, 0, expected, 0, 0, 0, 0]
		);
	}
}
#[test]
fn blend_modes_and_straight_alpha() {
	for (mode, red) in [
		("normal", 128),
		("multiply", 32),
		("screen", 160),
		("add", 192),
	] {
		let mut layer = solid(2, [128, 0, 0, 255]);
		layer["blend"] = json!(mode);
		let doc = project(json!([solid(1, [64, 0, 0, 255]), layer])).unwrap();
		assert_eq!(&doc.render([0, 1], &[]).unwrap()[..4], &[red, 0, 0, 255]);
	}
	let doc = project(json!([
		solid(1, [255, 0, 0, 255]),
		solid(2, [0, 0, 255, 128])
	]))
	.unwrap();
	assert_eq!(&doc.render([0, 1], &[]).unwrap()[..4], &[127, 0, 128, 255]);
}
#[test]
fn animated_opacity_uses_node_interpolation() {
	for (mode, alpha) in [("hold", 0), ("linear", 128), ("bezier", 128)] {
		let mut layer = solid(1, [255; 4]);
		layer["curves"] = json!({"opacity":[{"time":[0,1],"value":0,"mode":mode,"outgoing":[0.3,0]},{"time":[1,1],"value":1,"mode":mode,"incoming":[-0.3,0]}]});
		let doc = project(json!([layer])).unwrap();
		assert!(doc.render([1, 2], &[]).unwrap()[3].abs_diff(alpha) <= 1);
	}
}
#[test]
fn invalid_documents_and_times_are_rejected() {
	for layer in [
		json!({"id":1,"source":"null","parent":1}),
		json!({"id":1,"source":"null","matte":"alpha"}),
		json!({"id":1,"source":"null","start":[1,0]}),
		json!({"id":1,"source":"null","curves":{"oops":[]}}),
	] {
		assert!(project(json!([layer])).is_err());
	}
	let doc = project(json!([])).unwrap();
	for time in [[0, 0], [-1, 1], [4, 1]] {
		assert!(doc.plan(time).is_err());
		assert!(doc.render(time, &[]).is_err())
	}
}

#[test]
fn forward_parent_and_cycle_detection() {
	let child =
		json!({"id":1,"parent":2,"source":{"solid":{"size":[1,1],"rgba":[255,255,255,255]}}});
	let mut parent = json!({"id":2,"source":"null","curves":{"x":[{"time":[0,1],"value":1}]}});
	let p = project(json!([child, parent])).unwrap();
	assert_eq!(
		p.render([0, 1], &[]).unwrap(),
		[0, 0, 0, 0, 255, 255, 255, 255]
	);
	let matrices: Value = serde_json::from_slice(&p.transforms([0, 1]).unwrap()).unwrap();
	assert_eq!(matrices[0], json!([1, [[1.0, 0.0, 1.0], [0.0, 1.0, 0.0]]]));
	assert!(p.transforms([4, 1]).is_err());
	parent["parent"] = json!(1);
	assert!(project(json!([child, parent])).is_err());
}

#[test]
fn animated_effects_and_remap() {
	let p = project(
		json!([{"id":1,"source":{"media":{"name":"video","size":[2,1]}},
 "curves":{"source_time":[{"time":[0,1],"value":2},{"time":[1,1],"value":0}],
 "blur":[{"time":[0,1],"value":1}],"exposure":[{"time":[0,1],"value":1}]}}]),
	)
	.unwrap();
	let plan: Value = serde_json::from_slice(&p.plan([1, 4]).unwrap()).unwrap();
	assert_eq!(plan["frames"][0]["time"], json!([3, 2]));
	let frame = p.render([1, 4], &[0, 0, 255, 0, 100, 0, 0, 255]).unwrap();
	assert_eq!(frame, [200, 0, 0, 128, 200, 0, 0, 128]);
}

#[test]
fn subpixel_sampling_ignores_hidden_rgb() {
	let p = project(json!([{"id":1,"source":{"media":{"name":"a","size":[2,1]}},
 "curves":{"x":[{"time":[0,1],"value":0.5}]}}]))
	.unwrap();
	let out = p.render([0, 1], &[255, 0, 0, 255, 0, 255, 0, 0]).unwrap();
	assert_eq!(&out[4..], &[255, 0, 0, 128]);
}

#[test]
fn gpu_composition_matches_cpu() {
	use super::{playback::Media, scene::gpu::Gpu, Rational};
	let Some(gpu) = Gpu::new() else {
		quercus_core::backend::skip_or_fail_gpu("composition");
		return;
	};
	eprintln!("Composition GPU {}", gpu.name());
	for blend in ["normal", "multiply", "screen", "add"] {
		for matte in ["alpha", "inverted_alpha", "luma", "inverted_luma"] {
			let doc = json!({"version":1,"root":{"size":[45,31],"duration":[2,1],"layers":[
			{"id":1,"source":{"solid":{"size":[45,31],"rgba":[10,55,220,235]}}},
			{"id":2,"source":{"ellipse":{"size":[30,29],"rgba":[194,55,221,170]}}},
			{"id":3,"source":{"solid":{"size":[35,19],"rgba":[208,110,128,192]}},"blend":blend,"matte":matte,"curves":{"exposure":[{"time":[0,1],"value":0.25}],"saturation":[{"time":[0,1],"value":0.7}],"rotation":[{"time":[0,1],"value":17.3}],"x":[{"time":[0,1],"value":8.2}],"opacity":[{"time":[0,1],"value":0.73}]}}
			]}});
			let p = Project::load(doc.to_string().as_bytes()).unwrap();
			let cpu = p.render([0, 1], &[]).unwrap();
			let actual = p
				.render_media(Rational::new(0, 1), &mut Media::default(), Some(&gpu), 1)
				.unwrap();
			assert!(
				cpu.iter().zip(&actual).all(|(x, y)| x.abs_diff(*y) <= 1),
				"{blend} {matte}"
			);
		}
	}
}
#[test]
fn ordered_effects() {
	let mut l = solid(1, [100, 0, 10, 128]);
	l["effects"] = json!([{"type_id":"invert"},{"type_id":"missing","enabled":false},{"type_id":"org.olivevideoeditor.Olive.opacity","params":{"opacity_in":0.5}}]);
	assert_eq!(
		&project(json!([l])).unwrap().render([0, 1], &[]).unwrap()[..4],
		&[155, 255, 245, 64]
	);
}
#[test]
fn animated_mask() {
	let keys=[0,2].map(|x|json!({"time":[x,1],"vertices":[[x,0,0,0,0,0],[x+1,0,0,0,0,0],[x+1,1,0,0,0,0],[x,1,0,0,0,0]]}));
	let p = project(
		json!([{"id":1,"source":{"solid":{"size":[2,1],"rgba":[255,0,0,255]}},"masks":[{"keys":keys}]}]),
	)
	.unwrap();
	assert_eq!(p.render([1, 1], &[]).unwrap(), [0, 0, 0, 0, 255, 0, 0, 255]);
}
#[test]
fn linked_and_looped() {
	let p=project(json!([{"id":2,"source":"null","curves":{"x":[{"time":[0,1],"value":1}]}},{"id":1,"source":{"solid":{"size":[1,1],"rgba":[255,0,0,255]}},"curves":{"opacity":[{"time":[0,1],"value":0},{"time":[1,1],"value":1}]},"expressions":{"x":{"add":[{"property":[2,"x"]},{"sin":{"constant":0}}]},"opacity":{"loop":1}}}])).unwrap();
	assert_eq!(p.render([3, 2], &[]).unwrap(), [0, 0, 0, 0, 255, 0, 0, 128]);
}

#[test]
fn nested_native_stack_stays_on_device() {
	use super::{playback::Media, scene::gpu::Gpu, Rational};
	let Some(gpu) = Gpu::new() else {
		quercus_core::backend::skip_or_fail_gpu("composition node stack");
		return;
	};
	let mut effects = vec![
		json!({"type_id":"invert"}),
		json!({"type_id":"org.olivevideoeditor.Olive.gamma","params":{"gamma_in":1.0}}),
	];
	let child = json!({"size":[4,4],"duration":[1,1],"layers":[{"id":2,"source":{"solid":{"size":[4,4],"rgba":[10,20,30,255]}}}]});
	let mut failed = vec![];
	let ocio = quercus_core::color::set_up_default_config().is_ok();
	for name in [
		"",
		"opacity",
		"clamp",
		"saturation",
		"edgedetect",
		"sharpen",
		"mirror",
		"flip",
		"mosaicfilter",
		"dilate",
		"erode",
		"swirl",
		"whitebalance",
		"wave",
		"ripple",
		"dirblur",
		"blur",
		"chromakey",
		"despill",
		"stroke",
		"grade",
	] {
		effects.truncate(2);
		if !name.is_empty() {
			let mut fx = json!({"type_id":format!("org.olivevideoeditor.Olive.{name}")});
			if matches!(name, "blur" | "dilate" | "erode") {
				fx["params"] = json!({"radius_in":1.});
			}
			if name == "opacity" {
				fx["params"] = json!({"opacity_in":0.5});
			}
			if name == "dirblur" {
				fx["params"] = json!({"amount_in":1.});
			}
			if name == "chromakey" {
				if !ocio {
					continue;
				}
				fx["vectors"] = json!({"color_key":[0.,1.,0.,1.]});
			}
			effects.push(fx);
		}
		let p = project(json!([{"id":1,"source":{"comp":child},"effects":effects,"masks":[{"keys":[{"time":[0,1],"vertices":[[0,0,0,0,0,0],[4,0,0,0,0,0],[4,4,0,0,0,0],[0,4,0,0,0,0]]}]}]}])).unwrap();
		let reads = gpu.reads.load(std::sync::atomic::Ordering::Relaxed);
		match p.render_media(Rational::new(0, 1), &mut Media::default(), Some(&gpu), 1) {
			Ok(frame) => {
				assert_eq!(
					gpu.reads.load(std::sync::atomic::Ordering::Relaxed),
					reads + 1,
					"{name}"
				);
				if name == "opacity" {
					assert_eq!(&frame[..4], &[245, 235, 225, 128]);
				}
				if name.is_empty() {
					assert_eq!(&frame[..4], &[245, 235, 225, 255]);
				}
			}
			Err(e) => failed.push((name, e)),
		}
	}
	assert!(failed.is_empty(), "{failed:?}");
}

#[test]
fn compound_paths_fill_stroke_and_animate() {
	let rect = |a: i32, b: i32| json!({"time":[0,1],"vertices":[[a,a,0,0,0,0],[b,a,0,0,0,0],[b,b,0,0,0,0],[a,b,0,0,0,0]]});
	let mut end = rect(7, 9);
	end["time"] = json!([1, 1]);
	let stops = json!([[0, [255, 0, 0, 255]], [1, [0, 0, 255, 255]]]);
	let mut doc = json!({"version":1,"root":{"size":[16,16],"duration":[2,1],"layers":[{"id":1,"source":{"vector":{"size":[16,16],"shapes":[{
	"contours":[{"keys":[rect(1,15)]},{"keys":[rect(4,12),end]}],"even_odd":true,
	"fill":{"linear":{"from":[0,0],"to":[16,0],"stops":stops}},
	"stroke":{"brush":{"radial":{"center":[8,8],"radius":8,"stops":stops}},"width":1,"cap":"round","join":"bevel","dash":[2,1]}
	}]}}}]}});
	let p = Project::load(doc.to_string().as_bytes()).unwrap();
	let f = p.render([0, 1], &[]).unwrap();
	let at = |x: usize, y: usize| (y * 16 + x) * 4;
	assert_eq!(f[at(8, 8) + 3], 0);
	assert!(f[at(2, 8)] > f[at(13, 8)]);
	assert_eq!(f[at(5, 5) + 3], 0);
	assert_eq!(p.render([1, 1], &[]).unwrap()[at(5, 5) + 3], 255);
	doc["root"]["layers"][0]["source"]["vector"]["shapes"][0]["stroke"]["dash"] = json!([0, 0]);
	assert!(Project::load(doc.to_string().as_bytes()).is_err());
}
