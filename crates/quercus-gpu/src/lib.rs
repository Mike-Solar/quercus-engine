//! Portable WGSL compute compiler. Group zero and slot 30 (Metal sizes)
//! are reserved by the composition ABI. No device or driver is needed.
use naga::{
	back::{hlsl, msl, spv},
	valid,
	ShaderStage::Compute,
};
#[derive(Clone, Copy, Debug)]
pub enum Target {
	Vulkan,
	Metal,
	Dx12,
}

pub struct Artifact {
	pub entry: String,
	pub code: Vec<u8>,
	pub workgroup: [u32; 3],
	pub bindings: Vec<u32>,
}

pub fn compile(source: &str, name: &str, target: Target) -> Result<Artifact, String> {
	let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
	let info = valid::Validator::new(
		valid::ValidationFlags::all(),
		valid::Capabilities::default(),
	)
	.validate(&module)
	.map_err(|e| e.emit_to_string(source))?;
	let (index, ep) = module
		.entry_points
		.iter()
		.enumerate()
		.find(|(_, e)| e.name == name && e.stage == Compute)
		.ok_or("missing compute entry")?;
	let mut bindings = Vec::new();
	let mut metal = msl::EntryPointResources {
		sizes_buffer: Some(30),
		..Default::default()
	};
	let mut dx = hlsl::Options {
		fake_missing_bindings: false,
		..Default::default()
	};
	for (handle, var) in module.global_variables.iter() {
		let Some(b) = var.binding else { continue };
		if !info.get_entry_point(index)[handle].is_empty() {
			bindings.push(b.binding);
		}
		if b.group != 0 || b.binding >= 30 {
			return Err("expected group 0, bindings 0..29".into());
		}
		let slot = b.binding as u8;
		let mut map = msl::BindTarget::default();
		match module.types[var.ty].inner {
			naga::TypeInner::Image { .. } => map.texture = Some(slot),
			naga::TypeInner::Sampler { .. } => {
				return Err("sampler not part of composition ABI".into())
			}
			_ => map.buffer = Some(slot),
		}
		map.mutable = matches!(var.space,naga::AddressSpace::Storage{access} if access.contains(naga::StorageAccess::STORE));
		metal.resources.insert(b, map);
		dx.binding_map.insert(
			b,
			hlsl::BindTarget {
				register: b.binding,
				..Default::default()
			},
		);
	}
	bindings.sort_unstable();
	let entry_point = Some((Compute, name.into()));
	let (entry, code) = match target {
		Target::Vulkan => {
			use naga::proc::BoundsCheckPolicy::ReadZeroSkipWrite;
			let mut opts = spv::Options::default();
			opts.bounds_check_policies.buffer = ReadZeroSkipWrite;
			opts.bounds_check_policies.index = ReadZeroSkipWrite;
			opts.bounds_check_policies.image_load = ReadZeroSkipWrite;
			let words = spv::write_vec(
				&module,
				&info,
				&opts,
				Some(&spv::PipelineOptions {
					shader_stage: Compute,
					entry_point: name.into(),
				}),
			)
			.map_err(|e| e.to_string())?;
			(
				name.into(),
				words.into_iter().flat_map(u32::to_le_bytes).collect(),
			)
		}
		Target::Metal => {
			let opts = msl::Options {
				lang_version: (2, 3),
				fake_missing_bindings: false,
				per_entry_point_map: [(name.into(), metal)].into(),
				..Default::default()
			};
			let (text, meta) = msl::write_string(
				&module,
				&info,
				&opts,
				&msl::PipelineOptions {
					entry_point,
					..Default::default()
				},
			)
			.map_err(|e| e.to_string())?;
			let entry = meta
				.entry_point_names
				.into_iter()
				.next()
				.ok_or("missing Metal entry")?
				.map_err(|e| e.to_string())?;
			(entry, text.into_bytes())
		}
		Target::Dx12 => {
			let mut text = String::new();
			let meta = hlsl::Writer::new(&mut text, &dx, &hlsl::PipelineOptions { entry_point })
				.write(&module, &info, None)
				.map_err(|e| e.to_string())?;
			let entry = meta
				.entry_point_names
				.into_iter()
				.next()
				.ok_or("missing HLSL entry")?
				.map_err(|e| e.to_string())?;
			(entry, text.into_bytes())
		}
	};
	Ok(Artifact {
		entry,
		code,
		workgroup: ep.workgroup_size,
		bindings,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	const BRIDGE: &str = include_str!("../shaders/bridge.wgsl");
	const MAIN: &str = include_str!("../shaders/composite.wgsl");
	#[test]
	fn production_shaders() {
		for (source, entry, slots) in [
			(MAIN, "main", &[0, 1, 2, 3][..]),
			(BRIDGE, "pack", &[0, 1]),
			(BRIDGE, "unpack", &[0, 2]),
		] {
			for target in [Target::Vulkan, Target::Metal, Target::Dx12] {
				let a = compile(source, entry, target).unwrap();
				assert_eq!(a.workgroup, [8, 8, 1]);
				assert_eq!(a.bindings, slots);
				match target {
					Target::Vulkan => assert!(a.code.starts_with(&0x07230203u32.to_le_bytes())),
					_ => assert!(String::from_utf8(a.code)
						.unwrap()
						.contains(&format!("{}(", a.entry))),
				}
			}
		}
	}
	#[test]
	fn reject_invalid_inputs() {
		assert!(compile("no", "main", Target::Metal).is_err());
		assert!(compile(BRIDGE, "main", Target::Vulkan).is_err());
	}
}
