//! Standalone 2D compositions and CPU frame rendering.

use std::ffi::c_void;

#[cfg_attr(
	all(windows, feature = "engine-cdylib"),
	windows,
	link(
		name = "quercus_engine.dll.lib",
		kind = "dylib",
		modifiers = "+verbatim"
	)
)]
#[cfg_attr(
	all(not(windows), feature = "engine-cdylib"),
	link(name = "quercus_engine", kind = "dylib")
)]
unsafe extern "C" {
	fn quercus_composition_load(data: *const u8, len: usize) -> *const c_void;
	fn quercus_composition_add_ref(handle: *const c_void);
	fn quercus_composition_release(handle: *const c_void);
	fn quercus_composition_copy(
		handle: *const c_void,
		operation: u32,
		num: i32,
		den: i32,
		frames: *const u8,
		frame_len: usize,
		dst: *mut u8,
		capacity: usize,
	) -> usize;
}

/// Immutable, validated composition. Clones share the compiled scene.
pub struct Composition(*const c_void);
impl Clone for Composition {
	fn clone(&self) -> Self {
		unsafe { quercus_composition_add_ref(self.0) };
		Self(self.0)
	}
}
impl Drop for Composition {
	fn drop(&mut self) {
		unsafe { quercus_composition_release(self.0) }
	}
}
impl Composition {
	/// Load a v1 UTF-8 composition document. Invalid documents return None.
	pub fn load(json: &[u8]) -> Option<Self> {
		let ptr = unsafe { quercus_composition_load(json.as_ptr(), json.len()) };
		if ptr.is_null() { None } else { Some(Self(ptr)) }
	}
	/// Copy normalized JSON (0), frame plan JSON (1) or straight RGBA8 (2).
	/// Pass a null destination to query capacity. Zero indicates an error.
	fn copy(&self, operation: u32, [num, den]: [i32; 2], frames: &[u8]) -> Option<Vec<u8>> {
		let call = |dst, capacity| unsafe {
			quercus_composition_copy(
				self.0,
				operation,
				num,
				den,
				frames.as_ptr(),
				frames.len(),
				dst,
				capacity,
			)
		};
		let len = call(std::ptr::null_mut(), 0);
		if len == 0 {
			return None;
		}
		let mut data = vec![0; len];
		(call(data.as_mut_ptr(), len) == len).then_some(data)
	}
	/// Save the normalized JSON document.
	pub fn save(&self) -> Option<Vec<u8>> {
		self.copy(0, [0, 1], &[])
	}
	/// Get the ordered JSON frame requests at [numerator, denominator] seconds.
	pub fn plan(&self, time: [i32; 2]) -> Option<Vec<u8>> {
		self.copy(1, time, &[])
	}
	/// Render concatenated RGBA8 inputs in plan order to a straight RGBA8 canvas.
	pub fn render(&self, time: [i32; 2], frames: &[u8]) -> Option<Vec<u8>> {
		self.copy(2, time, frames)
	}
}

#[test]
fn composition_abi_round_trip() {
	assert!(Composition::load(b"{}").is_none());
	let doc=Composition::load(br#"{"version":1,"root":{"size":[1,1],"duration":[1,1],"layers":[{"id":1,"source":{"media":{"name":"A","size":[1,1]}}}]}}"#).unwrap();
	let copy = doc.clone();
	drop(doc);
	let restored = Composition::load(&copy.save().unwrap()).unwrap();
	assert!(restored.plan([1, 1]).is_none());
	assert!(restored.plan([0, 1]).is_some());
	assert!(restored.render([0, 1], &[]).is_none());
	assert_eq!(
		restored.render([0, 1], &[10, 20, 30, 255]).unwrap(),
		[10, 20, 30, 255]
	);
}
