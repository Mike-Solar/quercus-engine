//! Editable word-level transcript and non-destructive language variants.
use super::*;
use std::collections::HashMap;
type R<T> = Result<T, String>;
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
	pub start: i64,
	pub end: i64,
	pub speaker: String,
	pub text: String,
}
#[derive(Clone, Copy)]
pub struct Segment {
	pub columns: usize,
	pub lines: usize,
	pub pause: i64,
	pub gap: i64,
	pub max: i64,
}
#[derive(Deserialize)]
struct Record {
	offsets: Offset,
	text: String,
}
#[derive(Deserialize)]
struct Offset {
	from: i64,
	to: i64,
}
#[derive(Deserialize)]
struct Whisper {
	transcription: Vec<Record>,
}
/// Review text uses absolute sequence frames, one timestamped phrase per row.
pub fn transcript(json: &[u8], (a, b): (i64, i64), tb: (i64, i64)) -> R<String> {
	if tb.0 <= 0 || tb.1 <= 0 || a < 0 || b <= a || b > i32::MAX as i64 {
		return Err("Invalid transcription range".into());
	}
	let data: Whisper = serde_json::from_slice(json).map_err(|e| e.to_string())?;
	let mut rows: Vec<String> = vec![];
	let mut lead = String::new();
	let tick = |ms: i64| {
		let d = tb.0 as i128 * 1000;
		(a as i128 + (ms as i128 * tb.1 as i128 + d / 2) / d).min(b as i128) as i64
	};
	let mut prev = 0;
	for r in data.transcription {
		let text = r.text.trim();
		if text.is_empty() {
			continue;
		}
		let o = r.offsets;
		if o.from < prev || o.to < o.from || text.contains(['|', '\n', '\r']) {
			return Err("Invalid provider word or time".into());
		}
		prev = o.to;
		let start = tick(o.from);
		let end = tick(o.to);
		if start == end && start < b {
			if let Some(last) = rows.last_mut() {
				last.push(' ');
				last.push_str(text)
			} else {
				lead.push_str(text);
				lead.push(' ')
			}
			continue;
		}
		if end <= start {
			return Err(format!(
				"Word shorter than one frame or outside range: {text}"
			));
		}
		rows.push(format!("{start} {end} | | {lead}{text}"));
		lead.clear();
	}
	if rows.is_empty() {
		return Err("No speech found".into());
	}
	Ok(rows.join("\n"))
}
pub fn segment(text: &str, range: (i64, i64), r: Segment) -> R<Vec<Cue>> {
	if r.columns == 0
		|| r.lines == 0
		|| r.gap < 0
		|| r.pause <= 0
		|| r.max <= 0
		|| range.0 < 0
		|| range.1 > i32::MAX as i64
	{
		return Err("Invalid segmentation limits".into());
	}
	let mut prev = range.0;
	let mut words = vec![];
	for line in text.lines().filter(|s| !s.trim().is_empty()) {
		let bad = "Use start end | speaker | text in sequence frames";
		let mut p = line.splitn(3, '|').map(str::trim);
		let mut times = p.next().ok_or(bad)?.split_whitespace();
		let start = times.next().ok_or(bad)?.parse::<i64>().map_err(|_| bad)?;
		let end = times.next().ok_or(bad)?.parse::<i64>().map_err(|_| bad)?;
		let speaker = p.next().ok_or(bad)?.to_string();
		let text = p.next().filter(|s| !s.is_empty()).ok_or(bad)?.to_string();
		if times.next().is_some()
			|| start < prev
			|| end <= start
			|| end > range.1
			|| end - start > r.max
		{
			return Err(format!("Invalid word interval {start}–{end}"));
		}
		prev = end;
		words.push(Word {
			start,
			end,
			speaker,
			text,
		});
	}
	if words.is_empty() {
		return Err("Empty transcript".into());
	}
	let mut cues = vec![];
	let mut at = 0;
	while at < words.len() {
		let first = &words[at];
		let mut c = Cue::new(first.start, first.end, "");
		let mut line = 0;
		let mut lines = 1;
		let mut times = vec![];
		if !first.speaker.is_empty() {
			c.actor = first.speaker.clone();
			c.text = format!("{}:", first.speaker);
			line = c.text.graphemes(true).count();
			if line > r.columns {
				return Err("Speaker label too long".into());
			}
		}
		let begin = at;
		while let Some(v) = words.get(at) {
			if at > begin
				&& (v.start - c.end >= r.pause
					|| v.end - c.start > r.max
					|| v.speaker != first.speaker)
			{
				break;
			}
			let n = v.text.graphemes(true).count();
			let sep = usize::from(line > 0);
			if n > r.columns {
				return Err(format!("Word exceeds line length: {}", v.text));
			}
			if line + sep + n > r.columns {
				if lines >= r.lines {
					break;
				}
				c.text.push('\n');
				lines += 1;
				line = 0
			} else if sep > 0 {
				c.text.push(' ');
				line += 1
			}
			c.text.push_str(&v.text);
			line += n;
			c.end = v.end;
			let count = v.text.unicode_words().count() as i64;
			for k in 0..count {
				let t = |i: i64| v.start - c.start + (v.end - v.start) * i / count;
				times.push(WordTime {
					start: t(k),
					end: t(k + 1),
				})
			}
			at += 1;
		}
		if begin == at {
			return Err("Speaker label does not fit".into());
		}
		if let Some(next) = words.get(at) {
			if next.start - c.end < r.gap {
				return Err(
					"Required gap would cut speech. Reduce the gap or adjust times.".into(),
				);
			}
		}
		if times.iter().any(|w| w.start >= w.end) {
			return Err("Too few frames for transcript words".into());
		}
		c.words = times;
		cues.push(c);
	}
	Ok(cues)
}
impl Captions {
	pub fn translation(
		&self,
		src: Id,
		name: &str,
		lang: &str,
		answers: &HashMap<Id, String>,
	) -> R<Self> {
		let t = self
			.tracks
			.iter()
			.find(|t| t.id == src)
			.ok_or("Source track missing")?;
		let mut out = Track::new(name, lang);
		out.style = t.style.clone();
		out.layout = t.layout.clone();
		out.layout.anchor = if t.layout.anchor >= 6 { 1 } else { 7 };
		out.layout.y = 0.;
		for c in &t.cues {
			let mut v = c.clone();
			v.id = Id::new_v4();
			v.layout = None;
			if let Some(new) = answers.get(&c.id).filter(|s| **s != c.text) {
				if !c.spans.is_empty() {
					return Err("Translate emphasized rows manually to preserve spans".into());
				}
				if new.trim().is_empty() {
					return Err("Empty translation".into());
				}
				v.words.clear();
				v.text = new.clone();
			}
			v.source = Some(SourceLink {
				id: c.id,
				text: c.text.clone(),
				start: c.start,
				end: c.end,
			});
			out.cues.push(v)
		}
		if out.cues.is_empty() {
			return Err("No source cues".into());
		}
		let mut d = self.clone();
		d.tracks.push(out);
		self.check_edit(&d)?;
		Ok(d)
	}
	pub fn stale_translation(&self, c: &Cue) -> bool {
		let Some(src) = &c.source else { return false };
		let Some((i, j)) = self.locate(src.id) else {
			return true;
		};
		let original = &self.tracks[i].cues[j];
		original.text != src.text || original.start != src.start || original.end != src.end
	}
}
#[test]
fn generation() {
	let src=br#"{"transcription":[{"offsets":{"from":0,"to":500},"text":" Hello!"},{"offsets":{"from":1200,"to":1500},"text":" World."}]}"#;
	let a = transcript(src, (24, 80), (1, 24)).unwrap();
	let rules = Segment {
		columns: 20,
		lines: 2,
		pause: 10,
		gap: 2,
		max: 60,
	};
	let cues = segment(&a, (24, 80), rules).unwrap();
	assert_eq!(cues.len(), 2);
	let labelled = segment("0 4 | Ada | Hi\n8 12 | Ada | now", (0, 80), rules).unwrap();
	assert_eq!(labelled[0].words[1].start, 8);
	assert!(labelled[0].span_valid());
	assert!(segment("0 1 | | two words", (0, 10), rules).is_err());
	assert_eq!(cues[0].words[0].end, 12);
	assert!(segment("2 1 | | hi", (0, 80), rules).is_err());
	assert!(transcript(br#"{"transcription":[]}"#, (0, 80), (1, 24)).is_err());
	let d = Captions::default().imported(cues, None, "en").unwrap();
	let t = &d.tracks[0];
	let replies = HashMap::from([
		(t.cues[1].id, "عالم 12".into()),
		(t.cues[0].id, "你好呀".into()),
	]);
	let mut b = d.translation(t.id, "Second", "ar", &replies).unwrap();
	assert_eq!(b.tracks[1].cues[0].text, "你好呀");
	assert!(!b.stale_translation(&b.tracks[1].cues[0]));
	b.tracks[0].cues.remove(0);
	assert!(b.stale_translation(&b.tracks[1].cues[0]));
	assert_eq!(Captions::decode(b.encode().as_bytes()).unwrap(), b);
}
