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

//! Native subtitle lanes. Times are integer ticks of the owning sequence's
//! rational video time base. Track order is back to front.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
pub use uuid::Uuid as Id;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
	/// Row-major, top left = 0, bottom right = 8.
	pub anchor: u8,
	/// Paragraph alignment (left, center, right).
	pub align: u8,
	/// Offsets, width and margins in fractions of the displayed aperture.
	pub x: f64,
	pub y: f64,
	pub width: f64,
	pub margin_x: f64,
	pub margin_y: f64,
}
impl Default for Layout {
	fn default() -> Self {
		Self {
			anchor: 7,
			align: 1,
			x: 0.,
			y: 0.,
			width: 0.9,
			margin_x: 0.05,
			margin_y: 0.05,
		}
	}
}
impl Layout {
	pub fn valid(&self) -> bool {
		self.anchor < 9
			&& self.align < 3
			&& self.x.abs() <= 1.
			&& self.y.abs() <= 1.
			&& (0.0..0.5).contains(&self.margin_x)
			&& (0.0..0.5).contains(&self.margin_y)
			&& self.width > 0.
			&& self.width <= 1.
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
	pub weight: u16,
	pub italic: bool,
	pub underline: bool,
	pub spacing: f64,
	pub leading: f64,
	pub padding: f64,
	pub wrap: bool,
	pub effects: Appearance,
	pub animation: Animation,
	pub font: String,
	pub size: f64,
	pub rgba: [u8; 4],
}
impl Default for Style {
	fn default() -> Self {
		Self {
			weight: 400,
			italic: false,
			underline: false,
			spacing: 0.,
			leading: 1.2,
			padding: 0.,
			wrap: true,
			effects: Default::default(),
			animation: Default::default(),
			font: String::new(),
			size: 0.05,
			rgba: [255; 4],
		}
	}
}
impl Style {
	fn valid(&self) -> bool {
		self.design_valid() && self.size > 0. && self.size <= 1. && !self.font.contains('\0')
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cue {
	#[serde(default)]
	pub spans: Vec<Span>,
	#[serde(default)]
	pub words: Vec<WordTime>,
	#[serde(default)]
	pub suppressed: bool,
	#[serde(default)]
	pub source: Option<SourceLink>,
	#[serde(default)]
	pub external_id: String,
	#[serde(default)]
	pub actor: String,
	#[serde(default)]
	pub vtt_box: bool,
	#[serde(default)]
	pub note: String,
	#[serde(default)]
	pub ass_margins: Option<[f64; 2]>,
	#[serde(default)]
	pub ass_layer: i32,
	#[serde(default)]
	pub ass_style: String,
	pub id: Id,
	pub start: i64,
	pub end: i64,
	pub text: String,
	pub layout: Option<Layout>,
	pub style: Option<Style>,
}
impl Cue {
	pub fn new(start: i64, end: i64, text: impl Into<String>) -> Self {
		Self {
			id: Id::new_v4(),
			start,
			end,
			spans: vec![],
			words: vec![],
			suppressed: false,
			source: None,
			external_id: String::new(),
			actor: String::new(),
			note: String::new(),
			vtt_box: false,
			ass_layer: 0,
			ass_margins: None,
			ass_style: String::new(),
			text: text.into(),
			layout: None,
			style: None,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
	#[serde(default)]
	pub link: Option<String>,
	#[serde(default)]
	pub presets: std::collections::BTreeMap<String, Style>,
	pub id: Id,
	pub name: String,
	pub language: String,
	pub visible: bool,
	#[serde(default)]
	pub restore_visibility: Option<bool>,
	pub locked: bool,
	pub layout: Layout,
	pub style: Style,
	pub cues: Vec<Cue>,
}
impl Track {
	pub fn new(name: impl Into<String>, language: impl Into<String>) -> Self {
		Self {
			id: Id::new_v4(),
			link: None,
			presets: Default::default(),
			name: name.into(),
			language: language.into(),
			visible: true,
			restore_visibility: None,
			locked: false,
			layout: Layout::default(),
			style: Style::default(),
			cues: vec![],
		}
	}
	pub fn active(&self, tick: i64) -> Option<&Cue> {
		let index = self.cues.partition_point(|c| c.end <= tick);
		self.cues.get(index).filter(|c| c.start <= tick)
	}
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Captions {
	pub tracks: Vec<Track>,
}
impl Captions {
	pub fn end(&self) -> i64 {
		self.tracks
			.iter()
			.filter_map(|t| t.cues.last())
			.map(|c| c.end)
			.max()
			.unwrap_or(0)
	}
	pub fn validate(&self) -> Result<(), String> {
		let mut ids = HashSet::new();
		for t in &self.tracks {
			if t.id.is_nil()
				|| !ids.insert(t.id)
				|| !t.layout.valid()
				|| !t.style.valid()
				|| t.presets
					.iter()
					.any(|(k, v)| k.trim().is_empty() || !v.valid())
				|| t.name.trim().is_empty()
				|| t.name.contains('\0')
				|| t.language.split('-').any(|s| {
					s.is_empty() || s.len() > 8 || !s.bytes().all(|b| b.is_ascii_alphanumeric())
				}) {
				return Err(format!("Invalid subtitle track {}", t.name));
			}
			let mut end = 0;
			for c in &t.cues {
				if c.start < end {
					return Err(format!(
						"{}: cue at {} must start at or after {}",
						t.name, c.start, end
					));
				}
				if !c.span_valid()
					|| c.end <= c.start
					|| c.end > i32::MAX as i64
					|| c.id.is_nil()
					|| !ids.insert(c.id)
					|| c.text.contains('\0')
					|| c.layout.as_ref().is_some_and(|v| !v.valid())
					|| c.style.as_ref().is_some_and(|v| !v.valid())
				{
					return Err(format!("{}: invalid cue at {}", t.name, c.start));
				}
				end = c.end;
			}
		}
		Ok(())
	}
	pub fn check_edit(&self, next: &Self) -> Result<(), String> {
		next.validate()?;
		for t in self.tracks.iter().filter(|t| t.locked) {
			let mut allowed = t.clone();
			if let Some(n) = next.tracks.iter().find(|n| n.id == t.id) {
				allowed.visible = n.visible;
				allowed.restore_visibility = n.restore_visibility;
				allowed.locked = n.locked;
				if &allowed == n {
					continue;
				}
			}
			return Err(format!("Unlock {} first", t.name));
		}
		Ok(())
	}
	pub fn encode(&self) -> String {
		serde_json::to_string(self).expect("serializable caption fields")
	}
	pub fn decode(bytes: &[u8]) -> Result<Self, String> {
		let v: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
		v.validate()?;
		Ok(v)
	}
}

mod edit;
pub use edit::Edit;

impl Layout {
	/// Normalized origin of a measured paragraph in the displayed aperture.
	/// A short line hugs its anchor rather than occupying the entire wrap width.
	pub fn origin(&self, width: f64, height: f64) -> (f64, f64) {
		let axis = |slot, extent: f64, margin: f64| match slot {
			0 => margin,
			1 => (1. - extent) * 0.5,
			_ => 1. - margin - extent,
		};
		(
			axis(self.anchor % 3, width, self.margin_x) + self.x,
			axis(self.anchor / 3, height, self.margin_y) + self.y,
		)
	}
}

impl Captions {
	/// None clears the override or resets the track to project defaults.
	pub fn positioned(
		&self,
		cue: Id,
		individual: bool,
		layout: Option<Layout>,
	) -> Result<Self, String> {
		let (i, j) = self.locate(cue).ok_or("Missing caption")?;
		let mut next = self.clone();
		if individual {
			next.tracks[i].cues[j].layout = layout
		} else {
			next.tracks[i].layout = layout.unwrap_or_default()
		}
		self.check_edit(&next)?;
		Ok(next)
	}
}
mod srt;
pub use srt::parse_srt;

/// Snapshot of an enabled Text clip. Conversion copies plain text and timing only.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LegacyText {
	#[serde(default)]
	pub design: Option<String>,
	pub discarded_inputs: Vec<String>,
	pub clip: u64,
	pub start: i64,
	pub end: i64,
	pub text: String,
}
impl LegacyText {
	pub fn cue(&self) -> Cue {
		Cue::new(self.start, self.end, &self.text)
	}
	pub fn encode(list: &[Self]) -> String {
		serde_json::to_string(list).unwrap()
	}
	pub fn decode(s: &str) -> Option<Vec<Self>> {
		serde_json::from_str(s).ok()
	}
}
mod delivery;
pub use delivery::{Delivery, Matroska, StagedSidecars, SubtitleStream};
mod author;
pub use author::*;

mod design;
pub use design::*;
mod quality;
pub use quality::*;
mod interchange;
pub use interchange::*;
mod generate;
pub use generate::*;
