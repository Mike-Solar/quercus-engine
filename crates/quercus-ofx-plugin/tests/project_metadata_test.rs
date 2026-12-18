// Quercus Video Editor - Non-Linear Video Editor
// Copyright (C) 2026 Quercus Team
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.

//! Project/composition metadata: creation-time properties, per-job overrides,
//! GetTimeDomain, real graph rendering and transition/clip durations.

use quercus_core::texture::Texture;
use quercus_core::{PixelFormat, Rational};
use quercus_node::input::Input;
use quercus_node::node::NodeBehavior;
use quercus_node::node::NodeCore;
use quercus_node::nodes::plugin::{PluginInstanceHandle, PluginNode};
use quercus_node::value::{NodeValue, ValueType, VideoParams};
use quercus_ofx_plugin::host::{self, Host};
use quercus_ofx_plugin::node_factory;
use quercus_ofx_plugin::render_driver;
use quercus_render::eval::{self, ProjectMetadata};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;

mod common;

const GENERATOR: &str = "org.quercus.test-plugin.metadata.generator";
const TRANSITION: &str = "org.quercus.test-plugin.metadata.transition";
const MARKER_ENV: &str = "QUERCUS_TEST_PLUGIN_METADATA_MARKER";

fn scan() -> bool {
	let Some(dir) = common::test_plugin_scan_dir() else {
		common::skip("minimal test plugin not built");
		return false;
	};
	node_factory::install_render_executor();
	Host::global().cache.scan_path(&dir).is_ok()
}

fn marker_path(tag: &str) -> PathBuf {
	env::temp_dir().join(format!("quercus-metadata-{}-{tag}.log", process::id()))
}

fn metadata_a() -> ProjectMetadata {
	ProjectMetadata {
		render_size: None,
		draft: false,
		width: 1920.0,
		height: 1080.0,
		offset_x: 5.0,
		offset_y: 6.0,
		extent_width: 1920.0,
		extent_height: 1080.0,
		pixel_aspect_ratio: 1.0,
		frame_rate: 24.0,
		effect_duration: 4.0,
		interactive: false,
	}
}

fn metadata_b() -> ProjectMetadata {
	ProjectMetadata {
		render_size: None,
		draft: false,
		width: 3840.0,
		height: 2160.0,
		offset_x: 10.0,
		offset_y: 20.0,
		extent_width: 3840.0,
		extent_height: 2160.0,
		pixel_aspect_ratio: 1.5,
		frame_rate: 25.0,
		effect_duration: 8.0,
		interactive: true,
	}
}

fn render_metadata(
	instance: &quercus_ofx_plugin::handle::RefBox<quercus_ofx_plugin::instance::Instance>,
	project: ProjectMetadata,
) -> Texture {
	let dst = eval::generate_frame(Rational::new(3, 1), (2, 2), PixelFormat::F32).unwrap();
	let src = eval::generate_frame(Rational::new(3, 1), (2, 2), PixelFormat::F32).unwrap();
	let job = render_driver::RenderJob {
		time: 3.0,
		dst: Texture::wrap_frame(dst),
		src: Some(Texture::wrap_frame(src)),
		effect_input_id: Some("Source".into()),
		project,
		interactive: project.interactive,
		..Default::default()
	};
	render_driver::render_frame(&instance.value, &job)
		.expect("metadata render")
		.0
}

fn first_two_pixels(texture: &Texture) -> ([f32; 4], [f32; 4]) {
	let frame = texture.to_frame().unwrap();
	let mut first = [0.0; 4];
	let mut second = [0.0; 4];
	for (index, value) in first.iter_mut().enumerate() {
		*value = f32::from_le_bytes(frame.data[index * 4..index * 4 + 4].try_into().unwrap());
	}
	for (index, value) in second.iter_mut().enumerate() {
		*value = f32::from_le_bytes(
			frame.data[16 + index * 4..20 + index * 4]
				.try_into()
				.unwrap(),
		);
	}
	(first, second)
}

fn assert_close(actual: [f32; 4], expected: [f32; 4]) {
	for (actual, expected) in actual.into_iter().zip(expected) {
		assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
	}
}

#[test]
fn creation_and_render_use_two_real_project_formats() {
	common::with_host(|| {
		if !scan() {
			return;
		}
		let marker = marker_path("formats");
		let _ = fs::remove_file(&marker);
		unsafe { env::set_var(MARKER_ENV, &marker) };

		for (tag, metadata, expected_first, expected_second) in [
			(
				"hd",
				metadata_a(),
				[0.5, 0.5, 0.96, 2.0 / 3.0],
				[12., 0.0, 0.5, 0.3],
			),
			(
				"uhd",
				metadata_b(),
				[1.0, 1.0, 1.0, 1.0],
				[25., 1.0, 1.0, 1.0],
			),
		] {
			host::set_project_metadata(metadata);
			let instance = Host::global()
				.create_instance(GENERATOR, Some("OfxImageEffectContextGenerator"))
				.expect("metadata generator");
			let output = render_metadata(&instance, metadata);
			let (first, second) = first_two_pixels(&output);
			assert_close(first, expected_first);
			assert_close(second, expected_second);
			drop(instance);

			let log = fs::read_to_string(&marker).expect("metadata marker");
			let creation = log
				.lines()
				.find(|line| line.starts_with("create "))
				.expect("creation metadata");
			assert!(creation.contains(&format!("size={},{}", metadata.width, metadata.height)));
			assert!(creation.contains(&format!(
				"par={} fps={}",
				metadata.pixel_aspect_ratio, metadata.frame_rate
			)));
			assert!(creation.contains(&format!(
				"duration={}",
				metadata.effect_duration * metadata.frame_rate
			)));
			assert!(creation.contains(&format!("interactive={}", i32::from(metadata.interactive))));
			let preferences = log
				.lines()
				.find(|line| line.starts_with("preferences "))
				.expect("clip preferences metadata");
			let expected = format!(
				"duration={}",
				metadata.effect_duration * metadata.frame_rate
			);
			assert!(preferences.contains(&expected));
			assert!(log
				.lines()
				.any(|line| line.starts_with("render ") && line.contains(&expected)));
			assert!(!log.contains("timeDomain"));
			let _ = tag;
			let _ = fs::remove_file(&marker);
		}
		Host::global().shutdown();
		unsafe { env::remove_var(MARKER_ENV) };
	});
}

#[test]
fn transition_context_uses_project_duration_when_time_domain_defaults() {
	common::with_host(|| {
		if !scan() {
			return;
		}
		let marker = marker_path("transition");
		let _ = fs::remove_file(&marker);
		unsafe { env::set_var(MARKER_ENV, &marker) };
		host::set_project_metadata(metadata_b());
		let instance = Host::global()
			.create_instance(TRANSITION, Some("OfxImageEffectContextTransition"))
			.expect("metadata transition");
		let output = render_metadata(&instance, metadata_b());
		let (_, second) = first_two_pixels(&output);
		assert_close(second, [25.0, 1.0, 1.0, 1.0]);
		let log = fs::read_to_string(&marker).expect("transition marker");
		assert!(!log.contains("timeDomain"));
		assert!(log.contains("render size=3840,2160"));
		assert!(log.contains("duration=200"));
		drop(instance);
		Host::global().shutdown();
		unsafe { env::remove_var(MARKER_ENV) };
	});
}

struct ConstSource;

impl NodeBehavior for ConstSource {
	fn name(&self) -> &str {
		"ConstSource"
	}

	fn type_id(&self) -> &str {
		"test.const-source"
	}

	fn duplicate(&self, _core: &NodeCore) -> Option<Box<dyn NodeBehavior>> {
		Some(Box::new(ConstSource))
	}

	fn value(
		&self,
		_core: &NodeCore,
		_inputs: &quercus_node::value::NodeValueRow,
		time: Rational,
		table: &mut quercus_node::value::NodeValueTable,
	) {
		let frame = eval::generate_frame(time, (2, 2), PixelFormat::F32).unwrap();
		table.push(
			ValueType::Texture,
			NodeValue::Texture(quercus_node::handle::make_owned(Texture::wrap_frame(frame))),
			None,
		);
	}
}

#[test]
fn graph_render_uses_sequence_metadata_interactive_and_clip_duration() {
	common::with_host(|| {
		if !scan() {
			return;
		}
		let marker = marker_path("graph");
		let _ = fs::remove_file(&marker);
		unsafe { env::set_var(MARKER_ENV, &marker) };
		let project = quercus_node::project::Project::new();
		let (sequence, instance_id) = {
			let mut guard = project.lock().unwrap();
			let graph = &mut guard.graph;
			let (score, mut sequence_behavior) = quercus_node::sequence::SequenceBehavior::create();
			{
				let behavior = sequence_behavior
					.as_any_mut()
					.unwrap()
					.downcast_mut::<quercus_node::sequence::SequenceBehavior>()
					.unwrap();
				behavior.video_params = vec![VideoParams {
					width: 3840,
					height: 2160,
					frame_rate: Rational::new(25, 1),
					pixel_format: PixelFormat::F32 as i32,
					channels: 4,
					interlaced: false,
					pixel_aspect_ratio: Rational::new(3, 2),
					offset_x: 10.0,
					offset_y: 20.0,
				}];
				behavior.last_length = Rational::new(12, 1);
			}
			let sequence = graph.add_node(score, sequence_behavior);
			let (tlcore, mut track_list) = quercus_node::track::TrackListBehavior::create();
			{
				let behavior = track_list
					.as_any_mut()
					.unwrap()
					.downcast_mut::<quercus_node::track::TrackListBehavior>()
					.unwrap();
				behavior.kind = quercus_node::track::TrackType::Video;
				behavior.sequence = Some(sequence);
			}
			let track_list_id = graph.add_node(tlcore, track_list);
			graph
				.get_mut(sequence)
				.unwrap()
				.behavior
				.as_any_mut()
				.unwrap()
				.downcast_mut::<quercus_node::sequence::SequenceBehavior>()
				.unwrap()
				.track_lists
				.push(track_list_id);

			let source = graph.add_node(NodeCore::new(), Box::new(ConstSource));
			let instance = Host::global()
				.create_instance(TRANSITION, Some("OfxImageEffectContextTransition"))
				.expect("graph metadata transition");
			let instance_id = node_factory::register_instance(instance);
			let mut plugin_core = NodeCore::new();
			plugin_core.add_input(Input::new("Source", ValueType::Texture, NodeValue::None));
			plugin_core.effect_input = "Source".into();
			let plugin = graph.add_node(
				plugin_core,
				Box::new(PluginNode::new(
					PluginInstanceHandle(instance_id),
					"Metadata Transition".into(),
					TRANSITION.into(),
					String::new(),
					"Transition".into(),
				)),
			);
			graph.connect(source, plugin, "Source", -1).unwrap();
			let (ccore, cbehavior) = quercus_node::block::clip_create();
			let clip = graph.add_node(ccore, cbehavior);
			graph
				.connect(
					plugin,
					clip,
					quercus_node::block::clip_input::TEXTURE_INPUT,
					-1,
				)
				.unwrap();
			graph
				.get_mut(clip)
				.unwrap()
				.behavior
				.as_any_mut()
				.unwrap()
				.downcast_mut::<quercus_node::block::ClipBlockBehavior>()
				.unwrap()
				.core
				.range = quercus_core::TimeRange::new(Rational::new(2, 1), Rational::new(6, 1));

			let (tcore, mut track) = quercus_node::track::TrackBehavior::create();
			{
				let behavior = track
					.as_any_mut()
					.unwrap()
					.downcast_mut::<quercus_node::track::TrackBehavior>()
					.unwrap();
				behavior.kind = quercus_node::track::TrackType::Video;
				behavior.track_list = Some(track_list_id);
				behavior.blocks.push(clip);
			}
			let track_id = graph.add_node(tcore, track);
			graph
				.get_mut(track_list_id)
				.unwrap()
				.behavior
				.as_any_mut()
				.unwrap()
				.downcast_mut::<quercus_node::track::TrackListBehavior>()
				.unwrap()
				.tracks
				.push(track_id);
			(sequence, instance_id)
		};

		let output = eval::render_graph_frame_with_interactive(
			&project,
			sequence,
			Rational::new(3, 1),
			(2, 2),
			PixelFormat::F32,
			true,
		)
		.expect("graph metadata render");
		let (first, second) = first_two_pixels(&output);
		assert_close(first, [1.5, 1.0, 1.0, 1.0]);
		assert_close(second, [12.5, 1.0, 1.0, 1.0]);
		let log = fs::read_to_string(&marker).expect("graph metadata marker");
		let render = log
			.lines()
			.find(|line| line.starts_with("render "))
			.expect("graph render metadata");
		assert!(render.contains("size=5760,2160"));
		assert!(render.contains("offset=10,20"));
		assert!(render.contains("extent=5760,2160"));
		assert!(render.contains("par=1.5 fps=25 duration=100 interactive=1"));

		node_factory::unregister_instance(instance_id);
		Host::global().shutdown();
		unsafe { env::remove_var(MARKER_ENV) };
	});
}

#[test]
fn graph_generator_without_input_uses_native_project_and_proxy_target() {
	common::with_host(|| {
		if !scan() {
			return;
		}
		let instance = Host::global()
			.create_instance(GENERATOR, Some("OfxImageEffectContextGenerator"))
			.unwrap();
		let id = node_factory::register_instance(instance);
		let project = quercus_node::project::Project::new();
		let graph = &mut project.lock().unwrap().graph;
		let root = graph.add_node(
			NodeCore::new(),
			Box::new(PluginNode::new(
				PluginInstanceHandle(id),
				"Metadata".into(),
				GENERATOR.into(),
				String::new(),
				"Generator".into(),
			)),
		);
		let mut hooks = eval::RenderEvalHooks::new();
		hooks.project = metadata_b();
		hooks.project.render_size = Some((2, 2));
		let table = quercus_node::traverser::Traverser::new()
			.evaluate(
				graph,
				&quercus_node::traverser::EvalRequest::new(root, Rational::new(3, 25)),
				&mut hooks,
			)
			.unwrap();
		let NodeValue::Texture(handle) = table.get(ValueType::Texture).unwrap() else {
			panic!("generator missing output")
		};
		let texture = unsafe { quercus_node::handle::get_checked::<Texture>(handle) }.unwrap();
		assert_eq!(texture.size(), (2, 2));
		let (first, second) = first_two_pixels(texture);
		assert_close(first, [1., 1., 1., 1.]);
		assert_close(second, [25., 1., 1., 1.]);
		node_factory::unregister_instance(id);
		Host::global().shutdown();
	});
}

#[test]
fn general_domain_override_and_default_do_not_leak_between_renders() {
	common::with_host(|| {
		if !scan() {
			return;
		}
		let marker = marker_path("general");
		let _ = fs::remove_file(&marker);
		unsafe { env::set_var(MARKER_ENV, &marker) };
		let instance = Host::global()
			.create_instance(
				"org.quercus.test-plugin.metadata.general",
				Some("OfxImageEffectContextGeneral"),
			)
			.unwrap();
		for (project, min, max) in [(metadata_b(), 2., 6.), (metadata_a(), 0., 96.)] {
			let output = render_metadata(&instance, project);
			let range = instance
				.value
				.clips
				.iter()
				.find(|c| c.name == "Output")
				.unwrap()
				.frame_range()
				.unwrap();
			// The default job has no interval, so only its current sample is available.
			let sample = 3.0 * project.frame_rate;
			let expected = if project.interactive {
				(min, max)
			} else {
				(sample, sample)
			};
			assert_eq!((range.min, range.max), expected);
			let (_, second) = first_two_pixels(&output);
			assert_eq!(second[0], ((max - min) / 8.) as f32);
			for (index, value) in [min, max].into_iter().enumerate() {
				assert!(
					matches!(instance.value.props.get("OfxImageEffectPropFrameRange",index),Some(quercus_ofx_plugin::property::Value::Double(d)) if d==value)
				);
			}
		}
		let log = fs::read_to_string(&marker).unwrap();
		assert_eq!(log.matches("timeDomain").count(), 2);
		assert!(log.find("timeDomain").unwrap() < log.find("preferences").unwrap());
		drop(instance);
		Host::global().shutdown();
		unsafe { env::remove_var(MARKER_ENV) };
	});
}
