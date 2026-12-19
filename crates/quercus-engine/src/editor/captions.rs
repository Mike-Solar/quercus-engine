//! Caption transactions on the sequence's normal Subtitle track list.
use super::EditorSessionHandle;
use crate::{codec::str_arg, editor_commands as ops};
use quercus_node::{
	graph::Graph,
	id::NodeId,
	node::NodeCore,
	track::{TrackBehavior, TrackListBehavior, TrackType},
};
use std::collections::HashMap;

fn read(g: &Graph, seq: NodeId) -> Option<Captions> {
	ops::sequence_behavior(g, seq)?;
	let mut doc = Captions::default();
	for id in ops::track_ids(g, seq, TrackType::Subtitle) {
		let node = ops::track_behavior(g, id)?;
		let mut track = node.captions.clone()?;
		track.visible = !node.muted;
		track.locked = node.locked;
		let label = &g.get(id)?.core.label;
		if !label.is_empty() {
			track.name = label.clone()
		}
		doc.tracks.push(track);
	}
	Some(doc)
}
use quercus_captions::Captions;

/// Read native caption tracks as version 1 JSON. Returns the byte count
/// excluding NUL, or -1 for an invalid sequence.
/// # Safety
/// Supply a live editor and a writable buffer of buf_len bytes or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_editor_captions_v1(
	session: *const EditorSessionHandle,
	sequence: u64,
	buf: *mut u8,
	buf_len: usize,
) -> i32 {
	let (Some(s), Some(seq)) = (unsafe { session.as_ref() }, NodeId::from_identity(sequence))
	else {
		return -1;
	};
	let p = s.project();
	let guard = ops::lock(&p);
	let Some(doc) = read(&guard.graph, seq) else {
		return -1;
	};
	crate::codec::copy_str_out(&doc.encode(), buf, buf_len)
}

/// Replace the expected caption document in one undoable editor command.
/// # Safety
/// Serialize edits on the editor thread. Supply a live session and two
/// readable UTF-8 JSON buffers of their respective lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_editor_replace_captions_v1(
	session: *const EditorSessionHandle,
	sequence: u64,
	old: *const u8,
	old_len: usize,
	new_doc: *const u8,
	new_len: usize,
) -> bool {
	let (Some(s), Some(seq), Some(before), Some(after)) = (
		unsafe { session.as_ref() },
		NodeId::from_identity(sequence),
		unsafe { str_arg(old, old_len) },
		unsafe { str_arg(new_doc, new_len) },
	) else {
		return false;
	};
	let (Ok(before), Ok(after)) = (
		Captions::decode(before.as_bytes()),
		Captions::decode(after.as_bytes()),
	) else {
		return false;
	};
	let p = s.project();
	if before.check_edit(&after).is_err() {
		return false;
	}
	quercus_undo::global::push_prepared("Edit Captions", || {
		use quercus_undo::error::Error;
		if read(&ops::lock(&p).graph, seq).as_ref() != Some(&before) {
			return Err(Error::State);
		}
		if before == after {
			return Ok(None);
		}
		let list =
			ops::find_or_create_track_list(&p, seq, TrackType::Subtitle).ok_or(Error::Invalid)?;
		// Keep detached nodes for redo, retaining graph identities and heights.
		let detached = std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
		let write = |doc: Captions| {
			let project = p.clone();
			let detached = detached.clone();
			move || {
				let mut saved = detached.lock().unwrap_or_else(|e| e.into_inner());
				let mut guard = ops::lock(&project);
				let g = &mut guard.graph;
				let mut existing = HashMap::new();
				for id in ops::track_ids(g, seq, TrackType::Subtitle) {
					if let Some(t) = ops::track_behavior(g, id).and_then(|n| n.captions.as_ref()) {
						existing.insert(t.id, id);
					}
				}
				let mut order = Vec::new();
				for t in &doc.tracks {
					let id = if let Some(id) = existing.remove(&t.id) {
						id
					} else if let Some((id, entry)) = saved.remove(&t.id) {
						g.add_entry(entry, id)
					} else {
						g.add_node(
							NodeCore::new(),
							Box::new(TrackBehavior::new(TrackType::Subtitle)),
						)
					};
					if let Some(entry) = g.get_mut(id) {
						entry.core.label = t.name.clone();
						if let Some(node) = entry
							.behavior
							.as_any_mut()
							.and_then(|a| a.downcast_mut::<TrackBehavior>())
						{
							node.muted = !t.visible;
							node.locked = t.locked;
							node.index = order.len() as i32;
							node.track_list = Some(list);
							node.captions = Some(t.clone());
						}
					}
					order.push(id);
				}
				for (key, id) in existing {
					if let Some(entry) = g.take_node(id) {
						saved.insert(key, (id, entry));
					}
				}
				if let Some(l) = g
					.get_mut(list)
					.and_then(|e| e.behavior.as_any_mut())
					.and_then(|a| a.downcast_mut::<TrackListBehavior>())
				{
					l.tracks = order
				}
			}
		};
		Ok(Some(quercus_undo::undocommand::UndoCommand::from_closures(
			write(after),
			write(before),
		)))
	})
	.is_ok()
}

#[test]
fn captions_in_worker_snapshot() {
	let p = quercus_node::project::Project::new();
	ops::lock(&p).initialize().unwrap();
	let seq = ops::create_sequence(&p, "snapshot");
	let session = EditorSessionHandle {
		inner: std::sync::Mutex::new(super::SessionState::new(p.clone())),
	};
	let mut doc = Captions::default();
	for lang in ["zh-Hans", "en", "en"] {
		let mut t = quercus_captions::Track::new("Speaker", lang);
		t.cues.push(quercus_captions::Cue::new(
			7,
			12,
			"发言人 & Speaker\nLine 2",
		));
		doc.tracks.push(t);
	}
	let a = Captions::default().encode();
	let b = doc.encode();
	assert!(unsafe {
		quercus_editor_replace_captions_v1(
			&session,
			seq.identity(),
			a.as_ptr(),
			a.len(),
			b.as_ptr(),
			b.len(),
		)
	});
	let store = quercus_render::worker::GraphSnapshotStore::new();
	let path = store.acquire(&p, 1).unwrap();
	let loaded = quercus_node::serializer::load(&std::fs::read_to_string(&path).unwrap()).unwrap();
	let guard = ops::lock(&loaded);
	assert_eq!(read(&guard.graph, ops::sequence_ids(&guard)[0]), Some(doc));
	store.release(&path);
	store.cleanup();
}

/// Read normalized left, top, width and height before clipping the active cue.
/// # Safety
/// Supply a valid session and four writable doubles in rect.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quercus_editor_caption_bounds(
	session: *const EditorSessionHandle,
	sequence: u64,
	track_index: usize,
	tick: i64,
	rect: *mut f64,
) -> bool {
	let (Some(s), Some(seq)) = (unsafe { session.as_ref() }, NodeId::from_identity(sequence))
	else {
		return false;
	};
	if rect.is_null() {
		return false;
	}
	let p = s.project();
	let g = ops::lock(&p);
	let tracks = ops::track_ids(&g.graph, seq, TrackType::Subtitle);
	let Some(track) = tracks
		.get(track_index)
		.and_then(|id| ops::track_behavior(&g.graph, *id))
	else {
		return false;
	};
	let Some(sequence) = ops::sequence_behavior(&g.graph, seq) else {
		return false;
	};
	let Some(bounds) = quercus_render::eval::caption_bounds(sequence, track, tick) else {
		return false;
	};
	unsafe { std::ptr::copy_nonoverlapping(bounds.as_ptr(), rect, 4) };
	true
}
