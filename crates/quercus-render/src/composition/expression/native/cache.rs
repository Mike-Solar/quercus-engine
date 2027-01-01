//! Reuse relocatable ORC objects within one Linux login. No project path,
//! project metadata or environment variable may redirect executable storage.
use super::{c_char, Ptr};
use sha2::{Digest, Sha256};
use std::{
	fs,
	io::{Read, Write},
	os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
	path::PathBuf,
};
const LIMIT: usize = 128 * 1024;
pub(super) struct Cache {
	path: PathBuf,
	key: [u8; 32],
	start: unsafe extern "C" fn(Ptr) -> *const c_char,
	size: unsafe extern "C" fn(Ptr) -> usize,
}
fn private(m: &fs::Metadata) -> bool {
	m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0
}
impl Cache {
	pub fn new(
		body: &str,
		cpu: &[u8],
		start: unsafe extern "C" fn(Ptr) -> *const c_char,
		size: unsafe extern "C" fn(Ptr) -> usize,
	) -> Option<Box<Self>> {
		let uid = unsafe { libc::geteuid() };
		let runtime = PathBuf::from(format!("/run/user/{uid}"));
		let m = fs::symlink_metadata(&runtime).ok()?;
		if !m.is_dir() || !private(&m) {
			return None;
		}
		let dir = runtime.join("quercus-orc-v1");
		let _ = fs::DirBuilder::new().mode(0o700).create(&dir);
		let m = fs::symlink_metadata(&dir).ok()?;
		if !m.is_dir() || !private(&m) {
			return None;
		}
		let mut hash = Sha256::new();
		hash.update(b"llvm23-scalar-v1");
		hash.update(std::env::consts::ARCH);
		hash.update(cpu);
		hash.update(body.as_bytes());
		let digest = hash.finalize();
		let path = dir.join(format!("{digest:x}.o"));
		Some(Box::new(Self {
			path,
			key: digest.into(),
			start,
			size,
		}))
	}
	fn checksum(&self, data: &[u8]) -> [u8; 32] {
		Sha256::new()
			.chain_update(self.key)
			.chain_update(data)
			.finalize()
			.into()
	}
	pub fn read(&self) -> Option<Vec<u8>> {
		let file = fs::OpenOptions::new()
			.read(true)
			.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
			.open(&self.path)
			.ok()?;
		let m = file.metadata().ok()?;
		if !m.is_file() || !private(&m) || m.nlink() != 1 {
			return None;
		}
		let mut data = Vec::new();
		file.take((LIMIT + 33) as u64).read_to_end(&mut data).ok()?;
		if !(36..=LIMIT + 32).contains(&data.len())
			|| !data[32..].starts_with(b"\x7fELF")
			|| data[..32] != self.checksum(&data[32..])
		{
			return None;
		}
		Some(data.split_off(32))
	}
	fn save(&self, data: &[u8]) {
		if self
			.path
			.parent()
			.and_then(|p| p.read_dir().ok())
			.is_none_or(|dir| dir.take(513).count() > 512)
		{
			return;
		}
		let temp = self
			.path
			.with_extension(format!("{}.tmp", std::process::id()));
		let Ok(mut f) = fs::OpenOptions::new()
			.write(true)
			.create_new(true)
			.mode(0o600)
			.open(&temp)
		else {
			return;
		};
		if f.write_all(&self.checksum(data))
			.and_then(|_| f.write_all(data))
			.and_then(|_| fs::rename(&temp, &self.path))
			.is_err()
		{
			let _ = fs::remove_file(temp);
		}
	}
}
// LLVM borrows the object during this callback. Copy it before returning
// without transferring ownership or changing the buffer in place.
pub(super) unsafe extern "C" fn capture(ctx: Ptr, object: *mut Ptr) -> Ptr {
	let _ = std::panic::catch_unwind(|| unsafe {
		let cache = &*ctx.cast::<Cache>();
		let len = (cache.size)(*object);
		if (1..=LIMIT).contains(&len) {
			let src = (cache.start)(*object).cast::<u8>();
			cache.save(std::slice::from_raw_parts(src, len));
		}
	});
	std::ptr::null_mut()
}
