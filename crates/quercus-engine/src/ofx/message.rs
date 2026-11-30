use quercus_ofx_plugin::error::*;
use quercus_ofx_plugin::node_factory;
use quercus_ofx_plugin::suites::message::{
	persistent_slot, set_clear_persistent_message_handler, set_handler,
	set_persistent_message_handler,
};
use std::ffi::{c_char, c_int, c_void};

use crate::codec::copy_str_out;
pub use quercus_ofx_plugin::suites::message::{
	ClearPersistentMessageHandler, MessageHandler, PersistentMessageHandler,
};

/// Registers or unregisters the plugin's one-shot message handler.
///
/// The handler receives the plugin's `(type, message, userdata)` and returns whether to answer "yes"
/// (the answer for `question`-type messages). Registration is overwriting: only the most recent one takes effect.
///
/// # Arguments
///
/// * `handler` - the C ABI callback `(type, message, userdata) -> 0/1` (NO/YES);
///   `None` unregisters, after which messages go only to stderr.
/// * `userdata` - an opaque pointer passed back to `f` unchanged; may be null
///
/// # Safety
///
/// `handler` should be a valid function pointer or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_set_message_handler(
	handler: Option<MessageHandler>,
	userdata: *mut c_void,
) -> c_int {
	set_handler(handler, userdata);
	QUERCUSPLUGIN_OK
}
/// Registers or unregisters the plugin's persistent message handler.
///
/// The handler receives the plugin's `(type, message, userdata)` and returns an error code.
/// Registration is overwriting: only the most recent one takes effect.
///
/// # Arguments
///
/// * `handler` - the C ABI callback `(type, message, userdata) -> error code`;
///   `None` unregisters, after which messages go only to stderr.
/// * `userdata` - an opaque pointer passed back to `f` unchanged; may be null.
///
/// # Safety
///
/// `handler` should be a valid function pointer or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_set_persistent_message_handler(
	handler: Option<PersistentMessageHandler>,
	userdata: *mut c_void,
) -> c_int {
	set_persistent_message_handler(handler, userdata);
	QUERCUSPLUGIN_OK
}

/// Registers or unregisters a handler to clear the plugin's persistent message.
///
/// The handler receives the plugin's `(handle)` and returns an error code.
/// Registration is overwriting: only the most recent one takes effect.
///
/// # Arguments
///
/// * `handler` - the C ABI callback `(handle) -> error code`;
///   `None` unregisters, after which messages go only to stderr.
///
/// # Safety
///
/// `handler` should be a valid function pointer or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_set_clear_persistent_message_handler(
	handler: Option<ClearPersistentMessageHandler>,
) -> c_int {
	set_clear_persistent_message_handler(handler);
	QUERCUSPLUGIN_OK
}

/// Caller-provided buffers for one persistent message.
///
/// On input, each length is the corresponding buffer capacity. On output, it
/// is the full string length excluding the NUL terminator. A null pointer with
/// a zero length queries the required size without writing string data.
#[repr(C)]
pub struct QuercusMessage {
	pub msg_type: *mut c_char,
	pub type_len: c_int,
	pub id: *mut c_char,
	pub id_len: c_int,
	pub content: *mut c_char,
	pub content_len: c_int,
}

/// Returns whether one output buffer describes a valid optional write target.
fn valid_buffer(ptr: *const c_char, len: c_int) -> bool {
	len >= 0 && (len == 0 || !ptr.is_null())
}

/// Gets a persistent message from an instance.
///
/// # Arguments
///
/// - `id`: Instance registry ID returned by `quercus_ofx_instance_create`.
/// - `index`: The index of the message, from zero
/// - `buf`: Caller-initialized buffers and capacities, followed by the
///   required string lengths on success.
///
/// # Safety
///
/// `buf` must be null or point to a writable `QuercusMessage`. Each non-null
/// string pointer must be writable for its corresponding input length. Null
/// string pointers are valid only with a zero length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_get_plugin_message(
	id: u64,
	index: c_int,
	buf: *mut QuercusMessage,
) -> c_int {
	if index < 0 || buf.is_null() {
		return QUERCUSPLUGIN_E_INVALID;
	}
	let Some(instance) = node_factory::instance_from_id(id) else {
		return QUERCUSPLUGIN_E_INVALID;
	};
	let buf = unsafe { &mut *buf };

	if !valid_buffer(buf.msg_type, buf.type_len)
		|| !valid_buffer(buf.id, buf.id_len)
		|| !valid_buffer(buf.content, buf.content_len)
	{
		return QUERCUSPLUGIN_E_INVALID;
	}

	let handle = &instance.value.props as *const _ as usize;
	let list = persistent_slot().get_list(handle);
	let Some(message) = list.get(index as usize) else {
		return QUERCUSPLUGIN_E_INVALID;
	};

	buf.id_len = copy_str_out(&message.id, buf.id.cast(), buf.id_len as usize);
	buf.content_len = copy_str_out(
		&message.content,
		buf.content.cast(),
		buf.content_len as usize,
	);
	buf.type_len = copy_str_out(
		&message.msg_type,
		buf.msg_type.cast(),
		buf.type_len as usize,
	);
	QUERCUSPLUGIN_OK
}

/// Gets an instance's persistent-message count.
///
/// # Arguments
///
/// * `id` - Instance registry ID returned by `quercus_ofx_instance_create`.
/// * `count` - Output pointer receiving the count.
///
/// # Safety
///
/// `count` must be null or point to a writable `c_int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_get_plugin_message_count(id: u64, count: *mut c_int) -> c_int {
	if count.is_null() {
		return QUERCUSPLUGIN_E_INVALID;
	}
	let Some(instance) = node_factory::instance_from_id(id) else {
		return QUERCUSPLUGIN_E_INVALID;
	};
	let handle = &instance.value.props as *const _ as usize;
	let Ok(value) = c_int::try_from(persistent_slot().count(handle)) else {
		return QUERCUSPLUGIN_E_INVALID;
	};
	unsafe { count.write(value) };
	QUERCUSPLUGIN_OK
}
