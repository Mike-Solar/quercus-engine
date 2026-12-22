use super::*;

fn ranges(project: &ProjectRef, clips: &[NodeId]) -> Vec<(Rational, Rational, Rational)> {
	let g = lock(project);
	clips
		.iter()
		.map(|&clip| clip_range(&g.graph, clip).expect("block range"))
		.collect()
}

#[test]
fn slide_rejects_exhausted_neighbors_atomically_and_round_trips_valid_moves() {
	let _g = test_lock();
	quercus_undo::global::clear().unwrap();
	let (project, seq, footage, media) = project_with_footage("slide_neighbor_regression");
	let a = place_clip(&project, seq, footage, 0, 10);
	let b = place_clip(&project, seq, footage, 10, 20);
	let c = place_clip(&project, seq, footage, 20, 30);
	let clips = [a, b, c];
	let original = ranges(&project, &clips);
	let original_index = quercus_undo::global::index().unwrap();

	for new_start in [0, 20, 25] {
		assert!(
			slide_clip(&project, b, new_start).is_err(),
			"slide to {new_start} must not partially exhaust a neighbor"
		);
		assert_eq!(ranges(&project, &clips), original);
		assert_eq!(quercus_undo::global::index().unwrap(), original_index);
	}

	slide_clip(&project, b, 15).expect("valid slide");
	let tb = sequence_time_base(&lock(&project).graph, seq).unwrap();
	assert_eq!(
		ranges(&project, &clips),
		vec![
			(
				Rational::new(0, 1),
				ts_to_rational(15, tb),
				Rational::new(0, 1)
			),
			(
				ts_to_rational(15, tb),
				ts_to_rational(25, tb),
				Rational::new(0, 1)
			),
			(
				ts_to_rational(25, tb),
				ts_to_rational(30, tb),
				ts_to_rational(5, tb)
			),
		]
	);
	quercus_undo::global::undo().unwrap();
	assert_eq!(ranges(&project, &clips), original);
	quercus_undo::global::redo().unwrap();
	assert_eq!(
		clip_range(&lock(&project).graph, b).unwrap().0,
		ts_to_rational(15, tb)
	);
	assert_eq!(
		clip_range(&lock(&project).graph, a).unwrap().1,
		ts_to_rational(15, tb)
	);
	assert_eq!(
		clip_range(&lock(&project).graph, c).unwrap().0,
		ts_to_rational(25, tb)
	);

	quercus_undo::global::clear().unwrap();
	let _ = std::fs::remove_file(media);
}

#[test]
fn roll_edge_rejects_explicit_gaps_without_history_or_graph_changes() {
	let _g = test_lock();
	quercus_undo::global::clear().unwrap();
	let (project, seq, footage, media) = project_with_footage("roll_gap_regression");
	let a = place_clip(&project, seq, footage, 0, 10);
	let b = place_clip(&project, seq, footage, 20, 30);
	let track = video_track_of(&project, seq);
	let tb = sequence_time_base(&lock(&project).graph, seq).unwrap();
	let gap = quercus_timeline::util::block_gap_create(&project);
	quercus_timeline::util::block_set_range(
		&gap,
		TimeRange::new(ts_to_rational(10, tb), ts_to_rational(20, tb)),
	);
	quercus_timeline::util::track_insert_block_after(
		&node_ref(&project, track),
		&gap,
		Some(&node_ref(&project, a)),
	);
	let original = ranges(&project, &[a, gap.id, b]);
	let original_index = quercus_undo::global::index().unwrap();

	for (clip, at_in) in [(a, false), (b, true)] {
		let error = roll_clip_edge_to(&project, clip, at_in, 15).expect_err("gap must reject roll");
		assert!(error.contains("gap"));
		assert_eq!(ranges(&project, &[a, gap.id, b]), original);
		assert_eq!(quercus_undo::global::index().unwrap(), original_index);
	}

	quercus_undo::global::clear().unwrap();
	let _ = std::fs::remove_file(media);
}
