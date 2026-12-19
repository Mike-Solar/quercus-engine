//! Shape once for the whole line before hiding or tinting any glyphs.
use super::*;
use cosmic_text::{Style as Slant, Weight};
use quercus_captions::{Cue, Motion, Style, Unit};

fn shape(
	sys: &mut FontSystem,
	req: &TextLayoutRequest,
	align: Option<Align>,
	c: &Cue,
	s: &Style,
) -> Buffer {
	let mut buffer = Buffer::new(sys, Metrics::relative(font_px(req), s.leading as f32));
	let mut attrs = Attrs::new()
		.weight(Weight(s.weight))
		.letter_spacing(s.spacing as f32);
	if s.italic {
		attrs = attrs.style(Slant::Italic)
	}
	if !s.font.is_empty() {
		attrs = attrs.family(Family::Name(&s.font))
	}
	let mut spans = vec![];
	let mut at = 0;
	for span in &c.spans {
		if span.start > at {
			spans.push((&c.text[at..span.start], attrs.clone()))
		}
		spans.push((
			&c.text[span.start..span.end],
			attrs
				.clone()
				.weight(Weight(span.weight))
				.style(if span.italic {
					Slant::Italic
				} else {
					Slant::Normal
				}),
		));
		at = span.end;
	}
	if at < c.text.len() {
		spans.push((&c.text[at..], attrs.clone()))
	}
	buffer.set_rich_text(spans, &attrs, Shaping::Advanced, align);
	buffer.set_size(Some(req.wrap_width.min(MAX_WRAP_PX as f64) as f32), None);
	buffer.set_wrap(if s.wrap {
		Wrap::WordOrGlyph
	} else {
		Wrap::None
	});
	buffer.shape_until_scroll(sys, false);
	buffer
}
pub(crate) fn dimensions(
	req: &TextLayoutRequest,
	align: Option<Align>,
	c: &Cue,
	s: &Style,
) -> (f64, f64, bool) {
	let mut sys = lock_system();
	let b = shape(&mut sys.font_system, req, align, c, s);
	let (mut w, mut h, mut missing) = (0f64, 0f64, false);
	for r in b.layout_runs() {
		w = w.max(r.line_w as f64);
		h = h.max((r.line_top + r.line_height) as f64);
		missing |= r.glyphs.iter().any(|g| g.glyph_id == 0)
	}
	(w.ceil().max(1.), h.ceil().max(1.), missing)
}
pub(crate) fn extent(s: &Style, em: f64) -> f64 {
	let e = &s.effects;
	let amount = if e.bypass {
		0.
	} else {
		e.stroke.max(e.glow).max(if e.shadow_color[3] > 0 {
			e.softness + e.shadow[0].abs().max(e.shadow[1].abs())
		} else {
			0.
		})
	};
	((s.padding + amount) * em).ceil()
}
pub(crate) fn fraction(c: &Cue, s: &Style, tick: i64) -> f64 {
	let a = &s.animation;
	let d = (a.duration.min(c.end - c.start) - 1).max(0);
	let x = if d == 0 {
		1.
	} else {
		((tick - c.start) as f64 / d as f64).clamp(0., 1.)
	};
	if a.smooth {
		x * x * (3. - 2. * x)
	} else {
		x
	}
}
fn over(pixel: &mut [u8; 4], color: [u8; 4], coverage: u8) {
	let a = coverage as u32 * color[3] as u32 / 255;
	if a == 0 {
		return;
	}
	let old = pixel[3] as u32 * (255 - a) / 255;
	for i in 0..3 {
		pixel[i] = ((pixel[i] as u32 * old + color[i] as u32 * a) / (a + old)) as u8
	}
	pixel[3] = (a + old) as u8;
}
fn filter(src: &[u8], w: usize, r: usize, maximum: bool) -> Vec<u8> {
	if r == 0 {
		return src.to_vec();
	}
	let h = src.len() / w;
	let mut data = src.to_vec();
	let mut dest = vec![0; src.len()];
	for (n, m, stride, step) in [(w, h, 1, w), (h, w, w, 1)] {
		for j in 0..m {
			let mut queue = std::collections::VecDeque::<usize>::new();
			let mut sum = 0u64;
			let mut end = 0;
			let val = |i: usize| data[j * step + i * stride];
			for i in 0..n {
				while end < (i + r + 1).min(n) {
					sum += val(end) as u64;
					if maximum {
						while queue.back().is_some_and(|&k| val(k) <= val(end)) {
							queue.pop_back();
						}
						queue.push_back(end)
					}
					end += 1;
				}
				if i > r {
					let old = i - r - 1;
					sum -= val(old) as u64;
					if queue.front() == Some(&old) {
						queue.pop_front();
					}
				}
				dest[j * step + i * stride] = if maximum {
					val(queue[0])
				} else {
					(sum / (2 * r + 1) as u64) as u8
				};
			}
		}
		std::mem::swap(&mut data, &mut dest);
	}
	data
}
fn rect(out: &mut [[u8; 4]], w: usize, b: [f64; 4], r: f64, color: [u8; 4]) {
	let [x, y, right, bottom] = b;
	let h = out.len() / w;
	let r = r
		.min((right - x).max(0.) / 2.)
		.min((bottom - y).max(0.) / 2.);
	for j in y.max(0.) as usize..(bottom.ceil() as usize).min(h) {
		for i in x.max(0.) as usize..(right.ceil() as usize).min(w) {
			let dx = (x + r - i as f64 - 0.5)
				.max(i as f64 + 0.5 - right + r)
				.max(0.);
			let dy = (y + r - j as f64 - 0.5)
				.max(j as f64 + 0.5 - bottom + r)
				.max(0.);
			if dx * dx + dy * dy <= r * r {
				over(&mut out[j * w + i], color, 255)
			}
		}
	}
}
pub(crate) fn raster(
	req: &TextLayoutRequest,
	display_w: f64,
	align: Option<Align>,
	c: &Cue,
	s: &Style,
	tick: i64,
	(w, h): (usize, usize),
	(dx, dy): (f64, f64),
) -> Vec<[u8; 4]> {
	let mut sys = lock_system();
	let b = shape(&mut sys.font_system, req, align, c, s);
	let TextSystem {
		font_system,
		swash_cache,
	} = &mut *sys;
	let em = req.font_size_pt / 0.75;
	let mut fill = vec![[0; 4]; w * h];
	let mut out = fill.clone();
	let mut mask = vec![0; w * h];
	let e = &s.effects;
	let a = &s.animation;
	let progress = fraction(c, s, tick);
	let slide = if a.motion == Motion::Slide {
		a.distance * display_w * if a.reverse { -1. } else { 1. }
	} else {
		0.
	};
	let dx = dx - slide.min(0.);
	let mut offsets = vec![0];
	offsets.extend(c.text.match_indices('\n').map(|(i, _)| i + 1));
	let units = c.units(a.unit);
	let end = a.last.min(units.len());
	let count = end.saturating_sub(a.first);
	let explicit = a.unit == Unit::Word && !c.words.is_empty() && c.words.len() == units.len();
	let pad = s.padding * em;
	let mut bottom = dy;
	for run in b.layout_runs() {
		let base = offsets.get(run.line_i).copied().unwrap_or_default();
		let y = dy + run.line_y as f64;
		let left = run
			.glyphs
			.iter()
			.map(|g| g.x)
			.reduce(f32::min)
			.unwrap_or(0.) as f64
			+ dx;
		bottom = dy + (run.line_top + run.line_height) as f64;
		if !e.bypass && e.per_line && e.background[3] != 0 {
			rect(
				&mut out,
				w,
				[
					left - pad,
					dy + run.line_top as f64 - pad,
					left + run.line_w as f64 + pad,
					bottom + pad,
				],
				e.radius * em,
				e.background,
			)
		}
		for g in run.glyphs {
			let pos = base + g.start;
			let span = c
				.spans
				.get(c.spans.partition_point(|s| s.end <= pos))
				.filter(|s| s.start <= pos);
			let mut color = span.map_or(s.rgba, |v| v.color);
			let index = units
				.partition_point(|&(start, _)| start <= pos)
				.saturating_sub(1);
			let mut shift = 0.;
			let mut opacity = 1.;
			if index >= a.first && index < end && pos >= units[index].0 {
				let n = if a.reverse {
					end - 1 - index
				} else {
					index - a.first
				};
				let active = if explicit {
					let word = &c.words[if a.reverse { a.first + n } else { index }];
					let t = tick - c.start;
					if a.motion == Motion::Highlight {
						word.start <= t && t < word.end
					} else {
						word.start <= t
					}
				} else {
					progress * count as f64 > n as f64
				};
				let local = if explicit {
					let word = &c.words[a.first + n];
					if word.end - word.start == 1 {
						if tick - c.start >= word.start {
							1.
						} else {
							0.
						}
					} else {
						((tick - c.start - word.start) as f64
							/ (word.end - word.start - 1).max(1) as f64)
							.clamp(0., 1.)
					}
				} else {
					(progress * count as f64 - n as f64).clamp(0., 1.)
				};
				match a.motion {
					Motion::Fade => opacity = local,
					Motion::Slide => shift = slide * (1. - local),
					Motion::Reveal if !active => continue,
					Motion::Highlight if active => color = a.color,
					_ => {}
				}
			}
			let p = g.physical(((dx + shift) as f32, y as f32), 1.);
			let mut paint = |x: i32, y: i32, alpha: u8| {
				if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
					let alpha = (alpha as f64 * opacity).round() as u8;
					let at = y as usize * w + x as usize;
					mask[at] = mask[at].max(alpha);
					over(&mut fill[at], color, alpha)
				}
			};
			swash_cache.with_pixels(font_system, p.cache_key, WHITE, |x, y, col| {
				paint(p.x + x, p.y + y, col.a())
			});
			if span.map_or(s.underline, |v| v.underline) {
				let l = (dx + shift + g.x as f64).round() as i32;
				for x in l..l.saturating_add(g.w.ceil() as i32) {
					for d in 0..(em / 16.).ceil() as i32 {
						paint(x, (y + em * 0.08) as i32 + d, 255)
					}
				}
			}
		}
	}
	drop(sys);
	if !e.bypass {
		if !e.per_line && e.background[3] != 0 {
			rect(
				&mut out,
				w,
				[dx - pad, dy - pad, dx + req.wrap_width + pad, bottom + pad],
				e.radius * em,
				e.background,
			)
		}
		for (r, offset, color, maximum) in [
			(e.softness, e.shadow, e.shadow_color, false),
			(e.glow, [0.; 2], e.glow_color, false),
			(e.stroke, [0.; 2], e.stroke_color, true),
		] {
			if color[3] == 0 || r == 0. && offset == [0.; 2] {
				continue;
			}
			let blurred = filter(&mask, w, (r * em).ceil() as usize, maximum);
			let (ox, oy) = (
				(offset[0] * em).round() as i32,
				(offset[1] * em).round() as i32,
			);
			for (i, &alpha) in blurred.iter().enumerate() {
				if alpha == 0 {
					continue;
				}
				let x = (i % w) as i32 + ox;
				let y = (i / w) as i32 + oy;
				if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
					over(&mut out[y as usize * w + x as usize], color, alpha)
				}
			}
		}
	}
	for (p, f) in out.iter_mut().zip(fill) {
		over(p, f, 255);
	}
	out
}
