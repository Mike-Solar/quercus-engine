//! Immutable 2D composition documents.
use quercus_render::composition::Project;

/// Validated standalone composition.
pub struct CompositionHandle(Project);
crate::export_handle!(
	CompositionHandle,
	quercus_composition_add_ref,
	quercus_composition_release
);

/// Parse version-one UTF-8 JSON. Returns one owned reference or null on error.
/// # Safety
/// The input must be readable for len bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_composition_load(
	data: *const u8,
	len: usize,
) -> *const CompositionHandle {
	if data.is_null() || len > isize::MAX as usize {
		return std::ptr::null();
	}
	let bytes = unsafe { std::slice::from_raw_parts(data, len) };
	Project::load(bytes).map_or(std::ptr::null(), |p| {
		crate::handle::into_ffi(CompositionHandle(p))
	})
}

/// Copy normalized JSON (0), frame request JSON (1), or straight RGBA8 (2).
/// Time is num / den seconds. Returns zero on error. Null or short destinations
/// return the required capacity without writing. For rendering, supply the
/// requested frames concatenated in plan order. Size queries skip decoding.
/// # Safety
/// The handle must be null or live. Nonempty input and output buffers must
/// be valid for their advertised lengths, disjoint and live for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_composition_copy(
	handle: *const CompositionHandle,
	operation: u32,
	num: i32,
	den: i32,
	frames: *const u8,
	frame_len: usize,
	dst: *mut u8,
	capacity: usize,
) -> usize {
	let Some(h) = (unsafe { handle.as_ref() }) else {
		return 0;
	};
	let project = &h.0;
	let owned;
	let bytes = match operation {
		0 => project.save(),
		1 => {
			let Ok(plan) = project.plan([num, den]) else {
				return 0;
			};
			owned = plan;
			&owned
		}
		2 => {
			if dst.is_null() || capacity < project.output_len() {
				return project.output_len();
			}
			let input = if frame_len == 0 {
				&[][..]
			} else if frames.is_null() || frame_len > isize::MAX as usize {
				return 0;
			} else {
				unsafe { std::slice::from_raw_parts(frames, frame_len) }
			};
			let Ok(output) = project.render([num, den], input) else {
				return 0;
			};
			owned = output;
			&owned
		}
		_ => return 0,
	};
	if !dst.is_null() && capacity >= bytes.len() {
		unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) }
	}
	bytes.len()
}
