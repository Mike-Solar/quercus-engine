// Quercus Video Editor - Non-Linear Video Editor
// Copyright (C) 2026 Quercus Team
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.

//! OfxMessageSuite v1/v2: plugin messages -> host log.
//!
//! Stable Rust cannot define C-variadic functions (`c_variadic` is still
//! unstable), so the variadic entry points of both suite versions are carried
//! by a C shim (`cbits/ofx_message_shim.c`, compiled by build.rs via `cc`).
//! The C side formats the arguments with `vsnprintf` into a fixed buffer and
//! forwards the resulting string to the corresponding Rust implementation.
//!
//! The message sink is the facade-registered `quercusplugin_message_fn`
//! (include/plugin/host.h). This module models the header's contract.
//! (The original C ABI export layer was removed with the single-library change; the facade calls the registration point directly.)

use crate::suites::status;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::panic;
use std::sync;
use std::sync::{Arc, MutexGuard};

/// One-shot message handler:
/// `(type, message, userdata) -> QUERCUSPLUGIN_MESSAGE_ANSWER_NO/YES`.
pub type MessageHandler = unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void) -> c_int;
/// Persistent message handler:
/// `(handle, type, message, userdata) -> OfxStatus`.
pub type PersistentMessageHandler =
	unsafe extern "C" fn(*const c_void, *const c_char, *const c_char, *mut c_void) -> c_int;
/// Notification invoked after an instance's persistent messages are cleared:
/// `(plugin_handle, userdata) -> OfxStatus`.
pub type ClearPersistentMessageHandler = unsafe extern "C" fn(*const c_void, *mut c_void) -> c_int;
/// Message-sink registry (written by the facade, read by the suite; userdata is stored as a usize
/// to avoid a raw pointer breaking the static's Send/Sync inference).
static HANDLER: sync::Mutex<(Option<MessageHandler>, usize)> = sync::Mutex::new((None, 0));
static PERSISTENT_MESSAGE_HANDLER: sync::Mutex<(Option<PersistentMessageHandler>, usize)> =
	sync::Mutex::new((None, 0));
static CLEAR_PERSISTENT_MESSAGE_HANDLER: sync::Mutex<(
	Option<ClearPersistentMessageHandler>,
	usize,
)> = sync::Mutex::new((None, 0));

// ---------------------------------------------------------------------------
// Persistent message count (badge data source for the inspector effect card, phase 6b)
// ---------------------------------------------------------------------------
//
// The C++ side's `OlivePluginInstance::persistentErrors_` accumulates persistent
// messages per instance, and emits `node_->message_count_changed()`. Here we count
// under the instance handle key (the props address, see [`crate::suites::tag`]); the
// app inspector gets the instance via [`crate::node_factory::instance_from_id`] and
// then queries by props address.

/// Thread-safe persistent-message storage keyed by a bare instance handle.
///
/// Readers receive reference-counted snapshots, so they do not hold the map
/// lock while inspecting messages. Mutations are confined to this type's
/// methods; callers cannot modify the stored lists through a snapshot.
pub struct PersistentMessageSlot {
	messages: sync::Mutex<HashMap<usize, Arc<Vec<Message>>>>,
}

/// A persistent message supplied by a plug-in.
#[derive(Clone)]
pub struct Message {
	/// OFX message type, such as `OfxMessageError` or `OfxMessageWarning`.
	pub msg_type: String,
	/// Plug-in-defined message ID, or an empty string when the plug-in supplied NULL.
	pub id: String,
	/// Formatted message content.
	pub content: String,
}
impl PersistentMessageSlot {
	/// Creates an empty persistent-message store.
	pub fn new() -> Self {
		Self {
			messages: sync::Mutex::new(HashMap::new()),
		}
	}
}

impl Default for PersistentMessageSlot {
	fn default() -> Self {
		Self::new()
	}
}

/// Converts a tagged or bare OFX handle to the key used by the message map.
fn message_key(handle: usize) -> usize {
	crate::suites::tag::strip(handle as *mut c_void) as usize
}

impl PersistentMessageSlot {
	fn get_map(&self) -> MutexGuard<'_, HashMap<usize, Arc<Vec<Message>>>> {
		self.messages.lock().unwrap_or_else(|e| e.into_inner())
	}

	/// Returns a read-only snapshot of one instance's messages.
	///
	/// An unknown handle returns an empty list. Later calls to [`Self::add`],
	/// [`Self::clear`] or [`Self::clear_all`] do not change an already returned
	/// snapshot; call this method again to observe the current messages. Both
	/// tagged and bare instance handles are accepted.
	pub fn get_list(&self, handle: usize) -> Arc<Vec<Message>> {
		self.get_map()
			.get(&message_key(handle))
			.cloned()
			.unwrap_or_default()
	}

	/// Returns the number of persistent messages associated with `handle`.
	///
	/// Unknown handles have a count of zero. Both tagged and bare instance
	/// handles are accepted.
	pub fn count(&self, handle: usize) -> usize {
		self.get_map()
			.get(&message_key(handle))
			.map_or(0, |v| v.len())
	}

	/// Removes all persistent messages associated with `handle`.
	///
	/// Clearing an unknown handle is a no-op. Existing snapshots remain valid.
	/// Both tagged and bare instance handles are accepted.
	pub fn clear(&self, handle: usize) {
		self.get_map().remove(&message_key(handle));
	}

	/// Removes the persistent messages of every instance and returns their keys.
	///
	/// The returned bare instance handles can be used to notify listeners after
	/// the map lock has been released. Existing snapshots remain valid.
	pub fn clear_all(&self) -> Vec<usize> {
		let mut map = self.get_map();
		let handles = map.keys().copied().collect();
		map.clear();
		handles
	}

	/// Appends a message to an instance's persistent-message list.
	///
	/// If readers hold snapshots of the previous list, copy-on-write preserves
	/// those snapshots while the store receives the new version. Both tagged
	/// and bare instance handles are accepted.
	pub fn add(&self, handle: usize, id: String, msg_type: String, value: String) {
		let mut map = self.get_map();
		let list = map.entry(message_key(handle)).or_default();
		Arc::make_mut(list).push(Message {
			msg_type,
			id,
			content: value,
		});
	}
}

static PERSISTENT: sync::OnceLock<PersistentMessageSlot> = sync::OnceLock::new();

/// Returns the process-wide persistent-message store.
pub fn persistent_slot() -> &'static PersistentMessageSlot {
	PERSISTENT.get_or_init(|| PersistentMessageSlot::new())
}

/// Registers or unregisters the plugin message sink (called by the facade; tests inject a capturer directly).
///
/// The sink receives the plugin's `(type, message, userdata)` and returns whether to answer "yes"
/// (the answer for `question`-type messages). Registration is overwriting: only the most recent one takes effect.
///
/// # Arguments
///
/// * `f` - the C ABI callback `(type, message, userdata) -> 0/1` (NO/YES);
///   `None` unregisters, after which messages go only to stderr.
/// * `userdata` - an opaque pointer passed back to `f` unchanged; may be null.
pub fn set_handler(f: Option<MessageHandler>, userdata: *mut c_void) {
	let mut h = HANDLER.lock().unwrap_or_else(|e| e.into_inner());
	*h = (f, userdata as usize);
}

/// Registers or unregisters the plugin persistent message sink (called by the facade; tests inject a capturer directly).
///
/// The sink receives the plugin's `(handle, type, message, userdata)`.
/// Registration is overwriting: only the most recent one takes effect.
///
/// # Arguments
///
/// * `f` - the C ABI callback `(handle, type, message, userdata) -> OfxStatus`;
///   `None` unregisters, after which messages go only to stderr.
/// * `userdata` - an opaque pointer passed back to `f` unchanged; may be null.
pub fn set_persistent_message_handler(f: Option<PersistentMessageHandler>, userdata: *mut c_void) {
	let mut h = PERSISTENT_MESSAGE_HANDLER
		.lock()
		.unwrap_or_else(|e| e.into_inner());
	*h = (f, userdata as usize);
}

/// Registers or unregisters the persistent-message clear notification.
///
/// The handler receives `(handle, userdata)` after that instance's messages
/// have been removed. Registration overwrites the previous handler; `None`
/// disables the notification without affecting message clearing.
///
/// # Arguments
///
/// * `f` - the C ABI callback `(handle, userdata) -> OfxStatus`, or `None`.
/// * `userdata` - an opaque pointer passed back to `f` unchanged; may be null.
pub fn set_clear_persistent_message_handler(
	f: Option<ClearPersistentMessageHandler>,
	userdata: *mut c_void,
) {
	let mut h = CLEAR_PERSISTENT_MESSAGE_HANDLER
		.lock()
		.unwrap_or_else(|e| e.into_inner());
	*h = (f, userdata as usize);
}

/// Reads the current sink.
fn handler() -> (Option<MessageHandler>, *mut c_void) {
	let h = HANDLER.lock().unwrap_or_else(|e| e.into_inner());
	(h.0, h.1 as *mut c_void)
}

/// Reads the current sink.
fn persistent_message_handler() -> (Option<PersistentMessageHandler>, *mut c_void) {
	let h = PERSISTENT_MESSAGE_HANDLER
		.lock()
		.unwrap_or_else(|e| e.into_inner());
	(h.0, h.1 as *mut c_void)
}

/// Returns the currently registered clear-notification handler and its userdata, if any.
pub fn clear_persistent_message_handler() -> (Option<ClearPersistentMessageHandler>, *mut c_void) {
	let h = CLEAR_PERSISTENT_MESSAGE_HANDLER
		.lock()
		.unwrap_or_else(|e| e.into_inner());
	(h.0, h.1 as *mut c_void)
}

/// Clears every instance's persistent messages and notifies the registered
/// clear handler once per affected instance.
///
/// Notifications run after the storage has been cleared and without holding
/// its lock, so a GUI callback can safely query the message count or list.
pub fn clear_all_persistent_messages() {
	let handles = persistent_slot().clear_all();
	let (Some(handler), userdata) = clear_persistent_message_handler() else {
		return;
	};

	for key in handles {
		// Persistent messages belong to effect instances. Recreate the tagged
		// handle expected by the callback from the bare key used by the store.
		let handle = crate::suites::tag::make(
			key as *const crate::property::PropertySet,
			crate::suites::tag::INSTANCE,
		);
		unsafe { handler(handle, userdata) };
	}
}

/// kOfxMessageQuestion (ofxMessage.h:61): answers "no" when there is no sink.
const K_MESSAGE_QUESTION: &[u8] = b"OfxMessageQuestion";

/// Returns whether the message type is OFX's `kOfxMessageQuestion`
/// (`"OfxMessageQuestion"`).
///
/// question-type messages require the host to return a "yes"/"no" answer to the plugin; other types ignore the handler's
/// return value. The comparison is byte-for-byte, case-sensitive equality.
///
/// # Arguments
///
/// * `type_` - a NUL-terminated message-type string; a null pointer returns `false` (call sites
///   normally reject that first).
fn is_question(type_: *const c_char) -> bool {
	// Null pointer is caught at the call site; defensive here too (caller obligation of CStr::from_ptr).
	if type_.is_null() {
		return false;
	}
	unsafe { CStr::from_ptr(type_) }.to_bytes() == K_MESSAGE_QUESTION
}

/// Rust-side implementation (the C shim forwards here; `#[no_mangle]` keeps the symbol name identical to the C side's
/// reference). Semantics map to C++ clause by clause:
/// - an empty type/message -> kOfxStatFailed (olivehost.cpp:267, vmessage's
///   handling of !type || !format; the empty-format case is forwarded by the shim with a
///   NULL message);
/// - with a sink -> forwards `(type, message, userdata)`, and the return value is mapped
///   to REPLY_YES/REPLY_NO per the header contract (the handler path at olivehost.cpp:277-279;
///   plugins ignore the return value for non-question messages);
/// - no sink -> stderr log (mirroring olivehost.cpp:282's fprintf default),
///   answering "no" for questions (olivehost.cpp:283-284).
///
/// `# Safety`: `type`/`message` must be valid C strings (plugin contract;
/// the shim already guarantees `message` is not dangling — it points to its stack buffer, valid during the call).
#[no_mangle]
pub unsafe extern "C" fn quercus_ofx_message_impl(
	_handle: *mut c_void,
	type_: *const c_char,
	_id: *const c_char,
	message: *const c_char,
) -> c_int {
	panic::catch_unwind(panic::AssertUnwindSafe(|| {
		if type_.is_null() || message.is_null() {
			return status::FAILED;
		}
		let (handler, userdata) = handler();
		if let Some(h) = handler {
			// Header contract: return value 0/1 means answer NO/YES.
			let answer = unsafe { h(type_, message, userdata) };
			return if answer != 0 {
				status::REPLY_YES
			} else {
				status::REPLY_NO
			};
		}
		// Headless default: stderr (Rust equivalent of C++ fprintf).
		eprintln!(
			"OFX message: {}",
			unsafe { CStr::from_ptr(message) }.to_string_lossy()
		);
		if is_question(type_) {
			status::REPLY_NO
		} else {
			status::OK
		}
	}))
	.unwrap_or(status::FAILED)
}

/// Rust-side implementation of `OfxMessageSuiteV2::setPersistentMessage`.
///
/// # Safety
///
/// Non-null `type_`, `id` and `message` pointers must reference valid,
/// NUL-terminated strings for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn quercus_ofx_persistent_message_impl(
	handle: *mut c_void,
	type_: *const c_char,
	id: *const c_char,
	message: *const c_char,
) -> c_int {
	panic::catch_unwind(panic::AssertUnwindSafe(|| {
		if handle.is_null() {
			return status::ERR_BAD_HANDLE;
		}
		if type_.is_null() || message.is_null() {
			return status::FAILED;
		}

		let type_rs = match unsafe { CStr::from_ptr(type_) }.to_str() {
			Ok(value) => value,
			Err(_) => return status::FAILED,
		};

		// OFX explicitly permits messageId to be NULL or "".
		let id_rs = if id.is_null() {
			""
		} else {
			match unsafe { CStr::from_ptr(id) }.to_str() {
				Ok(value) => value,
				Err(_) => return status::FAILED,
			}
		};

		let message_rs = match unsafe { CStr::from_ptr(message) }.to_str() {
			Ok(value) => value,
			Err(_) => return status::FAILED,
		};

		persistent_slot().add(
			handle as usize,
			id_rs.to_owned(),
			type_rs.to_owned(),
			message_rs.to_owned(),
		);

		let (handler, userdata) = persistent_message_handler();
		if let Some(handler) = handler {
			let result = unsafe { handler(handle, type_, message, userdata) };
			if result != status::OK {
				return result;
			}
		} else {
			eprintln!("OFX message: {message_rs}");
		}

		status::OK
	}))
	.unwrap_or(status::FAILED)
}

/// Rust-side implementation of `OfxMessageSuiteV2::clearPersistentMessage`.
///
/// # Safety
///
/// `handle` must be an OFX handle supplied by this host, or null. A null handle
/// is rejected without being dereferenced.
#[no_mangle]
pub unsafe extern "C" fn quercus_ofx_clear_persistent_message_impl(handle: *mut c_void) -> c_int {
	panic::catch_unwind(panic::AssertUnwindSafe(|| {
		if handle.is_null() {
			return status::ERR_BAD_HANDLE;
		}

		persistent_slot().clear(handle as usize);
		let (handler, userdata) = clear_persistent_message_handler();
		if let Some(handler) = handler {
			let result = unsafe { handler(handle, userdata) };
			if result != status::OK {
				return result;
			}
		}
		status::OK
	}))
	.unwrap_or(status::FAILED)
}

/// Function-table layout (OfxMessageSuiteV1).
#[repr(C)]
pub struct MessageSuiteV1 {
	/// message (variadic version; the entry point is in the C shim)
	pub message: unsafe extern "C" fn(
		*mut c_void,
		*const c_char,
		*const c_char,
		*const c_char,
		...
	) -> c_int,
}
/// Function-table layout of `OfxMessageSuiteV2`.
///
/// Both message entry points are C-variadic. Their implementations reside in
/// the C shim because stable Rust cannot define C-variadic functions.
#[repr(C)]
pub struct MessageSuiteV2 {
	/// Posts a transient message.
	pub message: unsafe extern "C" fn(
		*mut c_void,
		*const c_char,
		*const c_char,
		*const c_char,
		...
	) -> c_int,

	/// Posts a persistent message associated with an effect instance.
	pub set_persistent_message: unsafe extern "C" fn(
		*mut c_void,
		*const c_char,
		*const c_char,
		*const c_char,
		...
	) -> c_int,

	/// Clears persistent messages associated with an effect instance.
	pub clear_persistent_message: unsafe extern "C" fn(*mut c_void) -> c_int,
}

const _: () = assert!(std::mem::size_of::<MessageSuiteV2>() == 3 * std::mem::size_of::<usize>());

extern "C" {
	/// The C shim's entry point (cbits/ofx_message_shim.c).
	fn ofx_message_shim(
		handle: *mut c_void,
		type_: *const c_char,
		id: *const c_char,
		format: *const c_char,
		...
	) -> c_int;
	fn ofx_persistent_message_shim(
		handle: *mut c_void,
		type_: *const c_char,
		id: *const c_char,
		format: *const c_char,
		...
	) -> c_int;
}

/// Static function-table instance (v1).
pub fn suite_v1() -> &'static MessageSuiteV1 {
	static SUITE: sync::OnceLock<MessageSuiteV1> = sync::OnceLock::new();
	SUITE.get_or_init(|| MessageSuiteV1 {
		message: ofx_message_shim,
	})
}

/// Static function-table instance (v2).
pub fn suite_v2() -> &'static MessageSuiteV2 {
	static SUITE: sync::OnceLock<MessageSuiteV2> = sync::OnceLock::new();
	SUITE.get_or_init(|| MessageSuiteV2 {
		message: ofx_message_shim,
		set_persistent_message: ofx_persistent_message_shim,
		clear_persistent_message: quercus_ofx_clear_persistent_message_impl,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::ffi::CString;

	/// The tests share the global HANDLER and cargo runs them in parallel by default — serialize the contract cases.
	static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

	/// Capturing sink: records (type, message) into the Vec pointed to by userdata.
	unsafe extern "C" fn capture(
		type_: *const c_char,
		message: *const c_char,
		userdata: *mut c_void,
	) -> c_int {
		let v = unsafe { &mut *(userdata as *mut Vec<(String, String)>) };
		v.push((
			unsafe { CStr::from_ptr(type_) }
				.to_string_lossy()
				.into_owned(),
			unsafe { CStr::from_ptr(message) }
				.to_string_lossy()
				.into_owned(),
		));
		1
	}

	/// One shot entry point: `...` is vsnprintf'd on the C shim side and forwarded; formatting is correct.
	#[test]
	fn shim_v1_formats_and_forwards() {
		let _g = TEST_LOCK.lock().unwrap();
		let mut captured: Vec<(String, String)> = Vec::new();
		set_handler(Some(capture), &mut captured as *mut _ as *mut c_void);

		let s = suite_v1();
		let type_ = CString::new("OfxMessageError").unwrap();
		let id = CString::new("test-id").unwrap();
		let fmt = CString::new("value=%d name=%s").unwrap();
		let name = CString::new("quercus").unwrap();
		let r = unsafe {
			(s.message)(
				std::ptr::null_mut(),
				type_.as_ptr(),
				id.as_ptr(),
				fmt.as_ptr(),
				42,
				name.as_ptr(),
			)
		};

		// Exit answers YES → REPLY_YES.
		assert_eq!(r, status::REPLY_YES);
		assert_eq!(captured.len(), 1);
		assert_eq!(captured[0].0, "OfxMessageError");
		assert_eq!(captured[0].1, "value=42 name=quercus");

		set_handler(None, std::ptr::null_mut());
	}

	/// One-shot suite entry point: NULL format -> kOfxStatFailed
	#[test]
	fn shim_v1_null_format_fails() {
		let _g = TEST_LOCK.lock().unwrap();
		let s = suite_v1();
		let type_ = CString::new("OfxMessageError").unwrap();
		let id = CString::new("id").unwrap();
		let r = unsafe {
			(s.message)(
				std::ptr::null_mut(),
				type_.as_ptr(),
				id.as_ptr(),
				std::ptr::null(),
			)
		};
		assert_eq!(r, status::FAILED);
	}

	/// V2 has the complete three-entry table, with each field pointing to the
	/// intended implementation.
	#[test]
	fn shim_v2_table_entries_resolve() {
		let _g = TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());

		let suite = suite_v2();

		assert!(std::ptr::eq(
			suite.message as *const (),
			ofx_message_shim as *const (),
		));
		assert!(std::ptr::eq(
			suite.set_persistent_message as *const (),
			ofx_persistent_message_shim as *const (),
		));
		assert!(std::ptr::eq(
			suite.clear_persistent_message as *const (),
			quercus_ofx_clear_persistent_message_impl as *const (),
		));
	}

	/// No sink (headless default): non-question -> OK; question -> REPLY_NO.
	#[test]
	fn no_handler_headless_defaults() {
		let _g = TEST_LOCK.lock().unwrap();
		set_handler(None, std::ptr::null_mut());
		let s = suite_v1();
		let type_ = CString::new("OfxMessageError").unwrap();
		let id = CString::new("id").unwrap();
		let fmt = CString::new("hello %s").unwrap();
		let arg = CString::new("x").unwrap();
		let r = unsafe {
			(s.message)(
				std::ptr::null_mut(),
				type_.as_ptr(),
				id.as_ptr(),
				fmt.as_ptr(),
				arg.as_ptr(),
			)
		};
		assert_eq!(r, status::OK);

		let q = CString::new("OfxMessageQuestion").unwrap();
		let r = unsafe {
			(s.message)(
				std::ptr::null_mut(),
				q.as_ptr(),
				id.as_ptr(),
				fmt.as_ptr(),
				arg.as_ptr(),
			)
		};
		assert_eq!(r, status::REPLY_NO);
	}

	/// Persistent messages are formatted through the public V2 table, stored
	/// under the bare instance key, and removed through clearPersistentMessage.
	#[test]
	fn persistent_messages_format_accumulate_and_clear() {
		let _g = TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());

		set_persistent_message_handler(None, std::ptr::null_mut());

		let props = crate::property::PropertySet::new();
		let handle = crate::suites::tag::make(&props, crate::suites::tag::INSTANCE);
		let key = crate::suites::tag::strip(handle) as usize;
		persistent_slot().clear(key);

		let suite = suite_v2();
		let type_ = CString::new("OfxMessageError").unwrap();
		let id = CString::new("test-id").unwrap();
		let format = CString::new("boom: code=%d, name=%s").unwrap();
		let name = CString::new("quercus").unwrap();

		for _ in 0..2 {
			let result = unsafe {
				(suite.set_persistent_message)(
					handle,
					type_.as_ptr(),
					id.as_ptr(),
					format.as_ptr(),
					42,
					name.as_ptr(),
				)
			};
			assert_eq!(result, status::OK);
		}

		assert_eq!(persistent_slot().count(key), 2);
		assert_eq!(persistent_slot().count(handle as usize), 2);

		{
			let messages = persistent_slot().get_list(key);
			assert_eq!(messages.len(), 2);

			for message in messages.iter() {
				assert_eq!(message.msg_type, "OfxMessageError");
				assert_eq!(message.id, "test-id");
				assert_eq!(message.content, "boom: code=42, name=quercus");
			}
		}

		let result = unsafe { (suite.clear_persistent_message)(handle) };
		assert_eq!(result, status::OK);
		assert_eq!(persistent_slot().count(key), 0);
		assert!(persistent_slot().get_list(key).is_empty());
	}

	/// A null message ID is equivalent to an empty ID. Null effect handles are
	/// rejected and never create a persistent-message entry.
	#[test]
	fn persistent_message_validates_id_and_handle() {
		let _g = TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());

		set_persistent_message_handler(None, std::ptr::null_mut());

		let props = crate::property::PropertySet::new();
		let handle = crate::suites::tag::make(&props, crate::suites::tag::INSTANCE);
		let key = crate::suites::tag::strip(handle) as usize;
		persistent_slot().clear(key);
		persistent_slot().clear(0);

		let suite = suite_v2();
		let type_ = CString::new("OfxMessageWarning").unwrap();
		let format = CString::new("message without an id").unwrap();

		let result = unsafe {
			(suite.set_persistent_message)(
				handle,
				type_.as_ptr(),
				std::ptr::null(),
				format.as_ptr(),
			)
		};
		assert_eq!(result, status::OK);

		{
			let messages = persistent_slot().get_list(key);
			assert_eq!(messages.len(), 1);
			assert_eq!(messages[0].id, "");
			assert_eq!(messages[0].msg_type, "OfxMessageWarning");
			assert_eq!(messages[0].content, "message without an id");
		}

		let id = CString::new("id").unwrap();

		let result = unsafe {
			(suite.set_persistent_message)(
				std::ptr::null_mut(),
				type_.as_ptr(),
				id.as_ptr(),
				format.as_ptr(),
			)
		};
		assert_eq!(result, status::ERR_BAD_HANDLE);
		assert_eq!(persistent_slot().count(0), 0);

		let result = unsafe { (suite.clear_persistent_message)(std::ptr::null_mut()) };
		assert_eq!(result, status::ERR_BAD_HANDLE);

		let result = unsafe { (suite.clear_persistent_message)(handle) };
		assert_eq!(result, status::OK);
		assert_eq!(persistent_slot().count(key), 0);
	}

	/// Host shutdown clears every instance and notifies the GUI with a tagged
	/// instance handle after the corresponding entry has been removed.
	#[test]
	fn clear_all_removes_every_instance_and_notifies() {
		static CLEARED: sync::Mutex<Vec<(usize, usize, usize)>> = sync::Mutex::new(Vec::new());

		unsafe extern "C" fn capture_clear(handle: *const c_void, userdata: *mut c_void) -> c_int {
			let key = crate::suites::tag::strip(handle as *mut c_void) as usize;
			// Querying from the callback also verifies that no map lock is held.
			let count = persistent_slot().count(key);
			CLEARED
				.lock()
				.unwrap_or_else(|error| error.into_inner())
				.push((handle as usize, count, userdata as usize));
			status::OK
		}

		let _g = TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
		let _ = persistent_slot().clear_all();
		let first_props = crate::property::PropertySet::new();
		let second_props = crate::property::PropertySet::new();
		let first_handle = crate::suites::tag::make(&first_props, crate::suites::tag::INSTANCE);
		let second_handle = crate::suites::tag::make(&second_props, crate::suites::tag::INSTANCE);
		let first = crate::suites::tag::strip(first_handle) as usize;
		let second = crate::suites::tag::strip(second_handle) as usize;
		let mut sentinel: usize = 0x1234;
		let userdata = (&mut sentinel as *mut usize).cast::<c_void>();

		CLEARED
			.lock()
			.unwrap_or_else(|error| error.into_inner())
			.clear();
		persistent_slot().add(first, String::new(), "type".into(), "first".into());
		persistent_slot().add(second, String::new(), "type".into(), "second".into());
		set_clear_persistent_message_handler(Some(capture_clear), userdata);

		clear_all_persistent_messages();
		set_clear_persistent_message_handler(None, std::ptr::null_mut());

		assert_eq!(persistent_slot().count(first), 0);
		assert_eq!(persistent_slot().count(second), 0);

		let mut notified = CLEARED
			.lock()
			.unwrap_or_else(|error| error.into_inner())
			.clone();
		notified.sort_unstable_by_key(|(handle, _, _)| *handle);
		let mut expected = [first_handle as usize, second_handle as usize];
		expected.sort_unstable();
		assert_eq!(notified.len(), 2);
		assert_eq!(notified[0], (expected[0], 0, userdata as usize));
		assert_eq!(notified[1], (expected[1], 0, userdata as usize));
	}
}
