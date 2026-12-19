//! UTF-8 WebVTT and ASS v4+ subset. Never interpret drawing or markup as code.
use super::*;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
type R<T> = Result<T, String>;
pub struct Import {
	pub cues: Vec<Cue>,
	pub warnings: BTreeSet<String>,
}
fn number(v: &str) -> R<f64> {
	v.trim()
		.parse::<f64>()
		.ok()
		.filter(|v| v.is_finite())
		.ok_or_else(|| format!("Invalid coordinate {v}"))
}
fn tick(s: &str, tb: (i64, i64), ass: bool) -> R<i64> {
	let mut s = s.trim().to_string();
	if ass {
		s = format!("{s:0>11}0")
	} else if s.matches(':').count() == 1 {
		s = format!("00:{s}")
	}
	let ms = srt::millis(&s).ok_or("Invalid subtitle timestamp")?;
	let d = tb.0 as i128 * 1000;
	let n = (ms * tb.1 as i128 + d / 2) / d;
	if n > i32::MAX as i128 {
		return Err("Timestamp out of range".into());
	}
	Ok(n as i64)
}
fn align(l: &mut Layout, n: u8) -> R<()> {
	if !(1..=9).contains(&n) {
		return Err("Invalid alignment".into());
	}
	l.anchor = (2 - (n - 1) / 3) * 3 + (n - 1) % 3;
	l.align = (n - 1) % 3;
	Ok(())
}
pub fn parse_subtitles(bytes: &[u8], ext: &str, tb: (i64, i64)) -> R<Import> {
	if bytes.len() > 16 * 1024 * 1024 || bytes.contains(&0) || tb.0 <= 0 || tb.1 <= 0 {
		return Err("Invalid subtitle file or clock (16 MiB maximum)".into());
	}
	let text = std::str::from_utf8(bytes)
		.map_err(|e| e.to_string())?
		.trim_start_matches('\u{feff}')
		.replace("\r\n", "\n")
		.replace('\r', "\n");
	let mut out = Import {
		cues: vec![],
		warnings: BTreeSet::new(),
	};
	match ext.to_ascii_lowercase().as_str() {
		"vtt" => out.vtt(&text, tb)?,
		"ass" => out.ass(&text, tb)?,
		"srt" => out.cues = parse_srt(bytes, tb, 0)?,
		_ => return Err("Choose SRT, WebVTT or ASS".into()),
	}
	if out.cues.is_empty()
		|| out.cues.len() > 100000
		|| out.cues.iter().any(|c| {
			c.end <= c.start
				|| c.text.trim().is_empty()
				|| c.layout.as_ref().is_some_and(|l| !l.valid())
				|| c.style.as_ref().is_some_and(|s| !s.valid())
		}) {
		return Err("Empty or invalid subtitles, or timestamp below one frame".into());
	}
	Ok(out)
}
impl Import {
	fn warn(&mut self, s: &str) {
		self.warnings.insert(s.into());
	}
	fn vtt(&mut self, text: &str, tb: (i64, i64)) -> R<()> {
		let mut blocks = text.split("\n\n");
		let header = blocks.next().unwrap_or("");
		if header.split_whitespace().next() != Some("WEBVTT") || header.contains("-->") {
			return Err("Missing WEBVTT header".into());
		}
		if header.trim() != "WEBVTT" {
			self.warn("Header metadata omitted")
		}
		let mut note = String::new();
		for block in blocks.map(str::trim_start).filter(|s| !s.is_empty()) {
			let mut lines = block.lines();
			let mut line = lines.next().unwrap();
			if matches!(
				line.split_whitespace().next(),
				Some("NOTE" | "STYLE" | "REGION")
			) {
				if line.split_whitespace().next() == Some("NOTE")
					&& block.len() < 4096
					&& !block.contains("-->")
				{
					note = block.trim_end().to_string()
				} else {
					self.warn("Large notes, CSS and regions omitted")
				}
				continue;
			}
			let mut id = "";
			if !line.contains("-->") {
				id = line;
				line = lines.next().ok_or("Missing timing")?
			}
			let (a, b) = line.split_once("-->").ok_or("Invalid WebVTT cue")?;
			let mut parts = b.split_whitespace();
			let payload = lines.collect::<Vec<_>>().join("\n");
			if payload.contains('<') {
				self.warn("Markup displayed literally, no external references loaded")
			}
			let mut c = Cue::new(
				tick(a, tb, false)?,
				tick(parts.next().ok_or("Missing end")?, tb, false)?,
				payload
					.replace("&lt;", "<")
					.replace("&gt;", ">")
					.replace("&amp;", "&"),
			);
			c.external_id = id.into();
			c.vtt_box = true;
			c.note = std::mem::take(&mut note);
			let mut l = Layout::default();
			let mut pos = None;
			let mut line = None;
			for part in parts {
				let (k, v) = part.split_once(':').ok_or("Invalid cue setting")?;
				let (v, how) = v.split_once(',').unwrap_or((v, ""));
				let percent = || number(v.trim_end_matches('%')).map(|n| n / 100.);
				match k {
					"align" => {
						l.align = match v {
							"left" | "start" => 0,
							"center" | "middle" => 1,
							"right" | "end" => 2,
							_ => return Err("Invalid alignment".into()),
						}
					}
					"position" if v.ends_with('%') => pos = Some((percent()?, how)),
					"size" if v.ends_with('%') => l.width = percent()?,
					"line" if v.ends_with('%') => line = Some((percent()?, how)),
					_ => self.warn("Unsupported VTT setting or integer line placement omitted"),
				}
			}
			if let Some((p, how)) = pos.or(Some((l.align as f64 / 2., ""))) {
				let x = match how {
					"line-left" => 0,
					"center" => 1,
					"line-right" => 2,
					_ => l.align,
				};
				l.anchor = l.anchor / 3 * 3 + x;
				l.margin_x = 0.;
				l.x = p - x as f64 / 2.;
			}
			if let Some((p, how)) = line {
				let y = match how {
					"end" => 2,
					"center" => 1,
					_ => 0,
				};
				l.anchor = l.anchor % 3 + y * 3;
				l.margin_y = 0.;
				l.y = p - y as f64 / 2.;
			}
			c.layout = Some(l);
			if self.cues.len() >= 50000 {
				return Err("Maximum 50000 cues".into());
			}
			self.cues.push(c);
		}
		self.warn("WebVTT uses player fonts and may wrap or align differently");
		Ok(())
	}
	fn ass(&mut self, text: &str, tb: (i64, i64)) -> R<()> {
		let (mut w, mut h) = (0., 0.);
		let mut styles = HashMap::new();
		for line in text.lines().map(str::trim) {
			let Some((key, v)) = line.split_once(':') else {
				continue;
			};
			let v = v.trim();
			match key {
				"PlayResX" => w = number(v)?,
				"PlayResY" => h = number(v)?,
				"Style" => {
					if w <= 0. || h <= 0. {
						return Err("Require PlayResX/Y before styles".into());
					}
					let f = v.splitn(24, ',').map(str::trim).collect::<Vec<_>>();
					if f.len() != 23 || f[0].len() > 128 || f[1].len() > 256 || styles.len() >= 4096
					{
						return Err("Require standard ASS v4+ style fields".into());
					}
					let mut l = Layout::default();
					align(&mut l, f[18].parse().map_err(|_| "Invalid alignment")?)?;
					let mut s = Style::default();
					s.font = f[1].into();
					s.size = number(f[2])? / h;
					let [a, b, g, r] = u32::from_str_radix(
						f[3].trim_start_matches("&H").trim_end_matches('&'),
						16,
					)
					.map_err(|_| "Require &HAABBGGRR")?
					.to_be_bytes();
					s.rgba = [r, g, b, 255 - a];
					s.weight = if f[7] == "0" { 400 } else { 700 };
					s.italic = f[8] != "0";
					s.underline = f[9] != "0";
					styles.insert(
						f[0],
						(s, l, [number(f[19])?, number(f[20])?, number(f[21])?]),
					);
				}
				"Dialogue" => {
					let f = v.splitn(10, ',').collect::<Vec<_>>();
					if f.len() != 10 {
						return Err("Invalid ASS event".into());
					}
					let (style, mut l, mut margins) = styles
						.get(f[3].trim())
						.cloned()
						.ok_or("Unknown ASS style")?;
					let mut c = Cue::new(tick(f[1], tb, true)?, tick(f[2], tb, true)?, "");
					c.ass_style = f[3].trim().into();
					c.ass_layer = f[0].trim().parse().map_err(|_| "Invalid layer")?;
					c.actor = f[4].into();
					if !f[8].is_empty() {
						self.warn("ASS event effect omitted")
					}
					for i in 0..3 {
						let n = number(f[5 + i])?;
						if n != 0. {
							margins[i] = n
						}
					}
					let mut payload = f[9];
					let mut pos = None;
					while let Some(rest) = payload.strip_prefix('{') {
						let (tags, after) = rest.split_once('}').ok_or("Unclosed override")?;
						payload = after;
						for tag in tags.split('\\').filter(|v| !v.is_empty()) {
							if let Some(v) = tag.strip_prefix("an") {
								align(&mut l, v.parse().map_err(|_| "Bad alignment")?)?
							} else if let Some(v) =
								tag.strip_prefix("pos(").and_then(|v| v.strip_suffix(')'))
							{
								let (x, y) = v.split_once(',').ok_or("Bad position")?;
								pos = Some((number(x)? / w, number(y)? / h))
							} else {
								self.warn("ASS override, animation or drawing commands omitted, payload kept as text")
							}
						}
					}
					if payload.contains('{') {
						self.warn("Inline ASS overrides kept as literal text")
					}
					c.ass_margins = Some([margins[0] / w, margins[1] / w]);
					if margins[0] != margins[1] && l.anchor % 3 == 1 && pos.is_none() {
						l.x = (margins[0] - margins[1]) / (2. * w);
					}
					l.margin_x = if l.anchor % 3 == 2 {
						margins[1]
					} else {
						margins[0]
					} / w;
					l.margin_y = margins[2] / h;
					l.width = 1. - (margins[0] + margins[1]) / w;
					if let Some((x, y)) = pos {
						let (a, b) = l.origin(0., 0.);
						l.x = x - a;
						l.y = y - b
					}
					c.layout = Some(l);
					c.style = Some(style);
					c.text = payload
						.replace("\\N", "\n")
						.replace("\\n", "\n")
						.replace("\\h", "\u{a0}");
					if self.cues.len() >= 50000 {
						return Err("Maximum 50000 cues".into());
					}
					self.cues.push(c)
				}
				"Format" => {
					let actual = v.replace(' ', "").to_lowercase();
					if !matches!(actual.as_str(),"layer,start,end,style,name,marginl,marginr,marginv,effect,text"|"name,fontname,fontsize,primarycolour,secondarycolour,outlinecolour,backcolour,bold,italic,underline,strikeout,scalex,scaley,spacing,angle,borderstyle,outline,shadow,alignment,marginl,marginr,marginv,encoding"){return Err("Nonstandard ASS field order".into())}
				}
				_ => self.warn("Additional ASS metadata omitted"),
			}
		}
		self.cues.sort_by_key(|c| c.ass_layer);
		self.warn(
			"ASS fonts may fall back. Scale, border, shadow, wrapping and spacing may differ",
		);
		Ok(())
	}
}
impl Captions {
	pub fn subtitle_files(
		&self,
		d: &Delivery,
		path: &Path,
		tb: (i64, i64),
		size: (u32, u32),
	) -> R<Vec<(PathBuf, String)>> {
		let ext = path
			.extension()
			.and_then(|v| v.to_str())
			.unwrap_or("srt")
			.to_ascii_lowercase();
		if ext == "srt" {
			return self.sidecars(d, path, tb, None);
		}
		if !matches!(ext.as_str(), "vtt" | "ass")
			|| size.0 == 0
			|| size.1 == 0
			|| tb.0 <= 0
			|| tb.1 <= 0
		{
			return Err("Choose .srt, .vtt or .ass and a valid video format".into());
		}
		self.burn_plane(d)?;
		let (w, h) = size;
		let mut files = vec![];
		let ass = ext == "ass";
		let timestamp = |frame: i64| -> R<String> {
			let scale = if ass { 100 } else { 1000 };
			let n = (frame as i128 * tb.0 as i128 * scale + tb.1 as i128 / 2) / tb.1 as i128;
			if n >= if ass { 3600000 } else { 3600000000000 } {
				return Err("Timestamp outside file format".into());
			}
			let mut result = delivery::stamp((n * 1000 / scale) as i64).replace(',', ".");
			if ass {
				result.remove(0);
				result.pop();
			}
			Ok(result)
		};
		for (p, t) in self
			.sidecar_paths(d, path)?
			.into_iter()
			.zip(self.tracks.iter().filter(|t| d.sidecars.contains(&t.id)))
		{
			if t.cues.is_empty() {
				return Err("Empty subtitle track".into());
			}
			let mut header = if ass {
				format!("[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n")
			} else {
				"WEBVTT\n\n".into()
			};
			let mut events = if ass {
				"\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n".to_string()
			} else {
				String::new()
			};
			let mut variants = HashMap::<(String, String), String>::new();
			let mut styles = HashMap::new();
			for (index, c) in t.cues.iter().enumerate() {
				let (s, l) = c.resolved(t);
				let (x, y) = l.origin(0., 0.);
				let a = timestamp(c.start)?;
				let b = timestamp(c.end)?;
				if a == b || c.text.trim().is_empty() || c.text.contains('\r') {
					return Err("Unrepresentable cue".into());
				}
				if ass {
					let mut name = if c.ass_style.is_empty() {
						t.link.clone().unwrap_or_else(|| "Default".into())
					} else {
						c.ass_style.clone()
					};
					if c.actor.contains([',', '\r', '\n'])
						|| name.contains([',', '\n', '\r'])
						|| s.font.contains([',', '\n', '\r'])
						|| c.text.contains(['{', '}', '\\'])
					{
						return Err(
							"ASS cannot safely preserve override syntax or this style name".into(),
						);
					}
					let font = if s.font.is_empty() { "Arial" } else { &s.font };
					let [r, g, b1, alpha] = s.rgba;
					let color = u32::from_be_bytes([255 - alpha, b1, g, r]);
					let align = (2 - l.anchor / 3) * 3 + l.anchor % 3 + 1;
					let mx = (l.margin_x * w as f64).round();
					let [ml, mr] = c
						.ass_margins
						.map(|pair| pair.map(|m| (m * w as f64).round()))
						.unwrap_or([mx, mx]);
					let my = (l.margin_y * h as f64).round();
					let fields=format!("{font},{:.4},&H{color:08X},&H000000FF,&H00000000,&H00000000,{},{},{},0,100,100,0,0,1,0,0,{align},{ml},{mr},{my},1",s.size*h as f64,-i32::from(s.weight>=600),-i32::from(s.italic),-i32::from(s.underline));
					let key = (name.clone(), fields.clone());
					if let Some(saved) = variants.get(&key) {
						name = saved.clone()
					} else if styles.get(&name).is_some_and(|v| v != &fields) {
						name = format!("{name}_{}", index + 1);
						while styles.contains_key(&name) {
							name.push('_')
						}
					}
					if name.len() > 128
						|| s.font.len() > 256
						|| (!styles.contains_key(&name) && styles.len() >= 4096)
					{
						return Err("Too many ASS styles or long name".into());
					}
					variants.insert(key, name.clone());
					if styles.insert(name.clone(), fields.clone()).is_none() {
						header.push_str(&format!("Style: {name},{fields}\n"))
					}
					events.push_str(&format!(
						"Dialogue: {},{a},{b},{name},{},0,0,0,,{{\\pos({:.3},{:.3})}}{}\n",
						c.ass_layer,
						&c.actor,
						x * w as f64,
						y * h as f64,
						c.text.replace('\n', "\\N")
					));
				} else {
					if c.external_id.contains(['\r', '\n'])
						|| c.external_id.contains("-->")
						|| c.text.split('\n').any(|s| s.trim().is_empty())
						|| !(0.0..=1.).contains(&x)
						|| !(0.0..=1.).contains(&y)
					{
						return Err("Invalid WebVTT identifier, position or blank line".into());
					}
					if c.note.starts_with("NOTE")
						&& !c.note.contains("\n\n")
						&& !c.note.contains("-->")
						&& !c.note.contains('\r')
					{
						events.push_str(&c.note);
						events.push_str("\n\n")
					}
					if !c.external_id.is_empty() {
						events.push_str(&c.external_id);
						events.push('\n')
					}
					events.push_str(&format!("{a} --> {b} line:{:.6}%,{} position:{:.6}%,{} size:{:.6}% align:{}\n{}\n\n",y*100.,["start","center","end"][(l.anchor/3)as usize],x*100.,["line-left","center","line-right"][(l.anchor%3)as usize],l.width*100.,["left","center","right"][l.align as usize],c.text.replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;")));
				}
			}
			header.push_str(&events);
			files.push((p.with_extension(&ext), header))
		}
		Ok(files)
	}
}
#[test]
fn interchange() {
	let vtt="WEBVTT\n\nintro\n00:00.100 --> 00:02.200 position:15%,line-left line:20% size:60% align:start\n你好 &amp; text\n\n00:00.300 --> 00:02.100\nمرحبا";
	let ass="[Script Info]\nPlayResX: 640\nPlayResY: 360\n[V4+ Styles]\nStyle: Dialogue,Arial,24,&H0000FFFF,&H0,&H0,&H0,-1,0,0,0,100,100,0,0,1,0,0,8,12,36,24,1\n[Events]\nDialogue: 2,0:00:00.10,0:00:02.20,Dialogue,,0,0,0,,{\\pos(320,36)}你好\\Nworld";
	for (text, ext) in [(vtt, "vtt"), (ass, "ass")] {
		let tb = (1, 30);
		let a = parse_subtitles(text.as_bytes(), ext, tb).unwrap();
		assert!(!a.warnings.is_empty());
		let d = Captions::default().imported(a.cues, None, "zh").unwrap();
		let out = d
			.subtitle_files(
				&Delivery {
					sidecars: d.delivery().burn,
					..Default::default()
				},
				&PathBuf::from("test").with_extension(ext),
				tb,
				(1280, 720),
			)
			.unwrap();
		assert_eq!(out.len(), if ext == "vtt" { 2 } else { 1 });
		for ((_, body), track) in out.iter().zip(&d.tracks) {
			let b = parse_subtitles(body.as_bytes(), ext, tb).unwrap();
			let r = &b.cues[0];
			let c = &track.cues[0];
			assert_eq!(
				(r.start, r.end, &r.text, &r.external_id, r.ass_layer),
				(c.start, c.end, &c.text, &c.external_id, c.ass_layer)
			);
			assert_eq!(
				r.layout.as_ref().unwrap().origin(0., 0.),
				c.layout.as_ref().unwrap().origin(0., 0.)
			);
			if std::process::Command::new("ffprobe")
				.arg("-version")
				.output()
				.is_ok()
			{
				let path = std::env::temp_dir().join(format!("{}.{}", Id::new_v4(), ext));
				std::fs::write(&path, body).unwrap();
				let res = std::process::Command::new("ffprobe")
					.args(["-v", "error", "-show_packets"])
					.arg(&path)
					.output()
					.unwrap();
				std::fs::remove_file(path).unwrap();
				assert!(
					res.status.success()
						&& String::from_utf8_lossy(&res.stdout).contains("codec_type=subtitle")
				);
			}
		}
	}
	assert!(parse_subtitles(b"WEBVTT\n\n99:99.999 --> 00:00.001\nX", "vtt", (1, 24)).is_err());
}
