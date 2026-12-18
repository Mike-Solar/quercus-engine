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

use super::*;
use quercus_node::{
	block::{
		AdjustmentBlockBehavior, ClipBlockBehavior, GapBlockBehavior, TransitionBlockBehavior,
	},
	error::Error,
	graph::Graph,
	sequence::SequenceBehavior,
	serializer::{install_plugin_loader, PluginLoader},
	track::{TrackBehavior, TrackListBehavior},
};
use quercus_render::eval::{ClipMetadata, ProjectMetadata};

static SCHEMAS: OnceLock<Mutex<HashMap<String, NodeCore>>> = OnceLock::new();

pub(super) fn remember_schema(name: &str, core: NodeCore) {
	SCHEMAS
		.get_or_init(Default::default)
		.lock()
		.unwrap_or_else(|e| e.into_inner())
		.insert(name.to_owned(), core);
	install_plugin_loader(PluginLoader {
		schema: |name| {
			SCHEMAS
				.get()?
				.lock()
				.unwrap_or_else(|e| e.into_inner())
				.get(name)
				.cloned()
		},
		bind,
	});
}

fn behavior<T: 'static>(graph: &Graph, id: NodeId) -> Option<&T> {
	graph.get(id)?.behavior.as_any()?.downcast_ref()
}

fn end(graph: &Graph, id: NodeId) -> Option<f64> {
	let any = graph.get(id)?.behavior.as_any()?;
	macro_rules! block {
		($kind:ty) => {
			if let Some(b) = any.downcast_ref::<$kind>() {
				return Some(b.core.out().to_f64());
			}
		};
	}
	block!(ClipBlockBehavior);
	block!(GapBlockBehavior);
	block!(AdjustmentBlockBehavior);
	block!(TransitionBlockBehavior);
	None
}

fn bind(graph: &mut Graph, pending: &[(NodeId, String)]) -> quercus_node::error::Result<()> {
	// A shared node has one inspector instance. Choose the first owner in
	// document order. Actual render jobs always carry their own snapshot.
	let interactive = crate::host::current_project_metadata().interactive;
	let mut owners = HashMap::new();
	let mut upstream: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
	for (from, to, _, _) in graph.output_connections_all() {
		upstream.entry(to).or_default().push(from);
	}
	for id in graph.node_ids() {
		let Some(sequence) = behavior::<SequenceBehavior>(graph, id) else {
			continue;
		};
		let blocks: Vec<_> = sequence
			.track_lists
			.iter()
			.filter_map(|&id| behavior::<TrackListBehavior>(graph, id))
			.flat_map(|list| &list.tracks)
			.filter_map(|&id| behavior::<TrackBehavior>(graph, id))
			.flat_map(|track| track.blocks.iter().copied())
			.collect();
		let mut project = ProjectMetadata::for_sequence(sequence, interactive);
		let length = blocks
			.iter()
			.filter_map(|&id| end(graph, id))
			.fold(0.0, f64::max);
		if length > 0.0 {
			project.effect_duration = length;
		}
		for block in blocks {
			let mut stack = vec![block];
			while let Some(node) = stack.pop() {
				if behavior::<SequenceBehavior>(graph, node).is_some() || owners.contains_key(&node)
				{
					continue;
				}
				owners.insert(node, (project, block));
				if let Some(inputs) = upstream.get(&node) {
					stack.extend(inputs);
				}
			}
		}
	}
	for (id, name) in pending {
		let (project, metadata) = if let Some(&(project, block)) = owners.get(id) {
			let input = &graph.get(*id).ok_or(Error::NotFound)?.core.effect_input;
			let source = graph
				.input_connections(*id)
				.into_iter()
				.find(|(_, key, _)| key == input)
				.map(|(node, _, _)| node);
			(
				project,
				ClipMetadata::for_insert(graph, block, source, project.frame_rate),
			)
		} else {
			(
				ProjectMetadata {
					interactive,
					..Default::default()
				},
				ClipMetadata::default(),
			)
		};
		let (_, instance) = crate::host::with_project_metadata(project, || {
			crate::host::with_clip_metadata(metadata, || {
				quercus_node::factory::Factory::global().create_any(name)
			})
		})
		.ok_or_else(|| Error::Failed(format!("could not restore plugin {name}")))?;
		graph.get_mut(*id).ok_or(Error::NotFound)?.behavior = instance;
	}
	Ok(())
}
