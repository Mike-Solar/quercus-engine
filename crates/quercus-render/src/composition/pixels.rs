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
