//! Cross-sequence clipboard regression tests.

use super::*;

#[test]
fn paste_converts_linked_av_and_insert_span_to_destination_frames() {
	let _g = test_lock();
	quercus_undo::global::clear().unwrap();
	let (project, _, footage, media) = project_with_footage("paste_frame_rate");
	let source = create_sequence_with_params(
		&project,
		"25 fps source",
		Some((640, 360, Rational::new(25, 1), false)),
	);
	let destination = create_sequence_with_params(
		&project,
		"50 fps destination",
		Some((640, 360, Rational::new(50, 1), false)),
	);
	let dropped = place_footage_clips_linked(
		&project,
		source,
		footage,
		&[(TrackType::Video, 0), (TrackType::Audio, 0)],
		10,
		22,
		0,
	)
	.unwrap();
	let items = copy_clips(&project, &dropped);
	quercus_undo::global::clear().unwrap();

	let pasted = paste_clips(&project, destination, &items, 7).unwrap();
	let destination_tb = sequence_time_base(&lock(&project).graph, destination).unwrap();
	let range = |clip| {
		let g = lock(&project);
		let (in_, out, _) = clip_range(&g.graph, clip).unwrap();
		(
			rational_to_ts(in_, destination_tb),
			rational_to_ts(out, destination_tb),
		)
	};
	for &clip in &pasted {
		assert_eq!(
			range(clip),
			(7, 31),
			"12 source frames last 24 destination frames"
		);
	}
	assert!(lock(&project).graph.are_linked(pasted[0], pasted[1]));
	quercus_undo::global::undo().unwrap();
	assert!(!lock(&project).graph.are_linked(pasted[0], pasted[1]));
	quercus_undo::global::redo().unwrap();
	assert!(lock(&project).graph.are_linked(pasted[0], pasted[1]));
	for &clip in &pasted {
		assert_eq!(range(clip), (7, 31), "redo preserves the converted range");
	}

	let insert_destination = create_sequence_with_params(
		&project,
		"50 fps insert destination",
		Some((640, 360, Rational::new(50, 1), false)),
	);
	let tail = place_footage_clip(
		&project,
		insert_destination,
		footage,
		TrackType::Video,
		0,
		20,
		30,
		0,
	)
	.unwrap();
	quercus_undo::global::clear().unwrap();
	let inserted = paste_clips_insert(&project, insert_destination, &items, 20).unwrap();
	for &clip in &inserted {
		assert_eq!(range(clip), (20, 44));
	}
	assert_eq!(
		range(tail),
		(44, 54),
		"the tail moves by 24 destination frames"
	);
	quercus_undo::global::undo().unwrap();
	assert_eq!(range(tail), (20, 30), "undo restores the tail");
	quercus_undo::global::redo().unwrap();
	assert_eq!(range(tail), (44, 54), "redo reapplies the converted span");

	quercus_undo::global::clear().unwrap();
	let _ = std::fs::remove_file(media);
}

#[test]
fn paste_remaps_sidechains_and_rejects_unsafe_targets() {
	use quercus_node::block::ClipAudioEffect;

	let _g = test_lock();
	quercus_undo::global::clear().unwrap();
	let (project, _, footage, media) = project_with_footage("paste_sidechain");
	let params = Some((640, 360, Rational::new(25, 1), false));
	let source = create_sequence_with_params(&project, "Sidechain source", params);
	let destination = create_sequence_with_params(&project, "Sidechain destination", params);
	let clip =
		place_footage_clip(&project, source, footage, TrackType::Audio, 0, 10, 20, 0).unwrap();
	let source_sidechain = {
		let mut g = lock(&project);
		let source_sidechain = track_ids(&g.graph, source, TrackType::Audio)[1];
		let mut effect = ClipAudioEffect::new("ducking");
		effect.sidechain_track = Some(source_sidechain);
		g.graph
			.get_mut(clip)
			.and_then(|entry| entry.behavior.as_any_mut())
			.and_then(|behavior| behavior.downcast_mut::<ClipBlockBehavior>())
			.unwrap()
			.core
			.audio_effects
			.push(effect);
		source_sidechain
	};
	let items = copy_clips(&project, &[clip]);
	quercus_undo::global::clear().unwrap();

	let pasted = paste_clips(&project, destination, &items, 0).unwrap()[0];
	let destination_sidechain = {
		let g = lock(&project);
		let destination_sidechain = track_ids(&g.graph, destination, TrackType::Audio)[1];
		assert_ne!(destination_sidechain, source_sidechain);
		assert_eq!(
			clip_behavior(&g.graph, pasted).unwrap().core.audio_effects[0].sidechain_track,
			Some(destination_sidechain)
		);
		destination_sidechain
	};
	assert_eq!(
		items[0].state.audio_effects[0].sidechain_track,
		Some(source_sidechain),
		"paste does not overwrite the clipboard's source reference"
	);
	quercus_undo::global::undo().unwrap();
	quercus_undo::global::redo().unwrap();
	assert_eq!(
		clip_behavior(&lock(&project).graph, pasted)
			.unwrap()
			.core
			.audio_effects[0]
			.sidechain_track,
		Some(destination_sidechain),
		"redo keeps the remapped sidechain"
	);

	let narrow = create_sequence_with_params(&project, "Missing sidechain target", params);
	let narrow_sidechain = track_ids(&lock(&project).graph, narrow, TrackType::Audio)[1];
	remove_track(&project, narrow_sidechain).unwrap();
	let before = lock(&project).graph.node_count();
	assert!(paste_clips(&project, narrow, &items, 0).is_err());
	assert_eq!(lock(&project).graph.node_count(), before);

	let mut missing = items.clone();
	missing[0].state.audio_effects[0].sidechain_track = Some(NodeId::INVALID);
	let missing_copy = paste_clips(&project, destination, &missing, 40).unwrap()[0];
	assert_eq!(
		clip_behavior(&lock(&project).graph, missing_copy)
			.unwrap()
			.core
			.audio_effects[0]
			.sidechain_track,
		Some(NodeId::INVALID),
		"an intentionally missing sidechain remains missing"
	);

	let mut self_reference = items.clone();
	self_reference[0].state.audio_effects[0].sidechain_track =
		Some(track_ids(&lock(&project).graph, source, TrackType::Audio)[0]);
	let before = lock(&project).graph.node_count();
	assert!(paste_clips(&project, destination, &self_reference, 60).is_err());
	assert_eq!(lock(&project).graph.node_count(), before);

	quercus_undo::global::clear().unwrap();
	let _ = std::fs::remove_file(media);
}

#[test]
fn clipboard_retargets_matching_media_without_mutating_the_original() {
	let _g = test_lock();
	quercus_undo::global::clear().unwrap();
	let (project, _, footage, media) = project_with_footage("paste_target_track");
	let destination = create_sequence(&project, "Paste target");
	add_track(&project, destination, TrackType::Video).unwrap();
	let dropped = place_footage_clips_linked(
		&project,
		destination,
		footage,
		&[(TrackType::Video, 0), (TrackType::Audio, 0)],
		0,
		10,
		0,
	)
	.unwrap();
	let items = copy_clips(&project, &dropped);
	let (video, audio) = {
		let g = lock(&project);
		(
			track_ids(&g.graph, destination, TrackType::Video)[1],
			track_ids(&g.graph, destination, TrackType::Audio)[1],
		)
	};

	let video_items = retarget_clipboard(&project, destination, &items, video).unwrap();
	assert_eq!(video_items[0].track_index, 1);
	assert_eq!(video_items[1].track_index, 0);
	assert_eq!(items[0].track_index, 0);
	assert_eq!(items[1].track_index, 0);
	let audio_items = retarget_clipboard(&project, destination, &items, audio).unwrap();
	assert_eq!(audio_items[0].track_index, 0);
	assert_eq!(audio_items[1].track_index, 1);

	let pasted = paste_clips(&project, destination, &video_items, 20).unwrap();
	assert_eq!(clip_track(&lock(&project).graph, pasted[0]), Some(video));
	set_track_locked(&project, video, true).unwrap();
	assert!(retarget_clipboard(&project, destination, &items, video).is_err());

	quercus_undo::global::clear().unwrap();
	let _ = std::fs::remove_file(media);
}
