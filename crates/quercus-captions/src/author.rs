use super::*;
pub use unicode_segmentation::UnicodeSegmentation;
#[derive(Debug, Clone)]
pub enum Change {
	Split { frame: i64, caret: usize },
	Merge { newline: bool },
	Gap(i64),
	Offset(i64),
	Replace(String, String),
}
impl Captions {
	/// Preview an atomic edit. Caret is a UTF-8 byte offset, frames are half-open.
	pub fn change(&self, ids: &[Id], change: Change) -> Result<Self, String> {
		let selected: HashSet<_> = ids.iter().copied().collect();
		if selected.is_empty() || selected.len() != ids.len() {
			return Err("Select cues".into());
		}
		let mut next = self.clone();
		let single = || {
			if ids.len() == 1 {
				self.locate(ids[0]).ok_or("Missing cue")
			} else {
				Err("Select one cue")
			}
		};
		match change {
			Change::Split { frame, caret } => {
				let (i, j) = single()?;
				let row = &mut next.tracks[i].cues;
				let c = &mut row[j];
				if frame <= c.start
					|| frame >= c.end
					|| caret == 0
					|| !c.text.grapheme_indices(true).any(|(p, _)| p == caret)
				{
					return Err("Place the caret and playhead inside the cue".into());
				}
				if !c.spans.is_empty() || !c.words.is_empty() {
					return Err("Clear word times or span overrides before splitting".into());
				}
				let mut tail = c.clone();
				tail.id = Id::new_v4();
				tail.start = frame;
				tail.text = c.text.split_off(caret);
				c.end = frame;
				row.insert(j + 1, tail);
			}
			Change::Merge { newline } => {
				let (i, j) = single()?;
				let row = &mut next.tracks[i].cues;
				let right = row.get(j + 1).ok_or("No next cue")?;
				if !right.words.is_empty()
					|| !row[j].words.is_empty()
					|| !right.spans.is_empty()
					|| !row[j].spans.is_empty()
					|| right.suppressed != row[j].suppressed
					|| right.style != row[j].style
					|| right.layout != row[j].layout
				{
					return Err("Resolve different overrides first".into());
				}
				let b = row.remove(j + 1);
				let a = &mut row[j];
				a.end = b.end;
				a.text.push(if newline { '\n' } else { ' ' });
				a.text.push_str(&b.text);
			}
			Change::Gap(delta) => {
				if delta <= 0 {
					return Err("Gap must be positive".into());
				}
				let (i, j) = single()?;
				for c in &mut next.tracks[i].cues[j..] {
					c.start = c.start.saturating_add(delta);
					c.end = c.end.saturating_add(delta);
				}
			}
			op => {
				let mut count = 0;
				for t in &mut next.tracks {
					for c in &mut t.cues {
						if !selected.contains(&c.id) {
							continue;
						}
						count += 1;
						match &op {
							Change::Offset(delta) => {
								c.start = c.start.saturating_add(*delta);
								c.end = c.end.saturating_add(*delta);
							}
							Change::Replace(find, replace) if !find.is_empty() => {
								let boundaries: HashSet<_> = c
									.text
									.grapheme_indices(true)
									.map(|(i, _)| i)
									.chain([c.text.len()])
									.collect();
								if c.text.match_indices(find).any(|(p, v)| {
									!boundaries.contains(&p) || !boundaries.contains(&(p + v.len()))
								}) {
									return Err("Cannot replace part of a grapheme".into());
								}
								let changed = c.text.replace(find, replace);
								if c.text != changed {
									c.revise_text(changed)?;
								}
							}
							_ => return Err("Enter search text".into()),
						}
					}
					t.cues.sort_by_key(|c| c.start);
				}
				if count != ids.len() {
					return Err("Selection changed".into());
				}
			}
		}
		self.check_edit(&next)?;
		Ok(next)
	}
}
#[test]
fn authoring() {
	let mut d = Captions::default();
	for lang in ["zh", "ar"] {
		let mut t = Track::new(lang, lang);
		t.cues.push(Cue::new(10, 30, "👩‍💻你好，\né"));
		d.tracks.push(t)
	}
	let ids = d.tracks.iter().map(|t| t.cues[0].id).collect::<Vec<_>>();
	assert!(d
		.change(
			&ids[..1],
			Change::Split {
				frame: 20,
				caret: 4
			}
		)
		.is_err());
	assert!(d
		.change(&ids, Change::Replace("e".into(), "E".into()))
		.is_err());
	let a = d
		.change(
			&ids[..1],
			Change::Split {
				frame: 20,
				caret: "👩‍💻".len(),
			},
		)
		.unwrap();
	assert_eq!(a.tracks[0].cues[1].text, "你好，\né");
	let b = a
		.change(&ids[..1], Change::Merge { newline: true })
		.unwrap();
	assert_eq!(b.tracks[0].cues[0].text, "👩‍💻\n你好，\né");
	assert_eq!(b.change(&ids, Change::Offset(5)).unwrap().end(), 35);
	assert_eq!(b.change(&ids[..1], Change::Gap(3)).unwrap().end(), 33);
	d.tracks[1].locked = true;
	assert!(d.change(&ids, Change::Offset(2)).is_err());
}
