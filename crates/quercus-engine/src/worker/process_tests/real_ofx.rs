//! Opt-in third-party matrix. See docs/ofx-real-matrix.md.
use super::*;
use quercus_node::{
	keyframe::{Interpolation, Keyframe, KeyframeTrack},
	value::NodeValue,
};
use quercus_ofx_plugin::{
	host::Host,
	node,
	property::Value,
	render_driver::{RenderJob, render_frame},
	suites::{param, tag},
};

const INVERT: &str = "net.sf.openfx.Invert";
const BLUR: &str = "net.sf.cimg.CImgBlur";

fn image(red: f32, impulse: bool) -> Texture {
	let mut f = generate_frame(Rational::new(0, 1), (8, 8), PixelFormat::F32).unwrap();
	for (i, p) in f.data.chunks_exact_mut(16).enumerate() {
		let v = if impulse {
			[(i == 36) as u8 as f32, 0., 0., 1.]
		} else {
			[red, 0.2, 0.3, 1.]
		};
		for (c, x) in p.chunks_exact_mut(4).zip(v) {
			c.copy_from_slice(&x.to_le_bytes());
		}
	}
	Texture::wrap_frame(f)
}

fn check(a: f32, b: f32) {
	assert!((a - b).abs() <= 1e-5, "{a} vs {b}");
}

#[test]
#[ignore = "requires the pinned third-party Linux bundles and quercus-worker"]
fn third_party_ofx_v1() {
	let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
	let dir = Path::new("/usr/OFX/Plugins");
	for (name, hash) in [
		(
			"Misc",
			"33b6a9c0cc9cc6b85ef323111927468ae129aaf897a0114914c3743bf4e98d9e",
		),
		(
			"CImg",
			"e1f3a2b545cca24daa25cef546c522e5faca42211825f181fa91666035772686",
		),
	] {
		let output = std::process::Command::new("sha256sum")
			.arg(dir.join(format!(
				"{name}.ofx.bundle/Contents/Linux-x86-64/{name}.ofx"
			)))
			.output()
			.unwrap();
		assert!(
			output.status.success() && output.stdout.starts_with(hash.as_bytes()),
			"unexpected {name} binary"
		);
	}
	let metadata = quercus_render::eval::ProjectMetadata {
		width: 8.,
		height: 8.,
		extent_width: 8.,
		extent_height: 8.,
		frame_rate: 30.,
		..Default::default()
	};
	let host_api = Host::global();
	host_api.cache.scan_path(dir).unwrap();
	quercus_ofx_plugin::node_factory::register_plugin_nodes();
	let crop = quercus_ofx_plugin::host::with_project_metadata(metadata, || {
		host_api.create_instance_preferred("net.sf.openfx.CropPlugin")
	})
	.unwrap()
	.1;
	assert_eq!(crop.value.plugin.version, (1, 0));
	for extent in [1, 0, 1] {
		use quercus_ofx_plugin::param::{ChangeReason, ParamValue};
		crop.value
			.params
			.find("extent")
			.unwrap()
			.set_ofx(ParamValue::Choice(extent));
		crop.value
			.instance_changed(
				"extent",
				ChangeReason::UserEdited,
				0.,
				quercus_ofx_plugin::instance::RenderScale { x: 1., y: 1. },
			)
			.unwrap();
		let size = &crop.value.params.find("size").unwrap().props;
		assert!(matches!(size.get("OfxParamPropEnabled",0),Some(Value::Int(v)) if v==extent));
		assert!(matches!(size.get("OfxParamPropSecret",0),Some(Value::Int(v)) if v==1-extent));
	}
	drop(crop);
	let worker = host(worker_binary().unwrap(), dir, vec![], 3);
	for (id, key, version) in [(INVERT, "mix", (2, 0)), (BLUR, "size", (3, 0))] {
		let blur = id == BLUR;
		let inst = quercus_ofx_plugin::host::with_project_metadata(metadata, || {
			host_api.create_instance(id, Some("OfxImageEffectContextFilter"))
		})
		.unwrap();
		let fx = &inst.value;
		assert_eq!(fx.plugin.version, version);
		for backend in ["OpenGL", "Cuda", "Metal"] {
			eprintln!(
				"{id} {backend} {:?}",
				fx.plugin
					.descriptor
					.props
					.get(&format!("OfxImageEffectProp{backend}RenderSupported"), 0)
			);
		}
		let suite = param::suite_v1();
		let handle = tag::make(&fx.props, tag::INSTANCE);
		let parameter = |name: &str| {
			let mut ph = std::ptr::null_mut();
			let name = std::ffi::CString::new(name).unwrap();
			// SAFETY: instance outlives these suite calls and their typed handles.
			unsafe {
				assert_eq!(
					(suite.param_get_handle)(handle, name.as_ptr(), &mut ph, std::ptr::null_mut()),
					0
				);
			}
			ph
		};
		let ph = parameter(key);
		let mut track = KeyframeTrack::default();
		for i in 0..=1 {
			let t = i as f64;
			// SAFETY: size is Double2D and mix is Double on the pinned plugins.
			let value = unsafe {
				if blur {
					assert_eq!((suite.param_set_value_at_time)(ph, t, 4. * t, 2. * t), 0);
					NodeValue::Vec2([4. * t, 2. * t])
				} else {
					assert_eq!((suite.param_set_value_at_time)(ph, t, t), 0);
					NodeValue::Float(t)
				}
			};
			track.set_key(Keyframe {
				time: Rational::new(i, 1),
				value,
				interpolation: Interpolation::Linear,
				bezier_in: (0., 0.),
				bezier_out: (0., 0.),
			});
		}
		let (mut x, mut y) = (0_f64, 0_f64);
		// SAFETY: each result slot points to a live double.
		unsafe {
			let st = if blur {
				(suite.param_get_value_at_time)(ph, 0.5, &mut x, &mut y)
			} else {
				(suite.param_get_value_at_time)(ph, 0.5, &mut x)
			};
			assert_eq!(st, 0);
		}
		assert!((x - if blur { 2. } else { 0.5 }).abs() < 1e-8);
		if blur {
			assert!((y - 1.).abs() < 1e-8);
		}
		use quercus_node::{factory::Factory, project::Project, serializer};
		let project = Project::new();
		let (mut core, behavior) = Factory::global().create_any(id).unwrap();
		*core.keyframe_track_mut(key, -1) = track.clone();
		project.lock().unwrap().graph.add_node(core, behavior);
		let xml = serializer::save(&project.lock().unwrap()).unwrap();
		let reopened = serializer::load(&xml).unwrap();
		let restored = {
			let p = reopened.lock().unwrap();
			let entry = p
				.graph
				.node_ids()
				.into_iter()
				.filter_map(|i| p.graph.get(i))
				.find(|e| e.behavior.type_id() == id)
				.unwrap();
			entry.core.keyframe_track(key, -1).unwrap().clone()
		};
		for t in [0., 0.5, 1., 0.5, 0.] {
			assert_eq!(
				track.value_at(Rational::from_double(t)),
				restored.value_at(Rational::from_double(t))
			);
			let value = track.value_at(Rational::from_double(t)).unwrap();
			let mut values = vec![
				(key.to_string(), value),
				("NatronOfxParamProcessA".into(), NodeValue::Boolean(false)),
			];
			if blur {
				values.push(("boundary".into(), NodeValue::Combo(1)));
				values.push(("uniform".into(), NodeValue::Boolean(false)));
			}
			let animations = vec![(key.to_string(), track.clone())];
			for mask in if blur {
				vec![None, Some(1.)]
			} else {
				vec![
					None,
					Some(0.),
					Some(0.5),
					Some(1.),
					None,
					Some(0.5),
					Some(0.5),
				]
			} {
				let impulse = blur && mask.is_some();
				let src = image(0.1, impulse);
				let mut inputs = Vec::new();
				if let Some(m) = mask.filter(|_| !blur) {
					let mut f =
						generate_frame(Rational::new(0, 1), (8, 8), PixelFormat::F32).unwrap();
					for c in f.data.chunks_exact_mut(16) {
						c[12..].copy_from_slice(&f32::to_le_bytes(m));
					}
					inputs.push(("Mask".into(), Texture::wrap_frame(f)));
				}
				let job = RenderJob {
					project: metadata,
					time: t,
					dst: image(0., false),
					src: Some(src.clone()),
					effect_input_id: Some("Source".into()),
					inputs: inputs.clone(),
					animations: animations.clone(),
					values: values
						.iter()
						.map(|(k, v)| (k.clone(), node::Value::from_node_value(v).unwrap()))
						.collect(),
					..Default::default()
				};
				let local = render_frame(fx, &job).unwrap().0.to_frame().unwrap();
				let preview = render_frame(
					fx,
					&RenderJob {
						interactive: true,
						..job
					},
				)
				.unwrap()
				.0
				.to_frame()
				.unwrap();
				assert_eq!(local.data.len(), preview.data.len());
				for (a, b) in local.data.chunks_exact(4).zip(preview.data.chunks_exact(4)) {
					check(
						f32::from_le_bytes(a.try_into().unwrap()),
						f32::from_le_bytes(b.try_into().unwrap()),
					);
				}
				inputs.insert(0, ("Source".into(), src.clone()));
				let spec = JobSpec::Plugin {
					instance: if blur { 102 } else { 101 },
					type_id: id.into(),
					time: t,
					effect_input_id: Some("Source".into()),
					inputs,
					temporal_inputs: vec![],
					values: values.clone(),
					metadata: Default::default(),
					animations: vec![(key.into(), restored.clone())],
					project: metadata,
				};
				let other = worker.submit(&spec, &src).unwrap();
				assert_eq!(local.data.len(), other.data.len());
				assert_eq!(local.data.len(), 8 * 8 * 16);
				let mut red = vec![];
				for (i, (a, b)) in local
					.data
					.chunks_exact(4)
					.zip(other.data.chunks_exact(4))
					.enumerate()
				{
					let a = f32::from_le_bytes(a.try_into().unwrap());
					let b = f32::from_le_bytes(b.try_into().unwrap());
					check(a, b);
					let c = i % 4;
					if c == 0 {
						red.push(a);
					}
					if c == 3 {
						check(a, 1.);
					} else if !impulse {
						let v = [0.1, 0.2, 0.3][c];
						check(
							a,
							if blur {
								v
							} else {
								v + t as f32 * mask.unwrap_or(1.) * (1. - 2. * v)
							},
						);
					}
				}
				if impulse && t > 0. {
					assert!(red[36] < 1. && red[37] > 0., "{red:?}");
				}
			}
		}
	}
	worker.shutdown();
}
