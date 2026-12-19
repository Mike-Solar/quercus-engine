//! Sequence-space caption plane. Composited above picture only after all
//! temporal samples, transitions and adjustment layers have been evaluated.
use super::{generate_frame, Error, PixelFormat, ProjectMetadata, Rational, Result, Texture};
use crate::textengine::typography;
use cosmic_text::Align;
use quercus_node::{
	graph::Graph,
	id::NodeId,
	nodes::textbackend::{TextLayoutMode, TextLayoutRequest},
	sequence::SequenceBehavior,
	track::{TrackBehavior, TrackListBehavior, TrackType},
};

pub(super) fn overlay(
	graph: &Graph,
	viewer: NodeId,
	time: Rational,
	size: (i32, i32),
	metadata: ProjectMetadata,
	selection: Option<&[TrackBehavior]>,
) -> Result<Option<Texture>> {
	let get = |id| graph.get(id)?.behavior.as_any();
	let Some(seq) = get(viewer).and_then(|a| a.downcast_ref::<SequenceBehavior>()) else {
		return Ok(None);
	};
	let Some(params) = seq.video_params.first() else {
		return Ok(None);
	};
	let rate = params.frame_rate;
	if rate.numerator() <= 0 || rate.denominator() <= 0 || time.denominator() <= 0 {
		return Ok(None);
	}
	let tick = sequence_tick(time, rate);

	let tracks = if let Some(selected) = selection {
		selected.iter().collect::<Vec<_>>()
	} else {
		seq.track_lists
			.iter()
			.filter_map(|id| get(*id)?.downcast_ref::<TrackListBehavior>())
			.filter(|l| l.kind == TrackType::Subtitle)
			.flat_map(|l| &l.tracks)
			.filter_map(|id| get(*id)?.downcast_ref::<TrackBehavior>())
			.collect::<Vec<_>>()
	};
	paint(tracks, time, tick, size, metadata)
}
pub(super) fn graphic(
	json: &str,
	text: &str,
	time: Rational,
	size: (i32, i32),
	meta: ProjectMetadata,
) -> Result<Option<Texture>> {
	let doc = quercus_captions::Captions::decode(json.as_bytes()).map_err(Error::Failed)?;
	let Some(mut t) = doc.tracks.into_iter().next() else {
		return Err(Error::Invalid);
	};
	let Some(c) = t.cues.first_mut() else {
		return Err(Error::Invalid);
	};
	if c.text != text {
		c.text = text.into();
		c.clear_text_metadata();
	}
	let tick = (time.to_f64() * meta.frame_rate).round().max(0.) as i64;
	// The video clip controls visibility. Hold the final animation pose after an extension.
	let tick = tick.min(c.end - 1);
	let mut node = TrackBehavior::new(TrackType::Subtitle);
	node.captions = Some(t);
	paint(vec![&node], time, tick, size, meta)
}
fn paint(
	tracks: Vec<&TrackBehavior>,
	time: Rational,
	tick: i64,
	size: (i32, i32),
	metadata: ProjectMetadata,
) -> Result<Option<Texture>> {
	let (w, h) = size;
	let mut layer = None;
	for node in tracks.into_iter().filter(|t| !t.muted) {
		let Some(t) = &node.captions else { continue };
		let Some(c) = t.active(tick) else { continue };
		let style = c.style.as_ref().unwrap_or(&t.style);
		if c.suppressed
			|| c.text.is_empty()
			|| (style.rgba[3] == 0 && c.spans.is_empty() && style.effects == Default::default())
		{
			continue;
		}
		let Some((req, align, [left, top, width, height, display_w], _)) =
			measure(node, tick, h, metadata)
		else {
			continue;
		};
		let x0 = left.floor().max(0.) as i32;
		let y0 = top.floor().max(0.) as i32;
		let mw = ((left + width).ceil().min(display_w.ceil()) as i32) - x0;
		let mh = ((top + height).ceil().min(h as f64) as i32) - y0;
		if mw <= 0 || mh <= 0 {
			continue;
		}
		if mw as i64 * mh as i64 > 64_000_000 {
			return Err(Error::NoMem);
		}
		let pad = typography::extent(style, style.size * h as f64);
		let pixels = typography::raster(
			&req,
			display_w,
			align,
			c,
			style,
			tick,
			(mw as usize, mh as usize),
			(left - x0 as f64 + pad, top - y0 as f64 + pad),
		);
		if layer.is_none() {
			layer = Some(generate_frame(time, size, PixelFormat::F32)?)
		}
		let frame = layer.as_mut().unwrap();
		let stride = frame.linesize_bytes();
		let ratio = w as f64 / display_w;
		for y in 0..mh {
			for x in (x0 as f64 * ratio).floor() as i32
				..(((x0 + mw) as f64 * ratio).ceil() as i32).min(w)
			{
				let mx = ((x as f64 + 0.5) / ratio).floor() as i32 - x0;
				if !(0..mw).contains(&mx) {
					continue;
				}
				let rgba = pixels[y as usize * mw as usize + mx as usize];
				let a = rgba[3] as f32 / 255.;
				if a == 0. {
					continue;
				}
				let off = (y0 + y) as usize * stride + x as usize * 16;
				let px = &mut frame.data[off..off + 16];
				// composite_tracks consumes straight RGBA.
				let old = f32::from_le_bytes(px[12..].try_into().unwrap()) * (1. - a);
				let alpha = a + old;
				for (channel, &color) in px.chunks_exact_mut(4).take(3).zip(&rgba) {
					let prior = f32::from_le_bytes(channel[..].try_into().unwrap());
					channel.copy_from_slice(
						&((prior * old + color as f32 / 255. * a) / alpha).to_le_bytes(),
					);
				}
				px[12..].copy_from_slice(&alpha.to_le_bytes());
			}
		}
	}
	Ok(layer.map(Texture::wrap_frame))
}

// A long frame timestamp can round down when reduced to the project's
// rational representation. Snap only an exact round trip, never a subframe.
fn sequence_tick(time: Rational, rate: Rational) -> i64 {
	let tick = (time.numerator() as i128 * rate.numerator() as i128)
		.div_euclid(time.denominator() as i128 * rate.denominator() as i128);
	let tick = tick.clamp(-1, i32::MAX as i128) as i64;
	if tick < i32::MAX as i64 && Rational::new(tick + 1, 1) / rate == time {
		tick + 1
	} else {
		tick
	}
}

#[test]
fn fractional_rate_boundaries() {
	let rate = Rational::new(60000, 1001);
	for tick in [0, 1, 2_145_401, 2_145_402] {
		assert_eq!(sequence_tick(Rational::new(tick, 1) / rate, rate), tick);
	}
	assert_eq!(sequence_tick(Rational::new(1000, 60000), rate), 0);
}

fn measure(
	node: &TrackBehavior,
	tick: i64,
	h: i32,
	metadata: ProjectMetadata,
) -> Option<(TextLayoutRequest, Option<Align>, [f64; 5], bool)> {
	let t = node.captions.as_ref()?;
	let c = t.active(tick)?;
	let style = c.style.as_ref().unwrap_or(&t.style);
	if c.suppressed
		|| c.text.is_empty()
		|| (style.rgba[3] == 0 && c.spans.is_empty() && style.effects == Default::default())
	{
		return None;
	}
	let layout = c.layout.as_ref().unwrap_or(&t.layout);
	// Shape at the sequence's display aspect, then sample the glyph
	// coverage back onto the requested (possibly proxy) pixel grid.
	let aspect = metadata.width / metadata.height;
	let display_w = (h as f64 * aspect).clamp(1., 32768.);
	let align = Some(match layout.align {
		0 => Align::Left,
		2 => Align::Right,
		_ => Align::Center,
	});
	let mut req = TextLayoutRequest {
		text: c.text.clone(),
		mode: TextLayoutMode::PlainText,
		font_family: style.font.clone(),
		font_size_pt: style.size * h as f64 * 0.75,
		dots_per_meter: 3780,
		wrap_width: (layout.width.min(1. - 2. * layout.margin_x) * display_w).max(1.),
		center_horizontally: false,
	};
	let pad = typography::extent(style, style.size * h as f64);
	req.wrap_width = (req.wrap_width - 2. * pad).max(1.);
	let measured = typography::dimensions(&req, align, c, style).0;
	req.wrap_width = if c.vtt_box {
		req.wrap_width
	} else if style.wrap {
		measured.min(req.wrap_width)
	} else {
		measured.min(32768.)
	};
	let width = req.wrap_width + 2. * pad;
	let (_, high, missing) = typography::dimensions(&req, align, c, style);
	let height = high + 2. * pad;
	let (left, top) = layout.origin(width / display_w, height / h as f64);
	let left = left * display_w;
	let motion = if style.animation.motion == quercus_captions::Motion::Slide {
		style.animation.distance * display_w * if style.animation.reverse { -1. } else { 1. }
	} else {
		0.
	};
	let left = left + motion.min(0.);
	let width = width + motion.abs();
	let top = top * h as f64;

	Some((req, align, [left, top, width, height, display_w], missing))
}

/// Normalized display bounds for the active cue, prior to aperture clipping.
pub fn caption_bounds(seq: &SequenceBehavior, node: &TrackBehavior, tick: i64) -> Option<[f64; 4]> {
	let [x, y, w, h, _] = caption_metrics(seq, node, tick)?;
	Some([x, y, w, h])
}
pub fn caption_metrics(
	seq: &SequenceBehavior,
	node: &TrackBehavior,
	tick: i64,
) -> Option<[f64; 5]> {
	let h = seq.video_params.first()?.height;
	if h <= 0 || node.muted {
		return None;
	}
	let (_, _, [x, y, w, height, width], missing) =
		measure(node, tick, h, ProjectMetadata::for_sequence(seq, true))?;
	let t = node.captions.as_ref()?;
	let cue = t.active(tick)?;
	let style = cue.resolved(t).0;
	let a = &style.animation;
	let (x, w) = if a.motion == quercus_captions::Motion::Slide
		&& typography::fraction(cue, style, tick) >= 1.
		&& cue
			.words
			.last()
			.is_none_or(|v| tick - cue.start >= v.end - 1)
	{
		let distance = a.distance * width * if a.reverse { -1. } else { 1. };
		(x - distance.min(0.), w - distance.abs())
	} else {
		(x, w)
	};
	Some([
		x / width,
		y / h as f64,
		w / width,
		height / h as f64,
		missing as u8 as f64,
	])
}
