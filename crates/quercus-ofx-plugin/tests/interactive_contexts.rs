use quercus_core::{texture::Texture, PixelFormat, Rational};
use quercus_node::{factory::Factory, project::Project, serializer, value::NodeValue};
use quercus_ofx_plugin::{
	host::Host,
	node, node_factory,
	render_driver::{render_frame, RenderJob},
	suites::status,
};
use quercus_render::eval;
use std::{env, fs, sync::atomic::Ordering};
mod common;

fn strip(levels: [f32; 4]) -> Texture {
	let mut f = eval::generate_frame(Rational::new(0, 1), (4, 3), PixelFormat::F32).unwrap();
	for (px, r) in f
		.data
		.chunks_exact_mut(16)
		.zip(levels.into_iter().chain(std::iter::repeat(0.)))
	{
		for (c, v) in px.chunks_exact_mut(4).zip([r, 0., 0., 1.]) {
			c.copy_from_slice(&v.to_le_bytes());
		}
	}
	Texture::wrap_frame(f)
}
fn pixels(tex: Texture) -> Vec<[f32; 4]> {
	tex.to_frame().unwrap().data[..64]
		.chunks_exact(16)
		.map(|p| {
			std::array::from_fn(|i| f32::from_le_bytes(p[4 * i..4 * i + 4].try_into().unwrap()))
		})
		.collect()
}

#[test]
fn interactive_operations_survive_reopen_and_seek() {
	common::with_host(|| {
		let Some(dir) = common::test_plugin_scan_dir() else {
			common::skip("test bundle missing");
			return;
		};
		let host = Host::global();
		host.cache.scan_path(&dir).unwrap();
		node_factory::register_plugin_nodes();
		for kind in ["tracker", "paint"] {
			let tracker = kind == "tracker";
			let name = format!("org.quercus.test-plugin.{kind}");
			let explicit = format!("ofx:{kind}:{name}");
			let meta = Factory::global().find_dynamic(&explicit).unwrap();
			assert_eq!(meta.sub_category, if tracker { "Tracker" } else { "Paint" });
			assert!(Factory::global().find_dynamic(&name).unwrap().hidden);
			let context = if tracker {
				"OfxImageEffectContextTracker"
			} else {
				"OfxImageEffectContextPaint"
			};
			assert_eq!(
				host.create_instance(&name, Some("OfxImageEffectContextRetimer"))
					.err()
					.unwrap()
					.ofx_status(),
				Some(status::ERR_UNSUPPORTED)
			);
			let project = Project::new();
			let (core, behavior) = Factory::global().create_any(&name).unwrap();
			let id = project.lock().unwrap().graph.add_node(core, behavior);
			let identity = node::register_node(project.clone(), id);
			let marker =
				env::temp_dir().join(format!("interactive-{kind}-{}.txt", std::process::id()));
			fs::write(&marker, "").unwrap();
			unsafe {
				env::set_var("QUERCUS_TEST_PLUGIN_INTERACT_MARKER", &marker);
			}
			let (chosen, inst) = host.create_instance_preferred(&name).unwrap();
			assert_eq!(chosen, context);
			inst.value.bind_node(identity as usize);
			let meta = eval::ProjectMetadata {
				width: 4.,
				height: 3.,
				frame_rate: 30.,
				..Default::default()
			};
			inst.value.set_project_metadata(meta);
			let ui = inst.new_interact().unwrap();
			assert!(inst.new_interact().is_none());
			assert_eq!(ui.pen_down((0., 0.), 0.), status::ERR_BAD_HANDLE);
			assert_eq!(ui.describe(), status::OK);
			assert_eq!(ui.create_instance(), status::OK);
			assert_eq!(ui.pen_down((0., 0.), f64::NAN), status::ERR_VALUE);
			quercus_undo::global::clear().unwrap();
			let base = quercus_undo::global::count().unwrap();
			assert_eq!(ui.pen_down((0.5, 0.5), 0.5), status::OK);
			assert!(inst.value.in_edit());
			assert_eq!(ui.pen_motion((2.5, 0.5), true, 0.5), status::OK);
			assert_eq!(ui.pen_up((2.5, 0.5), 0.5), status::OK);
			assert!(!inst.value.in_edit());
			let read = |key: &str| {
				project
					.lock()
					.unwrap()
					.graph
					.get(id)
					.unwrap()
					.core
					.standard_value(key, -1)
			};
			assert_eq!(read("seedFrame"), NodeValue::Float(15.));
			assert_eq!(quercus_undo::global::count().unwrap(), base + 1);
			quercus_undo::global::undo().unwrap();
			assert_eq!(read("active"), NodeValue::Float(0.));
			quercus_undo::global::redo().unwrap();
			assert_eq!(read("active"), NodeValue::Float(1.));
			let xml = serializer::save(&project.lock().unwrap()).unwrap();
			let loaded = serializer::load(&xml).unwrap();
			let mut job = RenderJob {
				dst: strip([0.; 4]),
				src: Some(strip([0., 0., 0.6, 1.])),
				time: 1.,
				project: meta,
				effect_input_id: Some("Source".into()),
				metadata: eval::ClipMetadata {
					interval: Some([0., 2.]),
					..Default::default()
				},
				..Default::default()
			};
			if tracker {
				job.temporal_inputs
					.push(("Source".into(), 0.5, strip([0.6, 0., 0., 0.])));
			}
			let original = pixels(render_frame(&inst.value, &job).unwrap().0);
			assert_eq!(
				original[2],
				if tracker {
					[0., 1., 0., 1.]
				} else {
					[1., 0., 0., 1.]
				}
			);
			if !tracker {
				assert_eq!(original[0], original[2]);
				assert_eq!(original[1], original[2]);
			}
			assert_eq!(original[3], [1., 0., 0., 1.]);
			let fresh = host.create_instance(&name, None).unwrap();
			assert_eq!(
				pixels(render_frame(&fresh.value, &job).unwrap().0)[2],
				[0.6, 0., 0., 1.]
			);
			assert_eq!(ui.pen_down((0., 0.), 0.5), status::OK);
			assert_eq!(ui.pen_up((0., 0.), 0.5), status::OK);
			let edge = pixels(render_frame(&inst.value, &job).unwrap().0);
			if tracker {
				assert_eq!(edge[2], original[2]);
			} else {
				assert_eq!(edge[0], original[0]);
			}
			inst.value.set_project_metadata(eval::ProjectMetadata {
				pixel_aspect_ratio: 2.,
				offset_x: 3.,
				offset_y: 4.,
				..meta
			});
			assert_eq!(ui.pen_down((0.5, 0.5), 0.), status::OK);
			assert_eq!(read("startX"), NodeValue::Float(4.));
			assert_eq!(read("startY"), NodeValue::Float(6.5));
			assert_eq!(ui.pen_motion((f64::NAN, 0.), true, 0.), status::ERR_VALUE);
			assert!(!inst.value.in_edit());
			assert_eq!(ui.pen_down((0.5, 0.5), 0.), status::OK);
			if quercus_ofx_plugin::gl_bridge::gl_available() {
				assert_eq!(ui.pen_up((0.5, 0.5), 0.), status::OK);
				assert_eq!(ui.draw((8., 12.), (2., 4.), 0.5, None), status::OK);
				assert_eq!(ui.pen_down((2., 4.), 0.5), status::OK);
				assert_eq!(read("startX"), NodeValue::Float(4.));
				assert_eq!(read("startY"), NodeValue::Float(6.));
				assert!(fs::read_to_string(&marker)
					.unwrap()
					.contains("point vp=2,8 canon=4,6"));
			}
			ui.destroy();
			assert!(!inst.value.in_edit());
			assert_eq!(ui.pen_up((1., 1.), 0.), status::ERR_BAD_HANDLE);
			drop(inst);
			node::unregister_node(identity);
			unsafe {
				env::remove_var("QUERCUS_TEST_PLUGIN_INTERACT_MARKER");
			}
			let log = fs::read_to_string(marker).unwrap();
			let mut rest = log.as_str();
			for stage in [
				"OfxImageEffectActionDescribeInContext",
				"OfxActionCreateInstance",
				"describe\n",
				"create\n",
				"OfxActionBeginInstanceEdit",
				"point vp=1,3 canon=0.5,2.5",
				"operation 0.5 2.5 15",
				"OfxActionInstanceChanged",
				"OfxImageEffectActionGetClipPreferences",
				"OfxImageEffectActionGetRegionsOfInterest",
				"OfxImageEffectActionRender",
				"OfxActionEndInstanceEdit",
				"destroy\n",
				"OfxActionDestroyInstance",
			] {
				rest = rest
					.split_once(stage)
					.unwrap_or_else(|| panic!("missing {stage}: {log}"))
					.1;
			}
			let loaded = loaded.lock().unwrap();
			let entry = loaded
				.graph
				.node_ids()
				.into_iter()
				.filter_map(|i| loaded.graph.get(i))
				.find(|e| e.behavior.type_id() == explicit)
				.unwrap();
			for key in ["startX", "startY", "endX", "endY", "seedFrame", "active"] {
				job.values.push((
					key.into(),
					node::Value::from_node_value(&entry.core.standard_value(key, -1)).unwrap(),
				));
			}
			fresh.value.cancel.store(true, Ordering::Release);
			assert!(render_frame(&fresh.value, &job).is_err());
			fresh.value.cancel.store(false, Ordering::Release);
			for t in [1., 1.5, 0.8, 1.] {
				job.time = t;
				assert_eq!(
					pixels(render_frame(&fresh.value, &job).unwrap().0),
					original
				);
			}
		}
	});
}
