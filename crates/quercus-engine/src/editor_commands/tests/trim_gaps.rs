//! Non-ripple trim regression tests.

use super::*;

/// Explicit gaps must not obscure newly exposed media after trim or redo.
#[test]
fn trim_consumes_explicit_gaps_and_restores_them() {
	let _guard = test_lock();
	quercus_undo::global::clear().unwrap();
	let (project, seq, footage, media) = project_with_footage("trim_gaps");
	let track = video_track_of(&project, seq);
	let clip = place_footage_clips_linked(
		&project,
		seq,
		footage,
		&[(TrackType::Video, 0), (TrackType::Audio, 0)],
		10,
		20,
		10,
	)
	.unwrap()[0];
	let next = place_clip(&project, seq, footage, 30, 40);
	let spans = || {
		let g = lock(&project);
		let tb = sequence_time_base(&g.graph, seq).unwrap();
		track_behavior(&g.graph, track)
			.unwrap()
			.blocks
			.iter()
			.map(|&id| {
				let (a, b, _) = clip_range(&g.graph, id).unwrap();
				assert_eq!(clip_track(&g.graph, id), Some(track));
				(id, rational_to_ts(a, tb), rational_to_ts(b, tb))
			})
			.collect::<Vec<_>>()
	};
	let original = spans();
	assert_eq!(original.len(), 4);
	let left = original[0].0;
	let right = original[2].0;
	assert!(trim_clip(&project, left, 0, 11).is_err());
	assert!(trim_clip(&project, right, 21, 29).is_err());
	assert_eq!(spans(), original);
	for (a, b, expected) in [
		(
			5,
			25,
			vec![(left, 0, 5), (clip, 5, 25), (right, 25, 30), (next, 30, 40)],
		),
		(0, 30, vec![(clip, 0, 30), (next, 30, 40)]),
	] {
		trim_clip(&project, clip, a, b).unwrap();
		assert_eq!(spans(), expected);
		quercus_undo::global::undo().unwrap();
		assert_eq!(spans(), original);
		quercus_undo::global::redo().unwrap();
		assert_eq!(spans(), expected);
		quercus_undo::global::undo().unwrap();
		assert_eq!(spans(), original);
	}
	let _ = std::fs::remove_file(media);
	quercus_undo::global::clear().unwrap();
}
