//! Resolve only project footage handles, never paths from the shared JSON.
use super::{Playback, Project};
use base64::{Engine, engine::general_purpose::STANDARD};
use quercus_core::{Rational, texture::Texture};
use quercus_node::{footage::FootageBehavior, graph::Graph, id::NodeId};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc, sync::Mutex};

fn bind(graph: &Graph, key: &str) -> Result<Playback, String> {
	let data = graph.compositions().ok_or("Missing Oak Effects project")?;
	let (slots, payload) = data
		.strip_prefix("slots:")
		.and_then(|s| s.split_once(':'))
		.unwrap_or(("", data));
	let refs: Vec<_> = slots
		.split(',')
		.map(|s| s.parse::<u64>().ok().and_then(NodeId::from_identity))
		.collect();
	let json = STANDARD.decode(payload).map_err(|e| e.to_string())?;
	let doc: Value = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
	let scene = doc["Scenes"]
		.as_array()
		.and_then(|a| a.iter().find(|s| s["Id"].as_str() == Some(key)))
		.ok_or("Missing linked composition")?;
	let project =
		Project::load(&serde_json::to_vec(&scene["Document"]).map_err(|e| e.to_string())?)?;
	let mut paths = HashMap::new();
	for (name, value) in doc["Media"]
		.as_object()
		.ok_or("Invalid composition bindings")?
	{
		let Some(id) = value
			.as_u64()
			.and_then(|n| usize::try_from(n).ok())
			.and_then(|i| refs.get(i))
			.copied()
			.flatten()
		else {
			continue;
		};
		if let Some(f) = graph
			.get(id)
			.and_then(|e| e.behavior.as_any())
			.and_then(|b| b.downcast_ref::<FootageBehavior>())
		{
			paths.insert(name, &f.filename);
		}
	}
	Playback::new(
		Arc::new(project),
		&serde_json::to_vec(&paths).map_err(|e| e.to_string())?,
		0,
	)
}

// Lease players across render threads. Keep no media handles or GPU
// references alive past release_cached_decoders. Never render under the lock.
type Entry = (u64, String, Playback);
static PLAYERS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
fn pool() -> std::sync::MutexGuard<'static, Vec<Entry>> {
	PLAYERS.lock().unwrap_or_else(|e| e.into_inner())
}
pub(crate) fn clear() {
	let retired = std::mem::take(&mut *pool());
	drop(retired);
}
pub(crate) fn sample(graph: &Graph, key: &str, time: Rational) -> Result<Texture, String> {
	let epoch = graph.render_epoch();
	let hit = {
		let mut cache = pool();
		cache
			.iter()
			.position(|p| p.0 == epoch && p.1 == key)
			.map(|i| cache.remove(i))
	};
	let mut entry = match hit {
		Some(entry) => entry,
		None => (epoch, key.to_owned(), bind(graph, key)?),
	};
	let frame = entry.2.timeline_frame(time)?;
	let mut cache = pool();
	let retired = (cache.len() >= 4).then(|| cache.remove(0));
	cache.push(entry);
	drop(cache);
	drop(retired);
	Ok(frame)
}
