use quercus_undo::global;
use quercus_undo::undocommand::UndoCommand;
use std::sync::atomic::{AtomicI32, Ordering};

static VALUE: AtomicI32 = AtomicI32::new(0);

fn failing_observer() {
	global::report_history_notification_error("plugin rejected change".into());
}

#[test]
fn history_notification_failure_is_post_commit_error() {
	global::clear().unwrap();
	global::add_jump_observer(failing_observer);
	global::push(
		UndoCommand::from_closures(
			|| {
				VALUE.fetch_add(1, Ordering::SeqCst);
			},
			|| {
				VALUE.fetch_sub(1, Ordering::SeqCst);
			},
		),
		"change",
	)
	.unwrap();
	let error = global::undo().unwrap_err();
	assert!(error.to_string().contains("plugin rejected change"));
	assert_eq!(VALUE.load(Ordering::SeqCst), 0);
	assert!(global::can_redo());
}
