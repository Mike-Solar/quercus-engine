use super::*;
#[derive(Clone, Copy, Debug)]
pub struct Rules {
	pub speed: f64,
	pub columns: usize,
	pub lines: usize,
	pub minimum: i64,
	pub maximum: i64,
	pub gap: i64,
	pub safe: f64,
}
#[derive(Clone, Debug)]
pub struct Diagnostic {
	pub id: Id,
	pub track: String,
	pub code: &'static str,
	pub value: f64,
	pub limit: f64,
	pub invalid: bool,
}
impl Captions {
	/// Inspect the export intersection, in sequence frames. A missing rectangle
	/// denotes a hidden or suppressed visual. Text is still checked for sidecars.
	pub fn audit(
		&self,
		tb: (i64, i64),
		range: Option<(i64, i64)>,
		r: Rules,
		mut measure: impl FnMut(usize, i64) -> Option<[f64; 5]>,
	) -> Result<Vec<Diagnostic>, String> {
		self.validate()?;
		if tb.0 <= 0
			|| tb.1 <= 0
			|| r.columns == 0
			|| r.lines == 0
			|| r.minimum < 1
			|| r.maximum < r.minimum
			|| r.gap < 0
			|| !r.speed.is_finite()
			|| r.speed <= 0.
			|| !(0.0..0.5).contains(&r.safe)
		{
			return Err("Invalid caption limits".into());
		}
		let (start, end) = range.unwrap_or((0, i64::MAX));
		if start >= end {
			return Err("Invalid range".into());
		}
		let mut out = vec![];
		let mut boxes = vec![];
		for (i, t) in self.tracks.iter().enumerate() {
			let mut prev = None;
			for c in &t.cues {
				let a = c.start.max(start);
				let b = c.end.min(end);
				if a >= b {
					continue;
				}
				let mut warn = |code, value, limit| {
					out.push(Diagnostic {
						id: c.id,
						track: t.name.clone(),
						code,
						value,
						limit,
						invalid: code == "emptyText",
					})
				};
				if c.text.trim().is_empty() {
					warn("emptyText", 0., 1.)
				}
				let counts: Vec<_> = c
					.text
					.split('\n')
					.map(|s| s.graphemes(true).count())
					.collect();
				let longest = *counts.iter().max().unwrap_or(&0);
				if longest > r.columns {
					warn("columns", longest as f64, r.columns as f64)
				}
				if counts.len() > r.lines {
					warn("lines", counts.len() as f64, r.lines as f64)
				}
				let speed = counts.iter().sum::<usize>() as f64 * tb.1 as f64
					/ tb.0 as f64
					/ (b - a) as f64;
				if speed > r.speed {
					warn("cps", speed, r.speed)
				}
				if b - a < r.minimum {
					warn("minimum", (b - a) as f64, r.minimum as f64)
				}
				if b - a > r.maximum {
					warn("maximum", (b - a) as f64, r.maximum as f64)
				}
				if let Some(p) = prev {
					if a - p < r.gap {
						warn("minGap", (a - p) as f64, r.gap as f64)
					}
				}
				prev = Some(b);
				if t.visible && !c.suppressed {
					if let Some(rect) = measure(i, a) {
						let [x, y, w, h, missing] = rect;
						let margin = x.min(y).min(1. - x - w).min(1. - y - h);
						if margin + 1e-8 < r.safe {
							warn("safe", margin * 100., r.safe * 100.)
						}
						if missing > 0. {
							warn("glyph", missing, 0.)
						}
						boxes.push((
							a,
							b,
							rect,
							t,
							c.id,
							i,
							c.resolved(t).0.animation.motion == Motion::Slide,
						));
					}
				}
			}
		}
		boxes.sort_by_key(|b| b.0);
		for (i, &(first, end, rect, t, id, lane, moving)) in boxes.iter().enumerate() {
			for &(start, _, [l, top, width, height, _], other, oid, _, _) in &boxes[i + 1..] {
				if start >= end {
					break;
				}
				let [x, y, w, h, _] = if moving && start != first {
					measure(lane, start).unwrap_or(rect)
				} else {
					rect
				};
				let area = ((x + w).min(l + width) - x.max(l)).max(0.)
					* ((y + h).min(top + height) - y.max(top)).max(0.);
				if area > 1e-10 {
					for (track, key) in [(t, id), (other, oid)] {
						out.push(Diagnostic {
							id: key,
							track: track.name.clone(),
							code: "collision",
							value: area * 100.,
							limit: 0.,
							invalid: false,
						});
					}
				}
			}
		}
		Ok(out)
	}
	pub fn reflow(&self, id: Id, width: usize) -> Result<Self, String> {
		if width == 0 {
			return Err("Invalid width".into());
		}
		let mut next = self.clone();
		let (i, j) = self.locate(id).ok_or("Missing cue")?;
		let c = &mut next.tracks[i].cues[j];
		if !c.spans.is_empty() || !c.words.is_empty() {
			return Err("Reflow timed or styled text manually".into());
		}
		c.text = c
			.text
			.split('\n')
			.map(|line| {
				let mut out = String::new();
				for (i, g) in line.graphemes(true).enumerate() {
					if i != 0 && i % width == 0 {
						out.push('\n')
					}
					out.push_str(g)
				}
				out
			})
			.collect::<Vec<_>>()
			.join("\n");
		self.check_edit(&next)?;
		Ok(next)
	}
}
#[test]
fn spatial_timing() {
	let mut d = Captions::default();
	for lang in ["zh", "ar"] {
		let mut t = Track::new(lang, lang);
		t.cues.push(Cue::new(1, 25, "字á文\nع"));
		d.tracks.push(t)
	}
	let r = Rules {
		speed: 4.,
		columns: 2,
		lines: 1,
		minimum: 20,
		maximum: 60,
		gap: 1,
		safe: 0.05,
	};
	let check = |offset: f64, range| {
		d.audit((1001, 24000), range, r, |i, _| {
			Some([0.1, 0.1 + offset * i as f64, 0.3, 0.1, i as f64])
		})
		.unwrap()
	};
	let a = check(0.4, None);
	assert_eq!(a.len(), 5);
	assert!(check(0., None).iter().any(|x| x.code == "collision"));
	assert!(check(0., Some((23, 25))).iter().any(|x| x.code == "cps"));
	assert!(check(0., Some((25, 35))).is_empty());
	let id = d.tracks[0].cues[0].id;
	assert_eq!(
		d.reflow(id, 2).unwrap().tracks[0].cues[0].text,
		"字á\n文\nع"
	);
	d.tracks[0].locked = true;
	assert!(d.reflow(id, 2).is_err());
}
