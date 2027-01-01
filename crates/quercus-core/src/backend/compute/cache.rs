//! Linux Vulkan driver blobs are local to the user and adapter, never the
//! project or media cache. A cache miss must not prevent rendering.
use super::GpuContext;
use sha2::{Digest, Sha256};
use std::{
	env, fs,
	io::{Read, Write},
	os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
	path::PathBuf,
};
const MAX: usize = 16 * 1024 * 1024;
pub(super) struct DriverCache {
	path: PathBuf,
	pub pipeline: wgpu::PipelineCache,
	previous: Option<Vec<u8>>,
}
fn private(meta: &fs::Metadata) -> bool {
	// SAFETY: geteuid has no preconditions.
	meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}
fn read(path: &std::path::Path) -> Option<Vec<u8>> {
	let file = fs::OpenOptions::new()
		.read(true)
		.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
		.open(path)
		.ok()?;
	let meta = file.metadata().ok()?;
	if !meta.is_file() || !private(&meta) {
		return None;
	}
	let mut bytes = Vec::new();
	file.take((MAX + 33) as u64).read_to_end(&mut bytes).ok()?;
	if !(33..=MAX + 32).contains(&bytes.len()) || Sha256::digest(&bytes[32..])[..] != bytes[..32] {
		return None;
	}
	Some(bytes.split_off(32))
}
impl DriverCache {
	pub fn open(ctx: &GpuContext) -> Option<Self> {
		if !ctx
			.device
			.features()
			.contains(wgpu::Features::PIPELINE_CACHE)
		{
			return None;
		}
		let info = ctx._adapter.as_ref()?.get_info();
		let key = wgpu::util::pipeline_cache_key(&info)?;
		let root = env::var_os("XDG_CACHE_HOME")
			.map(PathBuf::from)
			.filter(|p| p.is_absolute())
			.or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".cache")))?;
		if !root.is_absolute() {
			return None;
		}
		let dir = root.join("quercus-pipelines");
		fs::DirBuilder::new()
			.recursive(true)
			.mode(0o700)
			.create(&dir)
			.ok()?;
		let meta = fs::symlink_metadata(&dir).ok()?;
		if !meta.is_dir() || !private(&meta) {
			return None;
		}
		let mut hash = Sha256::new();
		hash.update(info.driver.as_bytes());
		hash.update(info.driver_info.as_bytes());
		hash.update(include_bytes!(concat!(env!("OUT_DIR"), "/main.spv")));
		hash.update(include_bytes!(
			"../../../../quercus-gpu/shaders/bridge.wgsl"
		));
		hash.update([ctx
			.device
			.features()
			.contains(wgpu::Features::PASSTHROUGH_SHADERS) as u8]);
		let path = dir.join(format!("{key}-{:x}", hash.finalize()));
		let previous = read(&path);
		super::super::backend_diagnostic(format_args!(
			"driver pipeline cache: {}",
			if previous.is_some() { "loaded" } else { "cold" }
		));
		// SAFETY: the only writer to this private cache stores PipelineCache::get_data
		// for this adapter key. Reject corrupt, shared and symlinked entries above.
		let pipeline = unsafe {
			ctx.device
				.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
					label: Some("Composition"),
					data: previous.as_deref(),
					fallback: true,
				})
		};
		Some(Self {
			path,
			pipeline,
			previous,
		})
	}
	pub fn save(self) {
		let Some(bytes) = self.pipeline.get_data() else {
			return;
		};
		if bytes.is_empty() || bytes.len() > MAX || self.previous.as_ref() == Some(&bytes) {
			return;
		}
		let tmp = self
			.path
			.with_extension(format!("{}.tmp", std::process::id()));
		let Ok(mut file) = fs::OpenOptions::new()
			.create_new(true)
			.write(true)
			.mode(0o600)
			.open(&tmp)
		else {
			return;
		};
		if file
			.write_all(&Sha256::digest(&bytes))
			.and_then(|_| file.write_all(&bytes))
			.and_then(|_| fs::rename(&tmp, &self.path))
			.is_err()
		{
			let _ = fs::remove_file(tmp);
		}
	}
}
