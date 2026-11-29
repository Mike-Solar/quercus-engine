use std::ffi::{c_int, c_void};
use quercus_core::error::{QUERCUSCORE_E_INVALID, QUERCUSCORE_OK};
use quercus_ofx_plugin::suites::message::{set_handler, set_persistent_message_handler};
use quercus_ofx_plugin::error::*;

pub use quercus_ofx_plugin::suites::message::{MessageHandler, PersistentMessageHandler, ClearPersistentMessageHandler};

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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_set_message_handler(handler: *const MessageHandler, userdata: *mut c_void) -> c_int{
    if handler.is_null(){
        set_handler(None, userdata);
    }
    else {
        set_handler(Some(*handler), userdata);
    }
    QUERCUSCORE_OK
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_ofx_set_persistent_message_handler(handler: *const PersistentMessageHandler, userdata: *mut c_void) -> c_int{
    if handler.is_null(){
        set_persistent_message_handler(None, userdata);
    }
    else {
        set_persistent_message_handler(Some(*handler), userdata);
    }
    QUERCUSCORE_OK
}
