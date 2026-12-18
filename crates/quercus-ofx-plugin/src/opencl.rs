//! Optional OpenCL 1.1 buffer backend. One in-order queue, context and bounded
//! program cache live for the process, like the host descriptor. Each image
//! owns one memory reference. No driver dependency at link time.
use crate::{
	error::{Error, Result},
	image::{Image, K_IMAGE_PROP_DATA},
	property::{PropertySet, Value},
	suites::status,
};
use libloading::Library;
use std::{
	ffi::{c_char, c_void, CStr},
	ptr::{null, null_mut},
	sync::{Mutex, OnceLock},
};
pub(crate) const SUPPORT: &str = "OfxImageEffectPropOpenCLRenderSupported";
pub(crate) const ENABLED: &str = "OfxImageEffectPropOpenCLEnabled";
pub(crate) const QUEUE: &str = "OfxImageEffectPropOpenCLCommandQueue";
type Handle = *mut c_void;
type Release = unsafe extern "system" fn(Handle) -> i32;
type Notify = Option<unsafe extern "system" fn(*const c_char, *const c_void, usize, Handle)>;
type Callback = Option<unsafe extern "system" fn(Handle, Handle)>;
struct Api {
	create: unsafe extern "system" fn(Handle, u64, usize, Handle, *mut i32) -> Handle,
	read: unsafe extern "system" fn(
		Handle,
		Handle,
		u32,
		usize,
		usize,
		Handle,
		u32,
		*const Handle,
		*mut Handle,
	) -> i32,
	release: Release,
	finish: Release,
	source: unsafe extern "system" fn(
		Handle,
		u32,
		*const *const c_char,
		*const usize,
		*mut i32,
	) -> Handle,
	build: unsafe extern "system" fn(
		Handle,
		u32,
		*const Handle,
		*const c_char,
		Callback,
		Handle,
	) -> i32,
	retain: Release,
	free: Release,
	_lib: Library,
}
pub(crate) struct Runtime {
	device_label: String,
	api: Api,
	context: Handle,
	queue: Handle,
	programs: Mutex<Vec<(Vec<u8>, Handle)>>,
}
// SAFETY: immutable platform handles, OpenCL 1.1 thread-safe calls and locked cache.
unsafe impl Send for Runtime {}
unsafe impl Sync for Runtime {}

fn probe() -> &'static std::result::Result<Runtime, &'static str> {
	static CL: OnceLock<std::result::Result<Runtime, &'static str>> = OnceLock::new();
	CL.get_or_init(|| {
		if std::env::var_os("QUERCUS_OFX_OPENCL").as_deref() != Some(std::ffi::OsStr::new("1")) {
			return Err("off (QUERCUS_OFX_OPENCL=1 to enable at startup)");
		}
		let mut reason = "requested, loader or required symbols unavailable";
		Runtime::load(&mut reason).ok_or(reason)
	})
}
pub(crate) fn runtime() -> Option<&'static Runtime> {
	probe().as_ref().ok()
}
pub(crate) fn status() -> &'static str {
	match probe() {
		Ok(rt) => &rt.device_label,
		Err(reason) => reason,
	}
}
impl Runtime {
	fn load(reason: &mut &'static str) -> Option<Self> {
		let name = if cfg!(windows) {
			"OpenCL.dll"
		} else if cfg!(target_os = "macos") {
			"/System/Library/Frameworks/OpenCL.framework/OpenCL"
		} else {
			"libOpenCL.so.1"
		};
		// SAFETY: standard OpenCL ABI. Resolve all functions before allocation,
		// keep the loader alive and release failed probe contexts immediately.
		unsafe {
			let lib = Library::new(name).ok()?;
			let platforms = *lib
				.get::<unsafe extern "system" fn(u32, *mut Handle, *mut u32) -> i32>(
					b"clGetPlatformIDs",
				)
				.ok()?;
			*reason = "requested, no usable GPU device or context";
			let mut ids = [null_mut(); 16];
			if platforms(ids.len() as u32, ids.as_mut_ptr(), null_mut()) != 0
				|| ids.iter().all(|p| p.is_null())
			{
				return None;
			}
			*reason = "requested, required symbols unavailable";
			let devices = *lib
				.get::<unsafe extern "system" fn(Handle, u64, u32, *mut Handle, *mut u32) -> i32>(
					b"clGetDeviceIDs",
				)
				.ok()?;
			let context = *lib
				.get::<unsafe extern "system" fn(
					*const isize,
					u32,
					*const Handle,
					Notify,
					Handle,
					*mut i32,
				) -> Handle>(b"clCreateContext")
				.ok()?;
			let queue = *lib
				.get::<unsafe extern "system" fn(Handle, Handle, u64, *mut i32) -> Handle>(
					b"clCreateCommandQueue",
				)
				.ok()?;
			let release = *lib.get::<Release>(b"clReleaseContext").ok()?;
			let api = Api {
				create: *lib.get(b"clCreateBuffer").ok()?,
				read: *lib.get(b"clEnqueueReadBuffer").ok()?,
				release: *lib.get(b"clReleaseMemObject").ok()?,
				finish: *lib.get(b"clFinish").ok()?,
				source: *lib.get(b"clCreateProgramWithSource").ok()?,
				build: *lib.get(b"clBuildProgram").ok()?,
				retain: *lib.get(b"clRetainProgram").ok()?,
				free: *lib.get(b"clReleaseProgram").ok()?,
				_lib: lib,
			};
			*reason = "requested, no usable GPU device or context";
			for platform in ids.into_iter().filter(|p| !p.is_null()) {
				let mut device = null_mut();
				if devices(platform, 4, 1, &mut device, null_mut()) != 0 {
					continue;
				}
				let properties = [0x1084, platform as isize, 0];
				let ctx = context(
					properties.as_ptr(),
					1,
					&device,
					None,
					null_mut(),
					null_mut(),
				);
				if ctx.is_null() {
					continue;
				}
				// A queue alone does not guarantee an online CL1.1 compiler.
				*reason = "requested, OpenCL 1.1 compiler probe failed";
				let kernel = c"__kernel void probe(__global int *v){v[0]=1;}";
				let p = (api.source)(ctx, 1, &kernel.as_ptr(), null(), null_mut());
				if p.is_null() {
					release(ctx);
					continue;
				}
				let ready =
					(api.build)(p, 0, null(), c"-cl-std=CL1.1".as_ptr(), None, null_mut()) == 0;
				(api.free)(p);
				if !ready {
					release(ctx);
					continue;
				}
				*reason = "requested, command queue unavailable";
				let q = queue(ctx, device, 0, null_mut());
				if !q.is_null() {
					let label = |key| {
						let mut buf = [0u8; 512];
						let Ok(info) =
							api._lib.get::<unsafe extern "system" fn(
								Handle,
								u32,
								usize,
								Handle,
								*mut usize,
							) -> i32>(b"clGetDeviceInfo")
						else {
							return "unknown".to_string();
						};
						if info(device, key, buf.len(), buf.as_mut_ptr().cast(), null_mut()) != 0 {
							return "unknown".to_string();
						}
						String::from_utf8_lossy(
							&buf[..buf.iter().position(|&v| v == 0).unwrap_or(buf.len())],
						)
						.into_owned()
					};
					return Some(Self {
						device_label: format!(
							"available on {} (driver {})",
							label(0x102b),
							label(0x102d)
						),
						api,
						context: ctx,
						queue: q,
						programs: Mutex::new(Vec::new()),
					});
				}
				release(ctx);
			}
			None
		}
	}
	pub(crate) fn queue(&self) -> Handle {
		self.queue
	}
	pub(crate) fn finish(&self) -> Result<()> {
		// SAFETY: process-owned queue.
		if unsafe { (self.api.finish)(self.queue) } == 0 {
			Ok(())
		} else {
			Err(Error::State)
		}
	}
	fn compile(&self, source: &CStr) -> Option<Handle> {
		let mut cache = self.programs.lock().unwrap_or_else(|e| e.into_inner());
		let key = source.to_bytes();
		// SAFETY: valid NUL-terminated source during creation. Cache and caller
		// receive separate references. Compiler runs synchronously.
		unsafe {
			let program = if let Some((_, p)) = cache.iter().find(|(s, _)| s == key) {
				*p
			} else {
				let p = (self.api.source)(self.context, 1, &source.as_ptr(), null(), null_mut());
				if p.is_null() {
					return None;
				}
				if (self.api.build)(p, 0, null(), c"-cl-std=CL1.1".as_ptr(), None, null_mut()) != 0
				{
					(self.api.free)(p);
					return None;
				}
				if key.len() > 1024 * 1024 {
					return Some(p);
				}
				if cache.len() >= 16 {
					(self.api.free)(cache.remove(0).1);
				}
				cache.push((key.to_vec(), p));
				p
			};
			((self.api.retain)(program) == 0).then_some(program)
		}
	}
}

#[repr(C)]
pub(crate) struct Suite {
	compile: unsafe extern "C" fn(*const c_char, i32, Handle) -> i32,
}
pub(crate) static SUITE: Suite = Suite { compile };
unsafe extern "C" fn compile(src: *const c_char, _optional: i32, out: Handle) -> i32 {
	if out.is_null() || src.is_null() {
		return status::ERR_VALUE;
	}
	// SAFETY: OFX requires a writable cl_program and NUL-terminated source.
	unsafe { out.cast::<Handle>().write(null_mut()) };
	std::panic::catch_unwind(|| {
		let Some(rt) = runtime() else {
			return status::ERR_UNSUPPORTED;
		};
		let Some(p) = rt.compile(unsafe { CStr::from_ptr(src) }) else {
			return status::FAILED;
		};
		unsafe { out.cast::<Handle>().write(p) };
		status::OK
	})
	.unwrap_or(status::FAILED)
}

/// One OpenCL buffer with its negotiated OFX image properties.
pub struct Buffer {
	pub(crate) props: PropertySet,
	mem: Handle,
	len: usize,
	rt: &'static Runtime,
}
// SAFETY: immutable cl_mem reference with thread-safe OpenCL operations.
unsafe impl Send for Buffer {}
unsafe impl Sync for Buffer {}
impl Buffer {
	pub(crate) fn upload(img: &Image) -> Result<Self> {
		let rt = runtime().ok_or(Error::State)?;
		let props = img.props.clone();
		let len = img.data.len();
		// SAFETY: READ_WRITE | COPY_HOST_PTR copies the whole allocation synchronously.
		let mem = unsafe {
			(rt.api.create)(
				rt.context,
				1 | 32,
				len,
				img.data.as_ptr().cast_mut().cast(),
				null_mut(),
			)
		};
		if mem.is_null() {
			return Err(Error::NoMem);
		}
		#[cfg(test)]
		LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let buffer = Self {
			props,
			mem,
			len,
			rt,
		};
		buffer.props.set_one(K_IMAGE_PROP_DATA, Value::Pointer(mem));
		Ok(buffer)
	}
	pub(crate) fn download(&self, dst: &mut Image) -> Result<()> {
		if dst.data.len() != self.len {
			return Err(Error::Invalid);
		}
		// SAFETY: blocking read into a unique allocation of the same size.
		let st = unsafe {
			(self.rt.api.read)(
				self.rt.queue,
				self.mem,
				1,
				0,
				self.len,
				dst.data.as_mut_ptr().cast(),
				0,
				null(),
				null_mut(),
			)
		};
		if st == 0 {
			Ok(())
		} else {
			Err(Error::State)
		}
	}
}
impl Drop for Buffer {
	fn drop(&mut self) {
		#[cfg(test)]
		LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
		// SAFETY: one release for the clCreateBuffer reference.
		unsafe {
			(self.rt.api.release)(self.mem);
		}
	}
}

#[cfg(test)]
pub(crate) mod fixture;

#[cfg(test)]
pub(crate) static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub(crate) fn recoverable(err: &Error) -> bool {
	matches!(err, Error::NoMem)
		|| matches!(
			err.ofx_status(),
			Some(
				status::ERR_MEMORY
					| status::ERR_UNSUPPORTED
					| status::FAILED
					| status::GPU_RENDER_FAILED
					| status::GPU_OUT_OF_MEMORY
					| status::REPLY_DEFAULT
			)
		)
}
