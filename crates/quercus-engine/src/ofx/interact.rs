//! Overlay interacts (`quercus_ofx_interact_*`): the plugin's custom UI
//! on the viewer. An interact is created on a live instance
//! ([`quercus_ofx_interact_create`] runs the full `new_interact` →
//! describe → createInstance sequence), receives draw/pen/key/idle
//! actions, and is destroyed explicitly (or with its instance).
//!
//! Action entry points return the OFX status code
//! (`quercus_ofx_plugin::suites::status`); an unknown interact handle
//! reports `kOfxStatErrBadHandle` (9).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use quercus_ofx_plugin::node_factory;
use quercus_ofx_plugin::suites::interact::Interact;
use quercus_ofx_plugin::suites::status;

use crate::codec::str_arg;

static INTERACTS: OnceLock<Mutex<HashMap<u64, Weak<Interact>>>> = OnceLock::new();
static NEXT_INTERACT_ID: AtomicU64 = AtomicU64::new(1);

fn interacts() -> &'static Mutex<HashMap<u64, Weak<Interact>>> {
	INTERACTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn interact(id: u64) -> Option<Arc<Interact>> {
	interacts()
		.lock()
		.unwrap_or_else(|e| e.into_inner())
		.get(&id)
		.and_then(Weak::upgrade)
}

/// Destroys every live interact before the plugin host shuts down.
pub(crate) fn shutdown() {
	let live: Vec<Arc<Interact>> = {
		let mut registry = interacts().lock().unwrap_or_else(|e| e.into_inner());
		registry
			.drain()
			.filter_map(|(_, interact)| interact.upgrade())
			.collect()
	};
	for interact in live {
		interact.destroy();
	}
}

/// Creates the overlay interact of the instance `instance` (registry
/// id), running describe + createInstance. Returns the interact
/// handle, or 0 when the instance is unknown or the plugin declares
/// no interact (a normal no-op, not an error).
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_create(instance: u64) -> u64 {
	let mut id = 0;
	// SAFETY: private writable result.
	unsafe {
		quercus_ofx_interact_create_checked(instance, &mut id);
	}
	id
}

/// Opens the viewer overlay. Returns OK with a live handle, ReplyDefault
/// for an absent overlay, or an OFX error. On failure the handle is zero.
///
/// # Safety
/// out must be null or point to one writable u64.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_interact_create_checked(instance: u64, out: *mut u64) -> i32 {
	if out.is_null() {
		return status::ERR_VALUE;
	}
	// SAFETY: caller supplies a writable output.
	unsafe {
		*out = 0;
	}
	let Some(inst) = node_factory::instance_from_id(instance) else {
		return status::ERR_BAD_HANDLE;
	};
	if !inst.value.has_overlay() {
		return status::REPLY_DEFAULT;
	}
	let Some(interact) = inst.new_interact() else {
		return status::ERR_EXISTS;
	};
	for code in [Interact::describe, Interact::create_instance] {
		let res = code(&interact);
		if !matches!(res, status::OK | status::REPLY_DEFAULT) {
			interact.destroy();
			return res;
		}
	}
	// SAFETY: caller supplies a writable output.
	unsafe {
		*out = register(&interact);
	}
	status::OK
}

fn register(control: &Arc<Interact>) -> u64 {
	let id = NEXT_INTERACT_ID.fetch_add(1, Ordering::Relaxed);
	let mut registry = interacts().lock().unwrap_or_else(|e| e.into_inner());
	registry.retain(|_, weak| weak.strong_count() != 0);
	registry.insert(id, Arc::downgrade(control));
	id
}

/// Opens the named parameter's custom control. Returns 0 for a standard
/// control or failure. Use the ordinary interact draw, event and destroy APIs.
///
/// # Safety
/// `name` must point to `name_len` readable UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_param_interact_create(
	instance: u64,
	name: *const u8,
	name_len: usize,
) -> u64 {
	let Some(owner) = node_factory::instance_from_id(instance) else {
		return 0;
	};
	let Some(name) = (unsafe { str_arg(name, name_len) }) else {
		return 0;
	};
	owner
		.new_parameter_interact(name)
		.map_or(0, |control| register(&control))
}

/// Returns the current parameter viewport width (axis 0) or height (axis 1)
/// in pixels. Before the first draw this is the preferred size. Returns 0
/// for an invalid axis, an overlay or an expired control.
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_param_interact_size(id: u64, axis: i32) -> f64 {
	let Some((w, h)) = interact(id).and_then(|c| c.parameter_size()) else {
		return 0.;
	};
	match axis {
		0 => w,
		1 => h,
		_ => 0.,
	}
}

/// Destroys the interact (the kOfxActionDestroyInstanceInteract
/// notification; idempotent within quercus-ofx-plugin) and removes it
/// from the registry. Unknown handles are a no-op.
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_destroy(id: u64) {
	let Some(interact) = interacts()
		.lock()
		.unwrap_or_else(|e| e.into_inner())
		.remove(&id)
		.and_then(|weak| weak.upgrade())
	else {
		return;
	};
	interact.destroy();
}

/// Draw the interact overlay into the current GL framebuffer.
///
/// `id` is the opaque interact handle from [`quercus_ofx_interact_create`].
/// `viewport_width`/`viewport_height` are the viewport size in pixels;
/// `pixel_scale_x`/`pixel_scale_y` are the canonical-to-pixel scale factors;
/// `time` is the timeline position in seconds. Draw acquires the current GL
/// context through the GL bridge internally; the caller must bind the
/// destination framebuffer first. No background image is passed because the
/// caller composites the overlay itself. Returns an OFX status code
/// (`kOfxStatOK` = 0 on success, `kOfxStatErrBadHandle` = 9 for an unknown
/// interact id, `kOfxStatErrMissingHostFeature` = 4 when no GL bridge is
/// available).
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_draw(
	id: u64,
	viewport_width: f64,
	viewport_height: f64,
	pixel_scale_x: f64,
	pixel_scale_y: f64,
	time: f64,
) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.draw(
		(viewport_width, viewport_height),
		(pixel_scale_x, pixel_scale_y),
		time,
		None,
	)
}

/// Draw like quercus_ofx_interact_draw, with preview raster scale independent
/// of viewport zoom. The scale is retained for subsequent pen and key actions.
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_draw_scaled(
	id: u64,
	viewport_width: f64,
	viewport_height: f64,
	pixel_scale_x: f64,
	pixel_scale_y: f64,
	time: f64,
	render_scale_x: f64,
	render_scale_y: f64,
) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.draw_scaled(
		(viewport_width, viewport_height),
		(pixel_scale_x, pixel_scale_y),
		time,
		None,
		(render_scale_x, render_scale_y),
	)
}

/// The pen motion action; `pen_down` maps to pressure 1.0/0.0
/// (two-state pens, ofxInteract.h:114).
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_pen_motion(
	id: u64,
	x: f64,
	y: f64,
	pen_down: bool,
	time: f64,
) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.pen_motion((x, y), pen_down, time)
}

/// Begin a pen (stylus) stroke at viewport coordinates `(x, y)`.
///
/// `id` is the interact handle; `x`/`y` are in viewport pixels; `time` is the
/// timeline position in seconds. Returns an OFX status code
/// (`kOfxStatErrBadHandle` for an unknown id). Pairs with
/// [`quercus_ofx_interact_pen_up`] and [`quercus_ofx_interact_pen_motion`].
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_pen_down(id: u64, x: f64, y: f64, time: f64) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.pen_down((x, y), time)
}

/// End a pen (stylus) stroke at viewport coordinates `(x, y)`.
///
/// `id` is the interact handle; `x`/`y` are in viewport pixels; `time` is the
/// timeline position in seconds. Returns an OFX status code
/// (`kOfxStatErrBadHandle` for an unknown id). Pairs with
/// [`quercus_ofx_interact_pen_down`].
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_pen_up(id: u64, x: f64, y: f64, time: f64) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.pen_up((x, y), time)
}

/// Shared implementation of the key-down and key-up entry points.
///
/// `id` is the interact handle; `key_sym` is an ofxKeySyms value; `(key,
/// key_len)` is the UTF-8 key text (a null pointer or invalid UTF-8 is treated
/// as empty); `time` is the timeline position in seconds; `down` selects
/// key-down versus key-up. Returns an OFX status code, or `kOfxStatErrBadHandle`
/// for an unknown handle.
fn key_action(id: u64, key_sym: i32, key: *const u8, key_len: usize, time: f64, down: bool) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	let key = unsafe { str_arg(key, key_len) }.unwrap_or("");
	if down {
		interact.key_down(key_sym, key, time)
	} else {
		interact.key_up(key_sym, key, time)
	}
}

/// Deliver a key-down event to the interact.
///
/// `id` is the interact handle; `key_sym` is an ofxKeySyms value (the SDK's
/// `ofx::key` constants); `(key, key_len)` is the UTF-8 text for printable keys
/// and may be empty; `time` is the timeline position in seconds. Returns an
/// OFX status code (`kOfxStatErrBadHandle` for an unknown id).
///
/// # Safety
///
/// If `key_len` is non-zero, `key` must point to that many initialized bytes
/// for the duration of the call (the bytes are borrowed, never stored).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_interact_key_down(
	id: u64,
	key_sym: i32,
	key: *const u8,
	key_len: usize,
	time: f64,
) -> i32 {
	key_action(id, key_sym, key, key_len, time, true)
}

/// Deliver a key-up event to the interact.
///
/// `id` is the interact handle; `key_sym` is an ofxKeySyms value (the SDK's
/// `ofx::key` constants); `(key, key_len)` is the UTF-8 text for printable keys
/// and may be empty; `time` is the timeline position in seconds. Returns an
/// OFX status code (`kOfxStatErrBadHandle` for an unknown id).
///
/// # Safety
///
/// If `key_len` is non-zero, `key` must point to that many initialized bytes
/// for the duration of the call (the bytes are borrowed, never stored).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_interact_key_up(
	id: u64,
	key_sym: i32,
	key: *const u8,
	key_len: usize,
	time: f64,
) -> i32 {
	key_action(id, key_sym, key, key_len, time, false)
}

/// The idle action (throttle to ~10 Hz; idle is for lightweight UI
/// work when the app is otherwise quiet).
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_idle(id: u64) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.idle()
}

/// Deliver an idle action at node time in seconds. Returns an OFX status.
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_idle_at(id: u64, time: f64) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.idle_at(time)
}

/// Notify the interact that it gained focus.
///
/// `id` is the interact handle; `time` is the timeline position in seconds.
/// Gain focus is a prerequisite for pen/key actions (ofxInteract.h). Returns an
/// OFX status code (`kOfxStatErrBadHandle` for an unknown id). Pairs with
/// [`quercus_ofx_interact_lose_focus`].
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_gain_focus(id: u64, time: f64) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.gain_focus(time)
}

/// Notify the interact that it lost focus.
///
/// `id` is the interact handle; `time` is the timeline position in seconds.
/// Returns an OFX status code (`kOfxStatErrBadHandle` for an unknown id). Pairs
/// with [`quercus_ofx_interact_gain_focus`].
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_lose_focus(id: u64, time: f64) -> i32 {
	let Some(interact) = interact(id) else {
		return status::ERR_BAD_HANDLE;
	};
	interact.lose_focus(time)
}

/// Takes the interact's redraw-requested flag (set by the plugin via
/// interactRedraw; false on unknown handles).
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_take_redraw(id: u64) -> bool {
	let Some(interact) = interact(id) else {
		return false;
	};
	interact.redraw_requested.swap(false, Ordering::Relaxed)
}

/// Takes the interact's swap-buffers-requested flag (set via
/// interactSwapBuffers; false on unknown handles).
#[unsafe(no_mangle)]
pub extern "C" fn quercus_ofx_interact_take_swap(id: u64) -> bool {
	let Some(interact) = interact(id) else {
		return false;
	};
	interact.swap_requested.swap(false, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn unknown_handles_fail_closed() {
		assert_eq!(quercus_ofx_interact_create(u64::MAX), 0);
		let mut id = 99;
		assert_eq!(
			unsafe { quercus_ofx_interact_create_checked(u64::MAX, &mut id) },
			status::ERR_BAD_HANDLE
		);
		assert_eq!(id, 0);
		assert_eq!(
			unsafe { quercus_ofx_interact_create_checked(u64::MAX, std::ptr::null_mut()) },
			status::ERR_VALUE
		);
		assert_eq!(quercus_ofx_interact_idle(u64::MAX), status::ERR_BAD_HANDLE);
		assert_eq!(
			quercus_ofx_interact_pen_down(u64::MAX, 0.0, 0.0, 0.0),
			status::ERR_BAD_HANDLE
		);
		assert_eq!(
			unsafe { quercus_ofx_interact_key_down(u64::MAX, 0x61, "a".as_ptr(), 1, 0.0) },
			status::ERR_BAD_HANDLE
		);
		assert!(!quercus_ofx_interact_take_redraw(u64::MAX));
		assert!(!quercus_ofx_interact_take_swap(u64::MAX));
		quercus_ofx_interact_destroy(u64::MAX);
	}
}
