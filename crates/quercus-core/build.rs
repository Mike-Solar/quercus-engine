// Built-ins only. Neither project data nor a writable runtime cache may supply
// unchecked shader binaries.
use quercus_gpu::{compile, Target};
use std::{env, fs, path::PathBuf};
fn main() {
	use quercus_gpu::Resource::*;
	let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
	for (file, entry, slots) in [
		(
			"composite",
			"main",
			&[(0, Read), (1, ReadWrite), (2, Read), (3, Uniform(128))][..],
		),
		("bridge", "pack", &[(0, ReadWrite), (1, Sampled2D)]),
		("bridge", "unpack", &[(0, ReadWrite), (2, WriteRgba32)]),
	] {
		let path = format!("../quercus-gpu/shaders/{file}.wgsl");
		println!("cargo:rerun-if-changed={path}");
		let source = fs::read_to_string(path).unwrap();
		for (target, ext) in [
			(Target::Vulkan, "spv"),
			(Target::Metal, "metal"),
			(Target::Dx12, "hlsl"),
		] {
			let a =
				compile(&source, entry, target).unwrap_or_else(|e| panic!("{entry} {ext}: {e}"));
			assert_eq!(a.workgroup, [8, 8, 1]);
			assert_eq!(a.bindings, slots);
			fs::write(out.join(format!("{entry}.{ext}")), a.code).unwrap();
			fs::write(out.join(format!("{entry}.{ext}.entry")), a.entry).unwrap();
		}
	}
}
