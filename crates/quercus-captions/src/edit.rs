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

use super::{Captions, Cue, Id, Track};

/// Caption edits never ripple unrelated tracks. Times are sequence ticks.
#[derive(Clone, Debug)]
pub enum Edit {
	Add(Track),
	Rename(Id, String, String),
	Duplicate(Id),
	Remove(Id, bool),
	Reorder(Id, usize),
	Isolate(Id),
	Insert(Id, Cue),
	Replace(Id, Cue),
	Delete(Vec<Id>),
	Move {
		ids: Vec<Id>,
		primary: Id,
		destination: Id,
		delta: i64,
		copy: bool,
	},
}
impl Captions {
	fn index(&self, id: Id) -> Result<usize, String> {
		self.tracks
			.iter()
			.position(|t| t.id == id)
			.ok_or_else(|| "Missing subtitle track".into())
	}
	pub fn locate(&self, id: Id) -> Option<(usize, usize)> {
		self.tracks
			.iter()
			.enumerate()
			.find_map(|(i, t)| t.cues.iter().position(|c| c.id == id).map(|j| (i, j)))
	}
	pub fn edited(&self, edit: Edit) -> Result<Self, String> {
		let mut out = self.clone();
		let tracks = &mut out.tracks;
		match edit {
			Edit::Add(t) => tracks.push(t),
			Edit::Rename(id, name, language) => {
				let t = &mut tracks[self.index(id)?];
				t.name = name;
				t.language = language;
			}
			Edit::Duplicate(id) => {
				let i = self.index(id)?;
				let mut t = tracks[i].clone();
				t.id = Id::new_v4();
				t.name.push_str(" (2)");
				t.locked = false;
				for c in &mut t.cues {
					c.id = Id::new_v4()
				}
				tracks.insert(i + 1, t);
			}
			Edit::Remove(id, confirmed) => {
				let i = self.index(id)?;
				if !confirmed && !tracks[i].cues.is_empty() {
					return Err("Confirm removal of all cues on this track".into());
				}
				tracks.remove(i);
			}
			Edit::Reorder(id, index) => {
				let i = self.index(id)?;
				if tracks[i].locked || index >= tracks.len() {
					return Err("Invalid or locked destination".into());
				}
				let t = tracks.remove(i);
				tracks.insert(index, t);
			}
			Edit::Isolate(id) => {
				self.index(id)?;
				let restore = tracks.iter().any(|t| t.restore_visibility.is_some());
				for t in tracks {
					if restore {
						if let Some(v) = t.restore_visibility.take() {
							t.visible = v
						}
					} else {
						t.restore_visibility = Some(t.visible);
						t.visible = t.id == id;
					}
				}
			}
			Edit::Insert(id, c) => tracks[self.index(id)?].cues.push(c),
			Edit::Replace(id, c) => {
				let (i, j) = self.locate(c.id).ok_or("Missing subtitle")?;
				tracks[i].cues.remove(j);
				tracks[self.index(id)?].cues.push(c)
			}
			Edit::Delete(ids) => {
				for id in ids {
					let (i, j) = out.locate(id).ok_or("Missing subtitle")?;
					out.tracks[i].cues.remove(j);
				}
			}
			Edit::Move {
				ids,
				primary,
				destination,
				delta,
				copy,
			} => {
				let target = self.index(destination)?;
				if !ids.contains(&primary) {
					return Err("Missing primary subtitle".into());
				}
				let mut moved = Vec::new();
				for id in ids {
					let (i, j) = out.locate(id).ok_or("Missing subtitle")?;
					let lane = &mut out.tracks[i];
					if lane.locked {
						return Err("Unlock the source track first".into());
					}
					let mut c = if copy {
						let mut c = lane.cues[j].clone();
						c.id = Id::new_v4();
						c
					} else {
						lane.cues.remove(j)
					};
					c.start = c.start.saturating_add(delta);
					c.end = c.end.saturating_add(delta);
					moved.push((if id == primary { target } else { i }, c));
				}
				for (i, c) in moved {
					out.tracks[i].cues.push(c)
				}
			}
		}
		for t in &mut out.tracks {
			t.cues.sort_by_key(|c| c.start)
		}
		self.check_edit(&out)?;
		Ok(out)
	}
}

#[test]
fn multi_track_commands() {
	let mut a = Track::new("A", "zh");
	let mut b = Track::new("B", "en");
	let mut c = Track::new("C", "en");
	b.visible = false;
	c.locked = true;
	let x = Cue::new(0, 8, "甲");
	let y = Cue::new(8, 12, "乙");
	a.cues = vec![x.clone(), y.clone()];
	let doc = Captions {
		tracks: vec![a.clone(), b.clone(), c.clone()],
	};
	let solo = doc.edited(Edit::Isolate(b.id)).unwrap();
	assert_eq!(
		solo.tracks.iter().map(|t| t.visible).collect::<Vec<_>>(),
		[false, true, false]
	);
	assert_eq!(solo.edited(Edit::Isolate(b.id)).unwrap(), doc);
	assert!(doc.edited(Edit::Remove(a.id, false)).is_err());
	assert!(doc.edited(Edit::Remove(c.id, true)).is_err());
	let drag = |destination, copy| Edit::Move {
		ids: vec![x.id, y.id],
		primary: x.id,
		destination,
		delta: 4,
		copy,
	};
	assert!(doc.edited(drag(c.id, false)).is_err());
	assert!(doc.edited(drag(a.id, true)).is_err());
	let moved = doc.edited(drag(b.id, false)).unwrap();
	assert_eq!(moved.tracks[1].active(4).unwrap().id, x.id);
	assert_eq!(moved.tracks[0].active(12).unwrap().id, y.id);
	let dup = doc.edited(Edit::Duplicate(a.id)).unwrap();
	assert_ne!(dup.tracks[1].cues[0].id, x.id);
	assert_eq!(
		dup.edited(Edit::Remove(dup.tracks[1].id, true)).unwrap(),
		doc
	);
}
