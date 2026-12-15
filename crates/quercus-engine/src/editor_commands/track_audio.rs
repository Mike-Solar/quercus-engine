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

//! Audio track effect-chain queries and undoable commands.
//!
//! Track audio effects live directly on [`TrackBehavior::audio_effects`] and
//! persist in `.ove` project XML alongside the track's blocks and flags.
//! Every undo closure snapshots only `Vec<ClipAudioEffect>`, leaving unrelated
//! track fields (`blocks`, `height`, `solo`, `muted`, `locked`) untouched.

use super::media::push_command;
use super::prelude::*;
use super::project::{lock, track_behavior};
use quercus_node::block::ClipAudioEffect;
use quercus_node::value::NodeValue;

/// Validate `track` is an audio track and return a clone of its effect chain.
fn audio_track_effects(graph: &Graph, track: NodeId) -> Result<Vec<ClipAudioEffect>, String> {
	let behavior =
		track_behavior(graph, track).ok_or_else(|| "the node is not a track".to_string())?;
	if behavior.kind != TrackType::Audio {
		return Err("track audio effects are only supported on audio tracks".to_string());
	}
	Ok(behavior.audio_effects.clone())
}

/// Replace only `TrackBehavior::audio_effects` on `track` and mark the project
/// modified.
fn set_track_audio_effects(project: &ProjectRef, track: NodeId, effects: &[ClipAudioEffect]) {
	let mut guard = lock(project);
	if let Some(behavior) = guard
		.graph
		.get_mut(track)
		.and_then(|entry| entry.behavior.as_any_mut())
		.and_then(|behavior| behavior.downcast_mut::<TrackBehavior>())
	{
		behavior.audio_effects = effects.to_vec();
		guard.modified = true;
	}
}

/// Apply `update` to a cloned track effect chain and push one undo row when
/// anything changed.
fn update_track_audio_effects(
	project: &ProjectRef,
	track: NodeId,
	label: &'static str,
	update: impl FnOnce(&mut Vec<ClipAudioEffect>) -> Result<bool, String>,
) -> Result<(), String> {
	let (old, new) = {
		let guard = lock(project);
		let old = audio_track_effects(&guard.graph, track)?;
		let mut new = old.clone();
		if !update(&mut new)? {
			return Ok(());
		}
		(old, new)
	};
	if old == new {
		return Ok(());
	}
	let redo_project = project.clone();
	let undo_project = project.clone();
	push_command(
		quercus_undo::undocommand::UndoCommand::from_closures(
			move || set_track_audio_effects(&redo_project, track, &new),
			move || set_track_audio_effects(&undo_project, track, &old),
		),
		label,
	)
}

/// Read an audio track's current effect chain.
///
/// # Errors
///
/// Returns `Err` when `track` is stale, not a track, or not an audio track.
pub fn track_audio_effects(
	project: &ProjectRef,
	track: NodeId,
) -> Result<Vec<ClipAudioEffect>, String> {
	let guard = lock(project);
	audio_track_effects(&guard.graph, track)
}

/// Read one static scalar parameter of an audio track effect entry.
///
/// Returns `None` when `track` is invalid or not an audio track, `index` is
/// out of range, `input_id` is empty after trimming, or `input_id` is not
/// stored on that effect.
pub fn track_audio_effect_param(
	project: &ProjectRef,
	track: NodeId,
	index: usize,
	input_id: &str,
) -> Option<f64> {
	let input_id = input_id.trim();
	if input_id.is_empty() {
		return None;
	}
	track_audio_effects(project, track)
		.ok()?
		.get(index)?
		.param(input_id)
		.map(NodeValue::to_double)
}

/// Attach an audio effect to an audio track at `index` (clamped to the chain
/// length) as one undo row.
pub fn add_track_audio_effect(
	project: &ProjectRef,
	track: NodeId,
	type_id: &str,
	index: usize,
) -> Result<(), String> {
	let type_id = type_id.trim();
	if type_id.is_empty() {
		return Err("track audio effect type id must not be empty".into());
	}
	if type_id.len() >= 128 {
		return Err("track audio effect type id must be shorter than 128 bytes".into());
	}
	if type_id.as_bytes().contains(&0) {
		return Err("track audio effect type id must not contain NUL bytes".into());
	}
	let effect = ClipAudioEffect::new(type_id);
	update_track_audio_effects(project, track, "Add Track Audio Effect", |effects| {
		let index = index.min(effects.len());
		effects.insert(index, effect);
		Ok(true)
	})
}

/// Remove one entry of an audio track's effect chain as one undo row.
pub fn remove_track_audio_effect(
	project: &ProjectRef,
	track: NodeId,
	index: usize,
) -> Result<(), String> {
	update_track_audio_effects(project, track, "Remove Track Audio Effect", |effects| {
		if index >= effects.len() {
			return Err("track audio effect index out of range".into());
		}
		effects.remove(index);
		Ok(true)
	})
}

/// Enable or disable one entry of an audio track's effect chain as one undo
/// row. Setting the state the effect already has is a no-op and pushes no undo
/// row.
pub fn set_track_audio_effect_enabled(
	project: &ProjectRef,
	track: NodeId,
	index: usize,
	enabled: bool,
) -> Result<(), String> {
	update_track_audio_effects(
		project,
		track,
		"Set Track Audio Effect Enabled",
		|effects| {
			let effect = effects
				.get_mut(index)
				.ok_or_else(|| "track audio effect index out of range".to_string())?;
			if effect.enabled == enabled {
				return Ok(false);
			}
			effect.enabled = enabled;
			Ok(true)
		},
	)
}

/// Set one static float parameter of an audio track effect entry as one undo
/// row. Writing the value the parameter already has is a no-op and pushes no
/// undo row.
pub fn set_track_audio_effect_param(
	project: &ProjectRef,
	track: NodeId,
	index: usize,
	input_id: &str,
	value: f64,
) -> Result<(), String> {
	let input_id = input_id.trim();
	if input_id.is_empty() {
		return Err("track audio effect input id must not be empty".into());
	}
	if !value.is_finite() {
		return Err("track audio effect parameter must be finite".into());
	}
	let input_id = input_id.to_string();
	update_track_audio_effects(project, track, "Set Track Audio Effect Param", |effects| {
		let effect = effects
			.get_mut(index)
			.ok_or_else(|| "track audio effect index out of range".to_string())?;
		if effect.param(&input_id) == Some(&NodeValue::Float(value)) {
			return Ok(false);
		}
		effect.set_param(&input_id, NodeValue::Float(value));
		Ok(true)
	})
}
