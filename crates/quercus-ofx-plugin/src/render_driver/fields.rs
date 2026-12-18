//! Fielded CPU requests use full-height output images. Weave the selected
//! rows only, even if a plug-in writes every row of its scratch output.
use super::*;
use crate::{
	error::{Error, Result},
	host::PROP_FIELD_ORDER,
};
pub(crate) const IMAGE: &str = "OfxImagePropField";
const LOWER: &str = "OfxFieldLower";
const UPPER: &str = "OfxFieldUpper";
const BOTH: &str = "OfxFieldBoth";
const NONE: &str = "OfxFieldNone";

fn text(s: &str) -> Value {
	Value::String(std::ffi::CString::new(s).unwrap())
}
pub(super) fn order(tex: &Texture) -> i32 {
	match tex {
		Texture::Cpu(f) if matches!(f.params.interlacing, 1 | 2) => f.params.interlacing,
		_ => 0,
	}
}
pub(super) fn job_order(job: &RenderJob) -> i32 {
	std::iter::once(&job.dst)
		.chain(job.src.iter())
		.chain(job.inputs.iter().map(|(_, t)| t))
		.map(order)
		.find(|v| *v != 0)
		.unwrap_or(0)
}
pub(super) fn set_order(clip: &crate::clip::ClipInstance, order: i32) {
	clip.props.set_one(
		PROP_FIELD_ORDER,
		text(match order {
			1 => UPPER,
			2 => LOWER,
			_ => NONE,
		}),
	);
}
pub(super) fn active(inst: &Instance) -> bool {
	inst.clips.iter().any(|c|matches!(c.props.get(PROP_FIELD_ORDER,0),Some(Value::String(s)) if matches!(s.to_bytes(),b"OfxFieldLower"|b"OfxFieldUpper")))
}

pub(super) fn twice(
	inst: &Instance,
	animations: &[(String, quercus_node::keyframe::KeyframeTrack)],
) -> bool {
	!matches!(
		inst.plugin
			.descriptor
			.props
			.get("OfxImageEffectPluginPropFieldRenderTwiceAlways", 0),
		Some(Value::Int(0))
	) || animations.iter().any(|(_, t)| !t.keys().is_empty())
		|| inst
			.params
			.params
			.iter()
			.any(|p| p.animation_track().is_some_and(|t| !t.keys().is_empty()))
}
pub(super) fn validate(job: &RenderJob) -> Result<()> {
	let first = job_order(job);
	if first != 0
		&& (job.dst.size().1 % 2 != 0
			|| job
				.src
				.iter()
				.chain(job.inputs.iter().map(|(_, t)| t))
				.any(|t| order(t) != 0 && t.size().1 % 2 != 0))
	{
		return Err(Error::Invalid);
	}
	if job
		.src
		.iter()
		.chain(job.inputs.iter().map(|(_, t)| t))
		.chain(job.temporal_inputs.iter().map(|(_, _, t)| t))
		.map(order)
		.any(|o| o != 0 && o != first)
	{
		return Err(Error::Failed("incompatible OFX input field orders".into()));
	}
	Ok(())
}
pub(super) fn needs(
	inst: &Instance,
	time: f64,
	rate: f64,
	second: bool,
) -> Result<Vec<(String, Vec<OfxRangeD>)>> {
	let mut needs = inst.get_frames_needed(time, rate)?;
	if second && inst.uses_temporal_access() {
		for (name, mut ranges) in inst.get_frames_needed(time + 0.5 / rate, rate)? {
			if let Some((_, previous)) = needs.iter_mut().find(|(n, _)| n == &name) {
				previous.append(&mut ranges)
			} else {
				needs.push((name, ranges))
			}
		}
	}
	Ok(needs)
}
pub(super) fn render(
	inst: &Instance,
	job: &RenderJob,
	depth: crate::image::BitDepth,
	components: crate::image::Components,
	par: f64,
	full: OfxRectD,
	dst: &mut Texture,
) -> Result<()> {
	let order = job_order(job);
	let twice = twice(inst, &job.animations);
	let passes: &[&str] = if !twice {
		&[BOTH]
	} else if order == 1 {
		&[UPPER, LOWER]
	} else {
		&[LOWER, UPPER]
	};
	let scale = RenderScale { x: 1., y: 1. };
	let mut woven = Image::allocate(depth, components, full);
	let stride = woven.row_bytes();
	for (i, field) in passes.iter().enumerate() {
		let time = job.time + i as f64 * 0.5 / job.project.sanitized().frame_rate;
		if !time.is_finite() {
			return Err(Error::Invalid);
		}
		if i > 0 {
			notify_animated_params(inst, &job.animations, time)?;
		}
		let image = Arc::new(Image::allocate(depth, components, full));
		image.set_geometry(par, scale, full);
		image.props.set_one(IMAGE, text(field));
		inst.render_locked(time, scale, full, image.clone())?;
		if inst.cancel.load(std::sync::atomic::Ordering::Relaxed) {
			return Err(Error::State);
		}
		for (y, row) in woven.data.chunks_exact_mut(stride).rev().enumerate() {
			if *field == BOTH || y % 2 == usize::from(*field == UPPER) {
				row.copy_from_slice(&image.data[y * stride..][..stride]);
			}
		}
	}
	if depth == crate::image::BitDepth::Float {
		write_output_frame(dst, &woven)
	} else {
		write_output_frame(dst, &woven.convert_depth(crate::image::BitDepth::Float))
	}
}

/// Extract after conversion, respecting input row stride. Both fields are
/// always present in the source frame, including for a half-frame request.
pub(crate) fn extract(
	clip: &crate::clip::ClipInstance,
	img: Image,
	par: f64,
	time: f64,
	order: i32,
) -> Result<Image> {
	let Some(output) = crate::suites::current_output() else {
		return Ok(img);
	};
	let Some(Value::String(field)) = output.props().get(IMAGE, 0) else {
		return Ok(img);
	};
	let parity = match field.to_bytes() {
		b"OfxFieldLower" => 0,
		b"OfxFieldUpper" => 1,
		b"OfxFieldBoth" => {
			img.props.set_one(IMAGE, text(BOTH));
			return Ok(img);
		}
		_ => return Ok(img),
	};
	// A temporal fetch can address the other field in the same action.
	let parity = if let Some(ctx) = crate::suites::render_ctx() {
		let phase = crate::suites::frame_time(time - ctx.time).rem_euclid(1.);
		if (phase - 0.5).abs() < 1e-8 {
			1 - parity
		} else {
			parity
		}
	} else {
		parity
	};
	let field = if parity == 1 { UPPER } else { LOWER };
	if !matches!(order, 1 | 2) {
		return Ok(img);
	}
	let mode = clip.props.get(crate::descriptor::CLIP_FIELD_EXTRACTION, 0);
	let single = match mode {
		Some(Value::String(s)) if s.to_bytes() == b"OfxFieldBoth" => {
			img.props.set_one(IMAGE, text(BOTH));
			return Ok(img);
		}
		Some(Value::String(s)) if s.to_bytes() == b"OfxFieldSingle" => true,
		_ => false,
	};
	let mut bounds = img.bounds();
	let stride = img.row_bytes();
	let height = bounds.y2 as usize;
	if bounds.y1 != 0. || height <= parity {
		return Err(Error::Invalid);
	}
	let rows = (height + 1 - parity) / 2;
	if single {
		bounds.y2 = rows as f64;
	}
	let mut result = Image::allocate(img.depth(), img.components(), bounds);
	for (y, row) in result.data.chunks_exact_mut(stride).enumerate() {
		let index = if single { y } else { (y / 2).min(rows - 1) };
		let start = (2 * index + parity) * stride;
		row.copy_from_slice(&img.data[start..start + stride]);
	}
	result.set_geometry(par, RenderScale { x: 1., y: 1. }, bounds);
	result.props.set_one(IMAGE, text(field));
	Ok(result)
}
