use quercus_core::texture::Texture;
use quercus_core::{PixelFormat, Rational};
use quercus_node::input::Input;
use quercus_node::node::{NodeBehavior, NodeCore};
use quercus_node::nodes::plugin::{PluginInstanceHandle, PluginNode};
use quercus_node::value::{NodeValue, NodeValueRow, NodeValueTable, ValueType};
use quercus_ofx_plugin::host::Host;
use quercus_ofx_plugin::{node_factory, render_driver};
use quercus_render::eval;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;

mod common;

const TEMPORAL_PLUGIN: &str = "org.quercus.test-plugin.temporal";
const MARKER_ENV: &str = "QUERCUS_TEST_PLUGIN_TEMPORAL_MARKER";

fn scan() -> bool {
	let Some(dir) = common::test_plugin_scan_dir() else {
		common::skip("minimal test plugin not built");
		return false;
	};
	node_factory::install_render_executor();
	Host::global().cache.scan_path(&dir).is_ok()
}

fn marker_path(tag: &str) -> PathBuf {
	env::temp_dir().join(format!("quercus-temporal-{}-{tag}.log", process::id()))
}

fn solid(time: f64, level: f32) -> Texture {
	let mut frame =
		eval::generate_frame(Rational::from_double(time), (2, 2), PixelFormat::F32).unwrap();
	for pixel in frame.data.chunks_exact_mut(16) {
		for (channel, value) in pixel.chunks_exact_mut(4).zip([level, level, level, 1.0]) {
			channel.copy_from_slice(&value.to_le_bytes());
		}
	}
	Texture::wrap_frame(frame)
}

fn first_pixel(texture: &Texture) -> [f32; 4] {
	let frame = texture.to_frame().unwrap();
	let mut pixel = [0.0; 4];
	for (index, value) in pixel.iter_mut().enumerate() {
		*value = f32::from_le_bytes(frame.data[index * 4..index * 4 + 4].try_into().unwrap());
	}
	pixel
}

fn direct_job(time: f64) -> render_driver::RenderJob {
	render_driver::RenderJob {
		time,
		dst: solid(time, 0.0),
		src: Some(solid(time, 0.5)),
		effect_input_id: Some("Source".into()),
		temporal_inputs: vec![
			(
				"Source".into(),
				time - 1.0 / 30.0,
				solid(time - 1.0 / 30.0, 0.25),
			),
			(
				"Source".into(),
				time + 1.0 / 30.0,
				solid(time + 1.0 / 30.0, 0.75),
			),
		],
		project: eval::ProjectMetadata {
			frame_rate: 30.,
			..Default::default()
		},
		metadata: eval::ClipMetadata {
			interval: Some([0., 2.]),
			..Default::default()
		},
		..Default::default()
	}
}

#[test]
fn previous_and_next_frames_render_and_release_repeatedly() {
	common::with_host(|| {
		if !scan() {
			return;
		}
		let marker = marker_path("direct");
		let _ = fs::remove_file(&marker);
		unsafe { env::set_var(MARKER_ENV, &marker) };
		let instance = Host::global()
			.create_instance(TEMPORAL_PLUGIN, None)
			.unwrap();
		for _ in 0..2 {
			let (output, _) = render_driver::render_frame(&instance.value, &direct_job(1.0))
				.expect("temporal render");
			assert_eq!(first_pixel(&output), [0.625, 0.625, 0.625, 1.0]);
			let source = instance
				.value
				.clips
				.iter()
				.find(|clip| clip.name == "Source")
				.unwrap();
			assert!(!source.has_input_time(1.0 - 1.0 / 30.0));
			assert!(!source.has_input_time(1.0 + 1.0 / 30.0));
		}
		let log = fs::read_to_string(&marker).unwrap();
		assert_eq!(log.matches("getFramesNeeded 29 31").count(), 2);
		assert_eq!(log.matches("frameRange 0 59").count(), 2);
		assert!(log.contains("render 0.25 0.75"));
		let mut missing = direct_job(1.);
		missing.temporal_inputs.pop();
		assert!(render_driver::render_frame(&instance.value, &missing).is_err());
		let source = instance
			.value
			.clips
			.iter()
			.find(|c| c.name == "Source")
			.unwrap();
		assert!(!source.has_input_time(1.));
		assert!(!source.has_input_time(1. - 1. / 30.));
		assert_eq!(source.frame_range().unwrap().max, 59.);
		drop(instance);
		Host::global().shutdown();
		unsafe { env::remove_var(MARKER_ENV) };
		let _ = fs::remove_file(marker);
	});
}

static PULLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct TimeSource;

impl NodeBehavior for TimeSource {
	fn name(&self) -> &str {
		"TimeSource"
	}

	fn type_id(&self) -> &str {
		"test.time-source"
	}

	fn duplicate(&self, _core: &NodeCore) -> Option<Box<dyn NodeBehavior>> {
		Some(Box::new(TimeSource))
	}

	fn value(
		&self,
		_core: &NodeCore,
		_inputs: &NodeValueRow,
		time: Rational,
		table: &mut NodeValueTable,
	) {
		PULLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let seconds = time.to_f64();
		let level = 0.5 + ((seconds - 1.0) * 30.0 * 0.25) as f32;
		table.push(
			ValueType::Texture,
			NodeValue::Texture(quercus_node::handle::make_owned(solid(seconds, level))),
			None,
		);
	}
}

#[test]
fn graph_evaluates_requested_upstream_times() {
	common::with_host(|| {
		if !scan() {
			return;
		}
		let marker = marker_path("graph");
		let _ = fs::remove_file(&marker);
		unsafe { env::set_var(MARKER_ENV, &marker) };
		let project = quercus_node::project::Project::new();
		let (root, instance_id) = {
			let mut guard = project.lock().unwrap();
			let graph = &mut guard.graph;
			let source = graph.add_node(NodeCore::new(), Box::new(TimeSource));
			let instance = Host::global()
				.create_instance(TEMPORAL_PLUGIN, None)
				.unwrap();
			let instance_id = node_factory::register_instance(instance);
			let mut core = NodeCore::new();
			core.add_input(Input::new("Source", ValueType::Texture, NodeValue::None));
			core.effect_input = "Source".into();
			let root = graph.add_node(
				core,
				Box::new(PluginNode::new(
					PluginInstanceHandle(instance_id),
					"Temporal".into(),
					TEMPORAL_PLUGIN.into(),
					String::new(),
					"Filter".into(),
				)),
			);
			graph.connect(source, root, "Source", -1).unwrap();
			(root, instance_id)
		};
		let mut hooks = eval::RenderEvalHooks::new();
		hooks.project.frame_rate = 30.;
		hooks.clip_interval = Some([0., 2.]);
		let table = quercus_node::traverser::Traverser::new()
			.evaluate(
				&project.lock().unwrap().graph,
				&quercus_node::traverser::EvalRequest::new(root, Rational::new(1, 1)),
				&mut hooks,
			)
			.expect("graph temporal evaluation");
		let NodeValue::Texture(handle) = table.get(ValueType::Texture).unwrap() else {
			panic!("missing graph output")
		};
		let texture = unsafe { quercus_node::handle::get_checked::<Texture>(handle) }
			.cloned()
			.unwrap();
		assert_eq!(first_pixel(&texture), [0.625, 0.625, 0.625, 1.0]);
		let log = fs::read_to_string(&marker).unwrap();
		assert!(log.contains("getFramesNeeded 29 31"));
		assert!(log.contains("render 0.25 0.75"));
		// Two stacked filters need five unique source samples, not nine.
		let second = {
			let mut guard = project.lock().unwrap();
			let graph = &mut guard.graph;
			let mut core = NodeCore::new();
			core.add_input(Input::new("Source", ValueType::Texture, NodeValue::None));
			core.effect_input = "Source".into();
			let second = graph.add_node(
				core,
				Box::new(PluginNode::new(
					PluginInstanceHandle(instance_id),
					"Temporal".into(),
					TEMPORAL_PLUGIN.into(),
					String::new(),
					"Filter".into(),
				)),
			);
			graph.connect(root, second, "Source", -1).unwrap();
			second
		};
		PULLS.store(0, std::sync::atomic::Ordering::Relaxed);
		let stacked = quercus_node::traverser::Traverser::new()
			.evaluate(
				&project.lock().unwrap().graph,
				&quercus_node::traverser::EvalRequest::new(second, Rational::new(1, 1)),
				&mut hooks,
			)
			.unwrap();
		assert_eq!(PULLS.load(std::sync::atomic::Ordering::Relaxed), 5);
		let NodeValue::Texture(handle) = stacked.get(ValueType::Texture).unwrap() else {
			panic!("missing stacked output")
		};
		let output = unsafe { quercus_node::handle::get_checked::<Texture>(handle) }.unwrap();
		assert_eq!(first_pixel(output), [0.75, 0.75, 0.75, 1.]);
		node_factory::unregister_instance(instance_id);
		Host::global().shutdown();
		unsafe { env::remove_var(MARKER_ENV) };
		let _ = fs::remove_file(marker);
	});
}

#[test]
fn retimer_maps_fractional_offsets_and_reverse_keys_in_project_frames() {
	use quercus_node::keyframe::{Interpolation, Keyframe, KeyframeTrack};
	use quercus_ofx_plugin::{node, property::Value};
	common::with_host(|| {
		if !scan() {
			return;
		}
		let (context, inst) = Host::global()
			.create_instance_preferred("org.quercus.test-plugin.retimer")
			.unwrap();
		assert_eq!(context, "OfxImageEffectContextRetimer");
		let source = inst
			.value
			.clips
			.iter()
			.find(|c| c.name == "Source")
			.unwrap();
		let mut job = direct_job(1.);
		job.metadata.sources.insert(
			"Source".into(),
			eval::SourceMetadata {
				pixel_aspect: None,
				frame_rate: 48.,
				duration_seconds: 3.,
				channels: 4,
				pixel_format: 4,
			},
		);
		for rate in [30., 24.] {
			job.project.frame_rate = rate;
			job.values = vec![("SourceTime".into(), node::Value::float(rate - 1.5))];
			job.temporal_inputs = vec![
				("Source".into(), (rate - 2.) / rate, solid(0., 0.25)),
				("Source".into(), (rate - 1.) / rate, solid(0., 0.75)),
			];
			assert_eq!(
				first_pixel(&render_driver::render_frame(&inst.value, &job).unwrap().0),
				[0.5, 0.5, 0.5, 1.]
			);
			let planned = inst.value.get_frames_needed(1., rate).unwrap();
			assert_eq!(
				(planned[0].1[0].min, planned[0].1[0].max),
				(rate - 2., rate - 1.)
			);
			for (prop, index, expected) in [
				("OfxImageEffectPropFrameRate", 0, rate),
				("OfxImageEffectPropUnmappedFrameRate", 0, 48.),
				("OfxImageEffectPropFrameRange", 0, 0.),
				("OfxImageEffectPropFrameRange", 1, rate * 2. - 1.),
				("OfxImageEffectPropUnmappedFrameRange", 1, 143.),
			] {
				assert!(
					matches!(source.props.get(prop,index),Some(Value::Double(v)) if v==expected),
					"{prop}"
				);
			}
			job.temporal_inputs.pop();
			assert!(render_driver::render_frame(&inst.value, &job).is_err());
		}
		let mut track = KeyframeTrack::default();
		for (t, val) in [(0, 24.), (1, 0.)] {
			track.set_key(Keyframe {
				time: Rational::new(t, 1),
				value: NodeValue::Float(val),
				interpolation: Interpolation::Linear,
				bezier_in: (0., 0.),
				bezier_out: (0., 0.),
			});
		}
		job.animations = vec![("SourceTime".into(), track)];
		for t in [0., 0.25, 0.75, 1., 0.] {
			job.time = t;
			job.temporal_inputs = vec![("Source".into(), 1. - t, solid(1. - t, (1. - t) as f32))];
			assert_eq!(
				first_pixel(&render_driver::render_frame(&inst.value, &job).unwrap().0)[0],
				(1. - t) as f32
			);
		}
		inst.value
			.props
			.set_one("OfxImageEffectInstancePropSequentialRender", Value::Int(1));
		let range = quercus_ofx_plugin::instance::OfxRangeD {
			min: 0.,
			max: 1. / 24.,
		};
		render_driver::begin_sequence(&inst.value, range, None).unwrap();
		for i in 0..=1 {
			job.time = i as f64 / 24.;
			let t = 1. - job.time;
			job.temporal_inputs = vec![("Source".into(), t, solid(t, t as f32))];
			assert_eq!(
				first_pixel(&render_driver::render_frame(&inst.value, &job).unwrap().0)[0],
				t as f32
			);
		}
		render_driver::end_sequence(&inst.value, range, None).unwrap();
	});
}

#[test]
fn retimer_graph_pulls_both_interpolation_samples() {
	common::with_host(|| {
		if !scan() {
			return;
		}
		node_factory::register_plugin_nodes();
		let (mut core, behavior) = quercus_node::factory::Factory::global()
			.create_any("org.quercus.test-plugin.retimer")
			.unwrap();
		core.set_standard_value("SourceTime", -1, NodeValue::Float(29.5));
		let mut graph = quercus_node::graph::Graph::new();
		let source = graph.add_node(NodeCore::new(), Box::new(TimeSource));
		let output = graph.add_node(core, behavior);
		graph.connect(source, output, "Source", -1).unwrap();
		let mut hooks = eval::RenderEvalHooks::new();
		hooks.project.frame_rate = 30.;
		hooks.clip_interval = Some([0., 2.]);
		let table = quercus_node::traverser::Traverser::new()
			.evaluate(
				&graph,
				&quercus_node::traverser::EvalRequest::new(output, Rational::new(1, 1)),
				&mut hooks,
			)
			.unwrap();
		let NodeValue::Texture(handle) = table.get(ValueType::Texture).unwrap() else {
			panic!("missing retimed output")
		};
		let texture = unsafe { quercus_node::handle::get_checked::<Texture>(handle) }.unwrap();
		assert_eq!(first_pixel(texture), [0.375, 0.375, 0.375, 1.]);
	});
}
