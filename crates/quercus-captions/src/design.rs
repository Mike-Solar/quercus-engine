use super::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
	pub bypass: bool,
	pub stroke: f64,
	pub stroke_color: [u8; 4],
	pub glow: f64,
	pub glow_color: [u8; 4],
	pub shadow: [f64; 2],
	pub softness: f64,
	pub shadow_color: [u8; 4],
	pub background: [u8; 4],
	pub per_line: bool,
	pub radius: f64,
}
impl Default for Appearance {
	fn default() -> Self {
		Self {
			bypass: false,
			stroke: 0.,
			stroke_color: [0, 0, 0, 255],
			glow: 0.,
			glow_color: [255, 255, 255, 180],
			shadow: [0.; 2],
			softness: 0.,
			shadow_color: [0, 0, 0, 0],
			background: [0; 4],
			per_line: false,
			radius: 0.,
		}
	}
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Motion {
	#[default]
	Still,
	Fade,
	Slide,
	Reveal,
	Highlight,
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Unit {
	#[default]
	Grapheme,
	Word,
	Line,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Animation {
	pub motion: Motion,
	pub unit: Unit,
	pub duration: i64,
	pub smooth: bool,
	pub reverse: bool,
	pub distance: f64,
	pub color: [u8; 4],
	pub first: usize,
	pub last: usize,
}
impl Default for Animation {
	fn default() -> Self {
		Self {
			motion: Motion::Still,
			unit: Unit::Word,
			duration: 12,
			smooth: true,
			reverse: false,
			distance: 0.1,
			color: [255, 212, 0, 255],
			first: 0,
			last: usize::MAX,
		}
	}
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Span {
	pub start: usize,
	pub end: usize,
	pub color: [u8; 4],
	pub weight: u16,
	pub italic: bool,
	pub underline: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WordTime {
	pub start: i64,
	pub end: i64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceLink {
	pub id: Id,
	pub text: String,
	pub start: i64,
	pub end: i64,
}
impl Cue {
	/// Keep unaffected spans at both ends. Never silently discard timing or emphasis.
	pub fn revise_text(&mut self, value: String) -> Result<(), String> {
		let prefix = self
			.text
			.graphemes(true)
			.zip(value.graphemes(true))
			.take_while(|(a, b)| a == b)
			.map(|(a, _)| a.len())
			.sum::<usize>();
		let suffix = self.text[prefix..]
			.graphemes(true)
			.rev()
			.zip(value[prefix..].graphemes(true).rev())
			.take_while(|(a, b)| a == b)
			.map(|(a, _)| a.len())
			.sum::<usize>();
		let mut spans = self.spans.clone();
		for s in &mut spans {
			if s.end <= prefix {
				continue;
			}
			if s.start < self.text.len() - suffix {
				return Err("Reset emphasis before replacing styled text".into());
			}
			s.start = value.len() - (self.text.len() - s.start);
			s.end = value.len() - (self.text.len() - s.end);
		}
		if !self.words.is_empty() && self.text.unicode_words().ne(value.unicode_words()) {
			return Err("Clear word times before editing words".into());
		}
		self.spans = spans;
		self.text = value;
		Ok(())
	}
	pub fn clear_text_metadata(&mut self) {
		self.spans.clear();
		self.words.clear()
	}
	pub fn resolved<'a>(&'a self, t: &'a Track) -> (&'a Style, &'a Layout) {
		(
			self.style.as_ref().unwrap_or(&t.style),
			self.layout.as_ref().unwrap_or(&t.layout),
		)
	}
	pub fn units(&self, unit: Unit) -> Vec<(usize, usize)> {
		match unit {
			Unit::Grapheme => self
				.text
				.grapheme_indices(true)
				.map(|(a, g)| (a, a + g.len()))
				.collect(),
			Unit::Word => self
				.text
				.unicode_word_indices()
				.filter(|(pos, _)| {
					self.actor.is_empty()
						|| !self.text.starts_with(&format!("{}:", self.actor))
						|| *pos > self.actor.len()
				})
				.map(|(a, g)| (a, a + g.len()))
				.collect(),
			Unit::Line => {
				let mut i = 0;
				self.text
					.split_inclusive('\n')
					.map(|s| {
						let a = i;
						i += s.len();
						(a, i)
					})
					.collect()
			}
		}
	}
	pub fn span_valid(&self) -> bool {
		if self.spans.is_empty() && self.words.is_empty() {
			return true;
		}
		let mut prev = 0;
		let boundaries: HashSet<_> = self
			.text
			.grapheme_indices(true)
			.map(|(i, _)| i)
			.chain([self.text.len()])
			.collect();
		self.spans.iter().all(|s| {
			let ok = prev <= s.start
				&& s.start < s.end
				&& boundaries.contains(&s.start)
				&& boundaries.contains(&s.end)
				&& (1..=1000).contains(&s.weight);
			prev = s.end;
			ok
		}) && (self.words.is_empty()
			|| self.words.len() == self.units(Unit::Word).len()
				&& self.words.iter().all(|w| {
					w.start >= 0 && w.start < w.end && w.end <= self.end.saturating_sub(self.start)
				})
				&& self.words.windows(2).all(|w| w[0].end <= w[1].start))
	}
}
impl Style {
	pub fn design_valid(&self) -> bool {
		let e = &self.effects;
		let a = &self.animation;
		(1..=1000).contains(&self.weight)
			&& (-0.2..=2.).contains(&self.spacing)
			&& (0.5..=5.).contains(&self.leading)
			&& (0.0..=2.).contains(&self.padding)
			&& [e.stroke, e.glow, e.softness, e.radius]
				.iter()
				.all(|v| (0.0..=2.).contains(v))
			&& e.shadow.iter().all(|s| s.abs() <= 4.)
			&& a.duration > 0
			&& a.distance.abs() <= 1.
			&& a.first <= a.last
	}
}
impl Captions {
	/// Track links are embedded values. Renaming/detaching a track preserves
	/// the resolved appearance. Position and safe margins belong to layout.
	pub fn styled(&self, ids: &[Id], op: StyleEdit) -> Result<Self, String> {
		let mut next = self.clone();
		let mut tracks = HashSet::new();
		let mut count = 0;
		let keys: HashSet<_> = ids.iter().copied().collect();
		for (i, t) in self.tracks.iter().enumerate() {
			for (j, c) in t
				.cues
				.iter()
				.enumerate()
				.filter(|(_, c)| keys.contains(&c.id))
			{
				count += 1;
				tracks.insert(i);
				let out = &mut next.tracks[i].cues[j];
				match &op {
					StyleEdit::Cue(s) => out.style = s.clone(),
					StyleEdit::Span(s) => {
						let prior = std::mem::take(&mut out.spans);
						for a in prior {
							if a.end <= s.start || a.start >= s.end {
								out.spans.push(a);
								continue;
							}
							if a.start < s.start {
								out.spans.push(Span {
									end: s.start,
									..a.clone()
								});
							}
							if a.end > s.end {
								out.spans.push(Span { start: s.end, ..a });
							}
						}
						out.spans.push(s.clone());
						out.spans.sort_by_key(|a| a.start);
					}
					StyleEdit::Reset => {
						out.style = None;
						out.spans.clear();
					}
					_ => {}
				}
			}
		}
		if count == 0 || count != ids.len() {
			return Err("Select existing cues".into());
		}
		match op {
			StyleEdit::Link(name, style) => {
				if name.trim().is_empty() || name.contains('\0') {
					return Err("Enter a style name".into());
				}
				let value = style
					.or_else(|| {
						self.tracks
							.iter()
							.find(|t| t.link.as_ref() == Some(&name))
							.map(|t| t.style.clone())
					})
					.or_else(|| {
						self.tracks
							.iter()
							.find_map(|t| t.presets.get(&name).cloned())
					})
					.ok_or("Unknown style")?;
				for (i, t) in next.tracks.iter_mut().enumerate() {
					if tracks.contains(&i) || t.presets.contains_key(&name) {
						t.presets.insert(name.clone(), value.clone());
					}
					if tracks.contains(&i) || t.link.as_ref() == Some(&name) {
						t.link = Some(name.clone());
						t.style = value.clone()
					}
				}
			}
			StyleEdit::Detach | StyleEdit::Track(_) => {
				for i in tracks {
					let t = &mut next.tracks[i];
					t.link = None;
					if let StyleEdit::Track(ref s) = op {
						t.style = s.clone()
					}
				}
			}
			_ => {}
		}
		self.check_edit(&next)?;
		Ok(next)
	}
}
pub enum StyleEdit {
	Track(Style),
	Cue(Option<Style>),
	Link(String, Option<Style>),
	Detach,
	Reset,
	Span(Span),
}

#[test]
fn named_design() {
	let mut d = Captions::default();
	let mut ids = vec![];
	for i in 0..3 {
		let mut t = Track::new("example", "en");
		t.layout.anchor = i;
		let c = Cue::new(3, 24, "👩‍💻 你好 A\u{301} سلام 13");
		ids.push(c.id);
		t.cues.push(c);
		d.tracks.push(t)
	}
	let a = d
		.styled(
			&ids[..2],
			StyleEdit::Link("Dialogue".into(), Some(Style::default())),
		)
		.unwrap();
	let mut s = Style::default();
	s.weight = 700;
	s.spacing = 0.2;
	s.leading = 2.;
	s.effects.shadow = [0.3, 0.4];
	let b = a
		.styled(
			&ids[..1],
			StyleEdit::Link("Dialogue".into(), Some(s.clone())),
		)
		.unwrap();
	assert_eq!(b.tracks[1].style, s);
	assert_eq!(b.tracks[2], d.tracks[2]);
	assert_eq!(b.tracks[1].layout, d.tracks[1].layout);
	let c = b.styled(&ids[..1], StyleEdit::Detach).unwrap();
	assert_eq!(c.tracks[0].style, s);
	assert!(c
		.styled(
			&ids[..1],
			StyleEdit::Span(Span {
				start: 0,
				end: 4,
				color: [255; 4],
				weight: 700,
				italic: true,
				underline: true
			})
		)
		.is_err());
	assert_eq!(Captions::decode(c.encode().as_bytes()).unwrap(), c);
}
