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

//! OFX clip time domains are independent of the frames currently in memory.

use quercus_node::block::{AdjustmentBlockBehavior, ClipBlockBehavior, TransitionBlockBehavior};
use quercus_node::footage::FootageBehavior;
use quercus_node::graph::Graph;
use quercus_node::id::NodeId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Original media parameters before conversion to a working texture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceMetadata {
	/// Native stream pixel aspect, independent of proxy or GPU representation.
	#[serde(default)]
	pub pixel_aspect: Option<f64>,
	/// Frames per second.
	pub frame_rate: f64,
	/// Full source duration in seconds.
	pub duration_seconds: f64,
	/// Original pixel format code.
	pub pixel_format: i32,
	/// Source channel count.
	pub channels: i32,
}

/// A block's half-open interval (seconds) and the original media for each input.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipMetadata {
	/// Stable per-effect key for the isolated plugin host.
	pub instance_key: u64,
	/// Only the originating process can use the editor's live instance.
	#[serde(skip)]
	pub local_instance: bool,
	/// Half-open interval in seconds, when available.
	pub interval: Option<[f64; 2]>,
	/// Original media by input name.
	pub sources: BTreeMap<String, SourceMetadata>,
	/// Already rendered effects have project geometry even if the original
	/// media metadata can be recovered for unmapped depth and frame rate.
	pub project_inputs: Vec<String>,
	/// Connected optional masks and their native pixel aspect ratios. A
	/// connected input with no decoded frame must never become disconnected.
	pub mask_aspects: BTreeMap<String, f64>,
}

impl ClipMetadata {
	pub(super) fn for_graph(interval: Option<[f64; 2]>, context: Option<(&Graph, NodeId)>) -> Self {
		let mut job = Self {
			interval,
			..Self::default()
		};
		if let Some((graph, node)) = context {
			for (source, input, _) in graph.input_connections(node) {
				if graph
					.get(node)
					.and_then(|e| e.core.get_input(&input))
					.is_some_and(|i| i.properties.iter().any(|(name, _)| name == "ofx_mask"))
				{
					let par = graph
						.get(source)
						.and_then(|e| e.behavior.as_any())
						.and_then(|a| a.downcast_ref::<FootageBehavior>())
						.and_then(|f| f.streams.iter().find_map(|s| s.video))
						.map(|v| v.pixel_aspect_ratio.to_f64())
						.filter(|v| v.is_finite() && *v > 0.)
						.unwrap_or(1.);
					job.mask_aspects.insert(input.clone(), par);
				}
				if graph.get(source).is_some_and(|e| {
					e.behavior
						.as_any()
						.is_some_and(|a| a.is::<quercus_node::nodes::plugin::PluginNode>())
						&& matches!(
							e.core.standard_value(quercus_node::node::ENABLED_INPUT, -1),
							quercus_node::value::NodeValue::Boolean(true)
						)
				}) {
					job.project_inputs.push(input.clone());
				}
				if let Some(media) = source_metadata(graph, source) {
					job.sources.insert(input, media);
				}
			}
		}
		job
	}

	/// Describe a filter being inserted before its graph edges exist.
	pub fn for_insert(graph: &Graph, block: NodeId, upstream: Option<NodeId>, rate: f64) -> Self {
		let interval = graph
			.get(block)
			.and_then(|entry| entry.behavior.as_any())
			.and_then(|a| a.downcast_ref::<ClipBlockBehavior>())
			.map(|clip| [clip.core.in_().to_f64(), clip.core.out().to_f64()])
			.or_else(|| block_interval(graph, block, rate));
		let mut job = Self {
			interval,
			..Self::default()
		};
		if let Some(media) = upstream.and_then(|id| source_metadata(graph, id)) {
			job.sources.insert("Source".to_owned(), media);
		}
		job
	}

	/// Capture source information while the montage builder still has a graph.
	pub fn for_montage(
		graph: &Graph,
		effect: NodeId,
		block: NodeId,
		sequence: &quercus_node::sequence::SequenceBehavior,
	) -> Self {
		let interval = graph
			.get(block)
			.and_then(|entry| entry.behavior.as_any())
			.and_then(|a| a.downcast_ref::<ClipBlockBehavior>())
			.map(|clip| [clip.core.in_().to_f64(), clip.core.out().to_f64()])
			.or_else(|| {
				block_interval(
					graph,
					block,
					super::ProjectMetadata::for_sequence(sequence, false)
						.sanitized()
						.frame_rate,
				)
			});
		let mut job = Self::for_graph(interval, Some((graph, effect)));
		if let Some(plugin) = graph
			.get(effect)
			.and_then(|e| e.behavior.as_any())
			.and_then(|a| a.downcast_ref::<quercus_node::nodes::plugin::PluginNode>())
		{
			job.instance_key = plugin.instance_handle().0;
			job.local_instance = job.instance_key != 0;
		}
		job
	}
}

// Follow a single unambiguous chain. A composite has its own working format.
fn source_metadata(graph: &Graph, mut id: NodeId) -> Option<SourceMetadata> {
	let mut visited = HashSet::new();
	while visited.insert(id) {
		let entry = graph.get(id)?;
		if let Some(media) = entry
			.behavior
			.as_any()
			.and_then(|a| a.downcast_ref::<FootageBehavior>())
		{
			let stream = media.streams.iter().find(|s| s.video.is_some())?;
			let video = stream.video?;
			if !video.frame_rate.to_f64().is_finite() || !stream.duration.to_f64().is_finite() {
				return None;
			}
			return Some(SourceMetadata {
				pixel_aspect: Some(video.pixel_aspect_ratio.to_f64())
					.filter(|v| v.is_finite() && *v > 0.),
				frame_rate: video.frame_rate.to_f64(),
				duration_seconds: stream.duration.to_f64(),
				pixel_format: video.pixel_format,
				channels: video.channels,
			});
		}
		let connections = graph.input_connections(id);
		let [(upstream, _, _)] = connections.as_slice() else {
			return None;
		};
		id = *upstream;
	}
	None
}

pub(super) fn block_interval(graph: &Graph, id: NodeId, rate: f64) -> Option<[f64; 2]> {
	let block = graph.get(id)?.behavior.as_any()?;
	if let Some(clip) = block.downcast_ref::<ClipBlockBehavior>() {
		let start = clip.core.media_in.to_f64();
		let span = clip.core.length().to_f64();
		let offset = if clip.core.reversed { span } else { 0.0 };
		let first = start + offset;
		// Sample the last timeline frame before applying speed and reversal.
		let last_tick = ((span * rate - 1e-9).ceil() - 1.).max(0.) / rate;
		let last =
			first + last_tick * clip.core.speed * if clip.core.reversed { -1.0 } else { 1.0 };
		return Some([first.min(last), first.max(last) + 1. / rate]);
	}
	let core = if let Some(t) = block.downcast_ref::<TransitionBlockBehavior>() {
		&t.core
	} else {
		&block.downcast_ref::<AdjustmentBlockBehavior>()?.core
	};
	Some([core.in_().to_f64(), core.out().to_f64()])
}

#[test]
fn graph_preserves_original_stream_rate_and_interval() {
	use quercus_core::Rational;
	use quercus_node::{block, footage::StreamInfo, value::VideoParams};
	let project = quercus_node::project::Project::new();
	let graph = &mut project.lock().unwrap().graph;
	let (core, mut behavior) = FootageBehavior::create();
	behavior
		.as_any_mut()
		.unwrap()
		.downcast_mut::<FootageBehavior>()
		.unwrap()
		.streams
		.push(StreamInfo {
			index: 0,
			is_video: true,
			audio: None,
			duration: Rational::new(5, 1),
			video: Some(VideoParams {
				frame_rate: Rational::new(25, 1),
				pixel_format: 0,
				channels: 3,
				..Default::default()
			}),
		});
	let source = graph.add_node(core, behavior);
	let (core, behavior) = block::clip_create();
	let clip = graph.add_node(core, behavior);
	graph
		.connect(source, clip, block::clip_input::TEXTURE_INPUT, -1)
		.unwrap();
	let metadata = ClipMetadata::for_graph(Some([1., 3.]), Some((graph, clip)));
	let stream = &metadata.sources[block::clip_input::TEXTURE_INPUT];
	assert_eq!(
		(
			metadata.interval,
			stream.frame_rate,
			stream.duration_seconds
		),
		(Some([1., 3.]), 25., 5.)
	);
}

#[test]
fn reversed_interval_includes_first_sample() {
	let project = quercus_node::project::Project::new();
	let graph = &mut project.lock().unwrap().graph;
	let (core, mut behavior) = quercus_node::block::clip_create();
	let clip = behavior
		.as_any_mut()
		.unwrap()
		.downcast_mut::<ClipBlockBehavior>()
		.unwrap();
	clip.core
		.set_length_and_media_out(quercus_core::Rational::new(1, 1));
	clip.core.reversed = true;
	let node = graph.add_node(core, behavior);
	let [start, end] = block_interval(graph, node, 30.).unwrap();
	assert!((start * 30. - 1.).abs() < 1e-8);
	assert!((end * 30. - 31.).abs() < 1e-8);
}
