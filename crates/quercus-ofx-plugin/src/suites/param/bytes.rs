//! OFX 1.5 opaque byte parameters. The C shim passes one OfxBytes pointer.
use super::{caught, resolve_param, set_and_notify, status, ParamRef, ParamValue};
use std::ffi::{c_int, c_void};

#[repr(C)]
struct Bytes {
	data: *const u8,
	length: usize,
}

#[no_mangle]
unsafe extern "C" fn ofx_param_set_bytes(param: *mut c_void, input: *const Bytes) -> c_int {
	caught(|| {
		// SAFETY: variadic ABI provides a readable OfxBytes and length bytes.
		let input = unsafe { input.as_ref() }.ok_or(status::ERR_VALUE)?;
		let ParamRef::Instance(p) = resolve_param(param)? else {
			return Err(status::ERR_BAD_HANDLE);
		};
		if p.def.ofx_type != crate::param::TYPE_BYTES || input.length > isize::MAX as usize {
			return Err(status::ERR_VALUE);
		}
		let bytes = if input.length == 0 {
			Vec::new()
		} else {
			if input.data.is_null() {
				return Err(status::ERR_VALUE);
			}
			unsafe { std::slice::from_raw_parts(input.data, input.length) }.to_vec()
		};
		set_and_notify(p, ParamValue::Bytes(bytes))
	})
}

#[no_mangle]
unsafe extern "C" fn ofx_param_get_bytes(param: *mut c_void, out: *mut Bytes) -> c_int {
	caught(|| {
		if out.is_null() {
			return Err(status::ERR_VALUE);
		}
		let (data, length) = match resolve_param(param)? {
			ParamRef::Instance(p) if p.def.ofx_type == crate::param::TYPE_BYTES => {
				let ParamValue::Bytes(bytes) = p.get() else {
					return Err(status::FAILED);
				};
				// Retain returned pointers across concurrent writes, as for string parameters.
				let mut history = p.byte_history.lock().unwrap_or_else(|e| e.into_inner());
				let v = if let Some(v) = history.iter().find(|v| **v == bytes) {
					v
				} else {
					if history.len() >= 4096
						|| bytes.len()
							> (64 * 1024 * 1024usize)
								.saturating_sub(history.iter().map(Vec::len).sum())
					{
						return Err(status::ERR_MEMORY);
					}
					history.push(bytes);
					history.last().ok_or(status::FAILED)?
				};
				(v.as_ptr(), v.len())
			}
			ParamRef::Def(d) if d.ofx_type == crate::param::TYPE_BYTES => {
				let ParamValue::Bytes(v) = &d.default else {
					return Err(status::FAILED);
				};
				(v.as_ptr(), v.len())
			}
			_ => return Err(status::ERR_VALUE),
		};
		// SAFETY: the caller supplies writable OfxBytes storage.
		unsafe {
			out.write(Bytes {
				data: if length == 0 { std::ptr::null() } else { data },
				length,
			})
		}
		Ok(())
	})
}

#[test]
fn bytes_through_c_varargs() {
	let p = crate::param::ParamInstance::from_def(crate::param::ParamDef::new(
		"blob",
		crate::param::TYPE_BYTES,
	));
	let handle = crate::suites::tag::make(&p.props, crate::suites::tag::PARAM_INSTANCE);
	let s = super::suite_v1();
	let mut data = [0xff, 0, 42, 0];
	let mut input = Bytes {
		data: data.as_ptr(),
		length: data.len(),
	};
	let mut output = Bytes {
		data: std::ptr::null(),
		length: 999,
	};
	unsafe {
		assert_eq!((s.param_set_value)(handle, &mut input), 0);
		data.fill(9);
		assert_eq!((s.param_get_value)(handle, &mut output), 0);
		assert_eq!(output.length, 4);
		let saved = output.data;
		input.data = std::ptr::null();
		assert_eq!((s.param_set_value)(handle, &mut input), status::ERR_VALUE);
		input.length = 0;
		assert_eq!((s.param_set_value)(handle, &mut input), 0);
		assert_eq!((s.param_get_value)(handle, &mut output), 0);
		assert_eq!(output.length, 0);
		assert!(output.data.is_null());
		assert_eq!(std::slice::from_raw_parts(saved, 4), [255, 0, 42, 0]);
		assert_eq!(
			(s.param_get_value)(handle, std::ptr::null_mut::<Bytes>()),
			status::ERR_VALUE
		);
	}
}
