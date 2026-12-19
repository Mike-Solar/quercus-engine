//! Strict SRT interchange. Times are absolute sequence ticks, end exclusive.
use super::{Captions, Cue, Id, Track};

pub(super) fn millis(s: &str) -> Option<i128> {
	let (clock, fraction) = s.trim().split_once([',', '.'])?;
	if clock.matches(':').count() != 2 || clock.split(':').next()?.len() < 2 {
		return None;
	}
	let mut parts = clock.split(':').chain(std::iter::once(fraction));
	let mut number = |width: usize| {
		let v = parts.next()?;
		(v.len() == width && v.bytes().all(|b| b.is_ascii_digit()))
			.then(|| v.parse::<i128>().ok())
			.flatten()
	};
	let hours = number(s.trim().split(':').next()?.len())?;
	let (m, s, ms) = (number(2)?, number(2)?, number(3)?);
	if parts.next().is_some() || m >= 60 || s >= 60 || hours > 999999 {
		return None;
	}
	Some(((hours * 60 + m) * 60 + s) * 1000 + ms)
}

/// Round each absolute boundary independently to the nearest frame, ties up.
pub fn parse_srt(bytes: &[u8], (num, den): (i64, i64), offset: i64) -> Result<Vec<Cue>, String> {
	if num <= 0 || den <= 0 || offset < 0 {
		return Err("Invalid sequence clock".into());
	}
	let source = std::str::from_utf8(bytes).map_err(|e| {
		format!(
			"Line {}: invalid UTF-8",
			1 + bytes[..e.valid_up_to()]
				.iter()
				.filter(|&&b| b == 10)
				.count()
		)
	})?;
	let source = source
		.trim_start_matches('\u{feff}')
		.replace("\r\n", "\n")
		.replace('\r', "\n");
	let mut lines = source.lines().enumerate().peekable();
	let mut cues = Vec::new();
	while let Some((mut i, mut l)) = lines.next() {
		if l.trim().is_empty() {
			continue;
		}
		if l.trim().bytes().all(|b| b.is_ascii_digit()) {
			(i, l) = lines
				.next()
				.ok_or_else(|| format!("Line {}: missing range", i + 1))?;
		}
		let bad = || format!("Line {}: invalid SRT range", i + 1);
		let (a, b) = l.split_once("-->").ok_or_else(bad)?;
		let a = millis(a).ok_or_else(bad)?;
		let b = millis(b).filter(|b| *b > a).ok_or_else(bad)?;
		let tick = |ms: i128| {
			let d = num as i128 * 1000;
			(ms * den as i128 + d / 2) / d + offset as i128
		};
		let start = tick(a);
		let end = tick(b).max(start + 1);
		if end > i32::MAX as i128 {
			return Err(bad());
		}
		let mut text = vec![];
		for (j, line) in lines.by_ref() {
			if line.trim().is_empty() {
				break;
			}
			if range_like(line) || line.contains('\0') {
				return Err(format!("Line {}: unexpected range or NUL", j + 1));
			}
			text.push(line);
		}
		if text.is_empty() {
			return Err(format!("Line {}: missing text", i + 2));
		}
		cues.push(Cue::new(start as i64, end as i64, text.join("\n")));
	}
	if cues.is_empty() {
		return Err("Line 1: empty SRT".into());
	}
	Ok(cues)
}

impl Captions {
	/// Preview a complete import. Only spill into fresh tracks, never unrelated tracks.
	pub fn imported(
		&self,
		mut cues: Vec<Cue>,
		target: Option<Id>,
		language: &str,
	) -> Result<Self, String> {
		if cues.is_empty() {
			return Err("No cues selected".into());
		}
		let mut doc = self.clone();
		let mut lanes = vec![];
		if let Some(id) = target {
			let index = doc
				.tracks
				.iter()
				.position(|t| t.id == id)
				.ok_or("Missing destination")?;
			if doc.tracks[index].locked {
				return Err("Destination locked".into());
			}
			lanes.push(index);
		}
		cues.sort_by_key(|c| (c.ass_layer, c.start));
		let mut layer = None;
		for c in cues {
			if layer.is_some_and(|l| l != c.ass_layer) {
				lanes.clear()
			}
			layer = Some(c.ass_layer);
			let mut dst = None;
			for &i in &lanes {
				let row = &doc.tracks[i].cues;
				let j = row.partition_point(|other| other.end <= c.start);
				if row.get(j).is_none_or(|next| next.start >= c.end) {
					dst = Some((i, j));
					break;
				}
			}
			if dst.is_none() && doc.tracks.len() >= 256 {
				return Err("Import requires too many overlapping tracks".into());
			}
			let (i, j) = dst.unwrap_or_else(|| {
				let i = doc.tracks.len();
				lanes.push(i);
				doc.tracks
					.push(Track::new(format!("S{} · {}", i + 1, language), language));
				(i, 0)
			});
			doc.tracks[i].cues.insert(j, c);
		}
		self.check_edit(&doc)?;
		Ok(doc)
	}
}
#[test]
fn strict_srt() {
	let src = "\u{feff}1\r\n01:00:00,000 --> 01:00:01,500\r\n你好\r\nworld\r\n\r\n";
	let parse = |s: &str| parse_srt(s.as_bytes(), (1001, 24000), 10);
	assert!(parse(&format!("{src}2\n00:00:00:000 --> 00:00:00:050\noops")).is_err());
	assert!(parse(&src.replace("world", "turn --> right")).is_ok());
	let a = parse(src).unwrap();
	assert_eq!(
		(a[0].start, a[0].end, a[0].text.as_str()),
		(86324, 86360, "你好\nworld")
	);
	assert!(parse(&format!("{src}2\n00:00:60,000 --> 00:00:02,000"))
		.unwrap_err()
		.contains("Line 7"));
	let mut d = Captions::default().imported(a, None, "zh").unwrap();
	let id = Some(d.tracks[0].id);
	let b = d.imported(parse(src).unwrap(), id, "en").unwrap();
	assert_eq!(b.tracks.len(), 2);
	assert_eq!(Captions::decode(b.encode().as_bytes()).unwrap(), b);
	d.tracks[0].locked = true;
	assert!(d.imported(parse(src).unwrap(), id, "en").is_err());
}

pub(super) fn range_like(line: &str) -> bool {
	line.split_once("-->")
		.is_some_and(|(a, b)| millis(a).is_some() || millis(b).is_some())
}
