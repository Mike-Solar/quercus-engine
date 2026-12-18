//! Fixture uses OFX clip handles and the public suite ABI, as a plug-in would.
use super::*;
use crate::suites::{fetch_suite, image_effect, tag};
pub(crate) fn run(instance: Handle, args: &PropertySet) -> Option<()> {
	let Value::Pointer(queue) = args.get(QUEUE, 0)? else {
		return None;
	};
	let suite = image_effect::suite_v1();
	let lib = &runtime()?.api._lib;
	let program_suite = fetch_suite("OfxOpenCLProgramSuite", 1)?.cast::<Suite>();
	// SAFETY: the synchronous test entry provides a live instance and queue.
	// All successful image acquisitions are released or purged at action exit.
	unsafe {
		let mut buffers = [null_mut(); 2];
		let mut images = [null_mut(); 2];
		for (i, name) in [c"Source", c"Output"].into_iter().enumerate() {
			let mut clip = null_mut();
			if (suite.clip_get_handle)(instance, name.as_ptr(), &mut clip, null_mut()) != 0
				|| (suite.clip_get_image)(clip, 0., null(), &mut images[i]) != 0
			{
				return None;
			}
			let props = &*tag::strip(images[i]);
			let Value::Pointer(mem) = props.get(K_IMAGE_PROP_DATA, 0)? else {
				return None;
			};
			buffers[i] = mem;
		}
		let create = *lib
			.get::<unsafe extern "system" fn(Handle, *const c_char, *mut i32) -> Handle>(
				b"clCreateKernel",
			)
			.ok()?;
		let arg = *lib
			.get::<unsafe extern "system" fn(Handle, u32, usize, *const c_void) -> i32>(
				b"clSetKernelArg",
			)
			.ok()?;
		let launch = *lib
			.get::<unsafe extern "system" fn(
				Handle,
				Handle,
				u32,
				*const usize,
				*const usize,
				*const usize,
				u32,
				*const Handle,
				*mut Handle,
			) -> i32>(b"clEnqueueNDRangeKernel")
			.ok()?;
		let release = *lib.get::<Release>(b"clReleaseKernel").ok()?;
		let src=c"__kernel void invert(__global float* a,__global float* b){size_t i=get_global_id(0);b[i]=1.0f-a[i];}";
		let mut program: Handle = null_mut();
		if ((*program_suite).compile)(src.as_ptr(), 0, (&mut program as *mut Handle).cast()) != 0 {
			return None;
		}
		let kernel = create(program, c"invert".as_ptr(), null_mut());
		(runtime()?.api.free)(program);
		if kernel.is_null() {
			return None;
		}
		let success = buffers.iter().enumerate().all(|(i, b)| {
			arg(
				kernel,
				i as u32,
				std::mem::size_of::<Handle>(),
				std::ptr::from_ref(b).cast(),
			) == 0
		}) && launch(queue, kernel, 1, null(), &16, null(), 0, null(), null_mut())
			== 0;
		release(kernel);
		for image in images {
			(suite.clip_release_image)(image);
		}
		success.then_some(())
	}
}
