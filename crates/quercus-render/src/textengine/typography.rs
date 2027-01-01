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
	if a.smooth { x * x * (3. - 2. * x) } else { x }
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
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selector {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub expression: Option<crate::composition::expression::Program>,
	#[serde(default)]
	pub rotate_x: f64,
	#[serde(default)]
	pub rotate_y: f64,
	#[serde(default)]
	pub depth: f64,
	#[serde(default)]
	pub blur: f64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub path: Option<[f64; 8]>,
	pub unit: Unit,
	pub first: usize,
	pub last: usize,
	pub reverse: bool,
	pub delay: f64,
	pub duration: f64,
	pub stagger: f64,
	pub x: f64,
	pub y: f64,
	pub scale: f64,
	pub rotation: f64,
	pub opacity: f64,
	pub color: [u8; 4],
	pub tint: f64,
	pub smooth: bool,
}
// Place glyph centres by distance along a cubic rather than its raw parameter.
struct Baseline {
	samples: Vec<(f64, f64, f64)>,
}
impl Baseline {
	fn new(p: [f64; 8]) -> Self {
		let mut samples = vec![(0., p[0], p[1])];
		for i in 1..=128 {
			let t = i as f64 / 128.;
			let u = 1. - t;
			let f = |k: usize| {
				u * u * u * p[k]
					+ 3. * u * u * t * p[k + 2]
					+ 3. * u * t * t * p[k + 4]
					+ t * t * t * p[k + 6]
			};
			let (x, y) = (f(0), f(1));
			let (s, a, b) = samples[i - 1];
			samples.push((s + (x - a).hypot(y - b), x, y));
		}
		Self { samples }
	}
	fn at(&self, d: f64) -> (f64, f64, f64) {
		let i = self
			.samples
			.partition_point(|v| v.0 <= d)
			.clamp(1, self.samples.len() - 1);
		let (s, x, y) = self.samples[i - 1];
		let (end, a, b) = self.samples[i];
		let angle = (b - y).atan2(a - x);
		let delta = d.min(end) - s;
		(
			x + angle.cos() * delta,
			y + angle.sin() * delta,
			angle.to_degrees(),
		)
	}
}
impl Selector {
	fn amount(&self, i: usize, count: usize, tick: i64) -> f64 {
		let end = self.last.min(count);
		if i < self.first || i >= end {
			return 0.;
		}
		let n = if self.reverse {
			end - 1 - i
		} else {
			i - self.first
		};
		let t = ((tick as f64 - self.delay - self.stagger * n as f64) / self.duration.max(1.))
			.clamp(0., 1.);
		let base = 1.
			- if self.smooth {
				t * t * (3. - 2. * t)
			} else {
				t
			};
		self.expression
			.as_ref()
			.and_then(|e| e.selector(tick as f64 / 1000., i, count, base))
			.map_or(base, |v| (v * 0.01).clamp(0., 1.))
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
	raster_stack(req, display_w, align, c, s, tick, (w, h), (dx, dy), &[])
}
pub(crate) fn raster_stack(
	req: &TextLayoutRequest,
	display_w: f64,
	align: Option<Align>,
	c: &Cue,
	s: &Style,
	tick: i64,
	(w, h): (usize, usize),
	(dx, dy): (f64, f64),
	selectors: &[Selector],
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
	let ranges: Vec<_> = selectors
		.iter()
		.map(|a| (a, c.units(a.unit), a.path.map(Baseline::new)))
		.collect();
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
						if tick - c.start >= word.start { 1. } else { 0. }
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
			let (mut rise, mut scale, mut angle) = (0., 1., 0.);
			let (mut rx, mut ry, mut z, mut blur) = (0., 0., 0., 0.);
			for (sel, range, path) in &ranges {
				let Some(i) = range
					.partition_point(|&(start, _)| start <= pos)
					.checked_sub(1)
				else {
					continue;
				};
				let amount = sel.amount(i, range.len(), tick);
				if i < sel.first || i >= sel.last {
					continue;
				}
				if let Some(path) = path {
					let centre = (g.x + 0.5 * g.w) as f64;
					let (px, py, tangent) = path.at(centre);
					shift += px - centre - dx;
					rise += py - y + em * 0.35;
					angle += tangent;
				}
				rx += amount * sel.rotate_x;
				ry += amount * sel.rotate_y;
				z += amount * sel.depth;
				blur += amount * sel.blur;
				shift += amount * sel.x;
				rise += amount * sel.y;
				scale *= 1. + amount * (sel.scale / 100. - 1.);
				angle += amount * sel.rotation;
				opacity *= 1. + amount * (sel.opacity / 100. - 1.);
				let tint = amount * (sel.tint / 100.).clamp(0., 1.);
				for (v, to) in color.iter_mut().zip(sel.color) {
					*v = (*v as f64 * (1. - tint) + to as f64 * tint).round() as u8;
				}
			}
			let (sx, cxrot) = rx.to_radians().sin_cos();
			let (sy, cyrot) = ry.to_radians().sin_cos();
			let focus = display_w.max(1.);
			if z <= -focus || cxrot.abs() < 1e-5 || cyrot.abs() < 1e-5 {
				continue;
			}
			scale *= focus / (focus + z);
			let pad = blur.round().clamp(0., 64.) as usize;
			if scale <= 0. || opacity <= 0. {
				continue;
			}
			let y = y + rise;
			let p = g.physical(((dx + shift) as f32, y as f32), 1.);
			let mut paint = |x: i32, y: i32, alpha: u8| {
				if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
					let alpha = (alpha as f64 * opacity).round() as u8;
					let at = y as usize * w + x as usize;
					mask[at] = mask[at].max(alpha);
					over(&mut fill[at], color, alpha)
				}
			};
			if scale == 1. && angle == 0. && pad == 0 && rx == 0. && ry == 0. {
				swash_cache.with_pixels(font_system, p.cache_key, WHITE, |x, y, col| {
					paint(p.x + x, p.y + y, col.a())
				});
			} else {
				// Inverse sample a glyph around its advance centre, preserving shaping.
				let Some(img) = swash_cache.get_image(font_system, p.cache_key) else {
					continue;
				};
				let b = img.placement;
				let (gw, gh) = (b.width as usize, b.height as usize);
				if gw == 0 || gh == 0 {
					continue;
				}
				let stride = img.data.len() / (gw * gh);
				if stride == 0 {
					continue;
				}
				let (sin, cos) = angle.to_radians().sin_cos();
				let (width, height) = (gw + pad * 4, gh + pad * 4);
				let blurred = if pad > 0 {
					if width.saturating_mul(height) > 16_777_216 {
						continue;
					}
					let mut alpha = vec![0; width * height];
					for j in 0..gh {
						for i in 0..gw {
							alpha[(j + 2 * pad) * width + i + 2 * pad] =
								img.data[(j * gw + i + 1) * stride - 1];
						}
					}
					Some(filter(&alpha, width, pad, false))
				} else {
					None
				};
				let (gw, gh) = (width, height);
				let (cx, cy) = (dx + shift + (g.x + g.w * 0.5) as f64, y - em * 0.35);
				let (left, top) = (
					p.x as f64 + b.left as f64 - cx - 2. * pad as f64,
					p.y as f64 - b.top as f64 - cy - 2. * pad as f64,
				);
				let r =
					scale.min(8.) * ((left.abs() + gw as f64).hypot(top.abs() + gh as f64)) + 1.;
				let sample = |x: isize, y: isize| {
					if x < 0 || y < 0 || x as usize >= gw || y as usize >= gh {
						0.
					} else {
						let at = y as usize * gw + x as usize;
						blurred
							.as_ref()
							.map_or_else(|| img.data[(at + 1) * stride - 1], |data| data[at])
							as f64
					}
				};
				for py in (cy - r).max(0.) as i32..(cy + r).min(h as f64) as i32 {
					for px in (cx - r).max(0.) as i32..(cx + r).min(w as f64) as i32 {
						let (u, v) = (
							(px as f64 + 0.5 - cx) / scale.min(8.),
							(py as f64 + 0.5 - cy) / scale.min(8.),
						);
						let (x, y) = (
							(u * cos + v * sin - sy * sx * (v * cos - u * sin) / cxrot) / cyrot
								- left
								- 0.5,
							(v * cos - u * sin) / cxrot - top - 0.5,
						);
						if x < -1. || y < -1. || x >= gw as f64 || y >= gh as f64 {
							continue;
						}
						let (i, j) = (x.floor() as isize, y.floor() as isize);
						let (a, b) = (x - i as f64, y - j as f64);
						let row = |k| sample(i, k) * (1. - a) + sample(i + 1, k) * a;
						paint(px, py, (row(j) * (1. - b) + row(j + 1) * b).round() as u8);
					}
				}
			}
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
