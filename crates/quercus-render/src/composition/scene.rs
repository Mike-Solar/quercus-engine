//! Versioned scene documents and compilation to immutable layer stacks.
use super::*;
use quercus_node::keyframe::{Interpolation, Keyframe};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
mod raster;

type Time = [i32; 2];
type Matrix = [[f64; 3]; 2];
fn seconds([n, d]: Time) -> Result<Rational, &'static str> {
	if d <= 0 {
		return Err("invalid denominator");
	}
	Ok(Rational::new(n.into(), d.into()))
}
fn zero() -> Time {
	[0, 1]
}
fn visible() -> bool {
	true
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
	version: u32,
	root: Scene,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene {
	size: [u32; 2],
	duration: Time,
	layers: Vec<Item>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
	id: u64,
	source: Source,
	#[serde(default = "visible")]
	enabled: bool,
	#[serde(default = "zero")]
	start: Time,
	#[serde(default)]
	end: Option<Time>,
	#[serde(default = "zero")]
	source_in: Time,
	#[serde(default)]
	parent: Option<u64>,
	#[serde(default)]
	blend: Blend,
	#[serde(default)]
	matte: Option<Matte>,
	#[serde(default)]
	curves: BTreeMap<String, Vec<Point>>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Source {
	Null,
	Solid { size: [u32; 2], rgba: [u8; 4] },
	Media { size: [u32; 2], name: String },
	Comp(Scene),
}
#[derive(Serialize, Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Blend {
	#[default]
	Normal,
	Multiply,
	Screen,
	Add,
}
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Matte {
	Alpha,
	InvertedAlpha,
	Luma,
	InvertedLuma,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
	time: Time,
	value: f64,
	#[serde(default)]
	mode: Mode,
	#[serde(default)]
	incoming: (f64, f64),
	#[serde(default)]
	outgoing: (f64, f64),
}
#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum Mode {
	Hold,
	#[default]
	Linear,
	Bezier,
}

struct Content {
	kind: Kind,
	parent: Option<u64>,
	blend: Blend,
	matte: Option<Matte>,
}
enum Kind {
	Null,
	Solid([u32; 2], [u8; 4]),
	Media([u32; 2], String),
	Comp(Composition<Content>),
}

fn bytes([w, h]: [u32; 2]) -> Result<usize, &'static str> {
	let pixels = u64::from(w) * u64::from(h);
	if pixels == 0 || pixels > 4096 * 4096 {
		return Err("invalid frame size");
	}
	Ok(pixels as usize * 4)
}

impl Scene {
	fn compile(self, depth: u8) -> Result<Composition<Content>, &'static str> {
		if depth > 12 || self.layers.len() > 4096 {
			return Err("scene limit exceeded");
		}
		bytes(self.size)?;
		let mut layers = Vec::new();
		let mut seen = HashSet::new();
		for item in self.layers {
			if item.parent.is_some_and(|id| !seen.contains(&id))
				|| (item.matte.is_some() && layers.is_empty())
			{
				return Err("missing preceding parent or matte");
			}
			seen.insert(item.id);
			let mut t = Transform::default();
			for (name, keys) in item.curves {
				let track = match name.as_str() {
					"x" => &mut t.position[0],
					"y" => &mut t.position[1],
					"anchor_x" => &mut t.anchor[0],
					"anchor_y" => &mut t.anchor[1],
					"scale_x" => &mut t.scale[0],
					"scale_y" => &mut t.scale[1],
					"rotation" => &mut t.rotation,
					"opacity" => &mut t.opacity,
					_ => return Err("unknown property"),
				};
				for k in keys {
					let time = seconds(k.time)?;
					if track.keys().last().is_some_and(|prev| prev.time >= time) {
						return Err("unordered keys");
					}
					track.set_key(Keyframe {
						time,
						value: NodeValue::Float(k.value),
						interpolation: match k.mode {
							Mode::Linear => Interpolation::Linear,
							Mode::Bezier => Interpolation::Bezier,
							Mode::Hold => Interpolation::Hold,
						},
						bezier_in: k.incoming,
						bezier_out: k.outgoing,
					});
				}
			}
			let kind = match item.source {
				Source::Null => Kind::Null,
				Source::Comp(s) => Kind::Comp(s.compile(depth + 1)?),
				Source::Solid { size, rgba } => {
					bytes(size)?;
					Kind::Solid(size, rgba)
				}
				Source::Media { size, name } => {
					bytes(size)?;
					Kind::Media(size, name)
				}
			};
			layers.push(Layer {
				id: item.id,
				source: Content {
					kind,
					parent: item.parent,
					blend: item.blend,
					matte: item.matte,
				},
				enabled: item.enabled,
				start: seconds(item.start)?,
				end: seconds(item.end.unwrap_or(self.duration))?,
				source_in: seconds(item.source_in)?,
				transform: t,
			});
		}
		Composition::new(self.size, seconds(self.duration)?, layers)
			.map_err(|_| "invalid composition")
	}
}

/// A validated version-one composition, independent of playback state.
pub struct Project {
	root: Composition<Content>,
	json: Vec<u8>,
}
impl Project {
	/// Validate and compile a UTF-8 JSON document.
	pub fn load(data: &[u8]) -> Result<Self, &'static str> {
		let doc: Document = serde_json::from_slice(data).map_err(|_| "invalid document")?;
		if doc.version != 1 {
			return Err("unsupported version");
		}
		let json = serde_json::to_vec(&doc).map_err(|_| "serialization failed")?;
		Ok(Self {
			root: doc.root.compile(0)?,
			json,
		})
	}
	/// Save a normalized standalone document including all nested scenes.
	pub fn save(&self) -> &[u8] {
		&self.json
	}
}
