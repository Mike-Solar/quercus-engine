//! Rasterize bounded, opaque labels. Scissored clears work in both core and
//! compatibility profiles without changing the overlay's shader or buffers.
use super::{status, DrawContext, OfxPointD};
use quercus_node::nodes::textbackend::{
	TextLayoutMode, TextLayoutRequest, TextRenderTarget, TextRenderTransform,
};
use quercus_render::textengine;

pub(super) fn draw(c: &DrawContext, label: &str, pos: OfxPointD, align: i32) -> Result<(), i32> {
	let x = (pos.x - c.origin.0) * c.pixel_scale.0;
	let y = (pos.y - c.origin.1) * c.pixel_scale.1;
	if !x.is_finite()
		|| !y.is_finite()
		|| label.len() > 1024
		|| align & !31 != 0
		|| !matches!(align & 28, 0 | 4 | 8 | 16 | 20)
	{
		return Err(status::ERR_VALUE);
	}
	if !crate::gl_bridge::is_current() {
		return Err(status::FAILED);
	}
	if label.is_empty() || c.colour[3] == 0. {
		return Ok(());
	}
	if c.colour[3] != 1. {
		return Err(status::ERR_UNSUPPORTED);
	}
	let req = TextLayoutRequest {
		text: label.into(),
		mode: TextLayoutMode::PlainText,
		font_family: String::new(),
		font_size_pt: 10.,
		dots_per_meter: 0,
		wrap_width: 0.,
		center_horizontally: false,
	};
	let size = textengine::measure(&req);
	let (w, h) = (size.width.ceil() as i32, size.height.ceil() as i32);
	if w <= 0 || h <= 0 {
		return Ok(());
	}
	if w > 8192 || h > 512 {
		return Err(status::ERR_VALUE);
	}
	let mut mask = vec![0; (w * h) as usize];
	textengine::render(
		&req,
		&TextRenderTransform {
			scale: 1.,
			..Default::default()
		},
		TextRenderTarget {
			data: &mut mask,
			width: w,
			height: h,
			linesize_bytes: w,
			channel_count: 1,
		},
	);
	let left = (x.round() as i64).saturating_sub(match align & 3 {
		2 => w,
		3 => w / 2,
		_ => 0,
	} as i64);
	let bottom = (y.round() as i64).saturating_sub(match align & 28 {
		4 => h,
		20 => h / 2,
		16 => h / 5,
		_ => 0,
	} as i64);
	if left < -(w as i64)
		|| bottom < -(h as i64)
		|| left > i32::MAX as i64
		|| bottom > i32::MAX as i64
	{
		return Ok(());
	}
	spans(&mask, w, h, left, bottom, c.colour)
}

fn spans(mask: &[u8], w: i32, h: i32, x: i64, y: i64, colour: [f32; 4]) -> Result<(), i32> {
	const SCISSOR: u32 = 0x0C11;
	let name = if cfg!(target_os = "macos") {
		"/System/Library/Frameworks/OpenGL.framework/OpenGL"
	} else if cfg!(windows) {
		"opengl32.dll"
	} else {
		"libGL.so.1"
	};
	// SAFETY: current GL context checked above. GL 1.1 system ABI, all symbols
	// resolved before mutating state, four-element query destinations.
	unsafe {
		let gl = libloading::Library::new(name).map_err(|_| status::FAILED)?;
		macro_rules! api {
			($sym:literal,$ty:ty) => {
				*gl.get::<$ty>($sym).map_err(|_| status::FAILED)?
			};
		}
		let get = api!(b"glGetIntegerv", unsafe extern "system" fn(u32, *mut i32));
		let getf = api!(b"glGetFloatv", unsafe extern "system" fn(u32, *mut f32));
		let enabled = api!(b"glIsEnabled", unsafe extern "system" fn(u32) -> u8);
		let enable = api!(b"glEnable", unsafe extern "system" fn(u32));
		let disable = api!(b"glDisable", unsafe extern "system" fn(u32));
		let scissor = api!(b"glScissor", unsafe extern "system" fn(i32, i32, i32, i32));
		let set = api!(
			b"glClearColor",
			unsafe extern "system" fn(f32, f32, f32, f32)
		);
		let clear = api!(b"glClear", unsafe extern "system" fn(u32));
		let mut old = [0; 4];
		let mut vp = [0; 4];
		let mut bg = [0.; 4];
		get(0x0C10, old.as_mut_ptr());
		get(0x0BA2, vp.as_mut_ptr());
		getf(0x0C22, bg.as_mut_ptr());
		let active = enabled(SCISSOR) != 0;
		let [vx, vy, vw, vh] = vp.map(i64::from);
		let [sx, sy, sw, sh] = if active { old } else { vp }.map(i64::from);
		let (l, b, r, t) = (
			vx.max(sx),
			vy.max(sy),
			(vx + vw).min(sx + sw).min(i32::MAX as i64),
			(vy + vh).min(sy + sh).min(i32::MAX as i64),
		);
		enable(SCISSOR);
		set(colour[0], colour[1], colour[2], 1.);
		for (row, data) in mask.chunks_exact(w as usize).enumerate() {
			let py = vy + y + h as i64 - 1 - row as i64;
			if py < b || py >= t {
				continue;
			}
			let mut i = 0;
			while i < data.len() {
				if data[i] < 128 {
					i += 1;
					continue;
				}
				let start = i;
				while i < data.len() && data[i] >= 128 {
					i += 1
				}
				let a = (vx + x + start as i64).max(l);
				let end = (vx + x + i as i64).min(r);
				if end > a {
					scissor(a as i32, py as i32, (end - a) as i32, 1);
					clear(0x4000);
				}
			}
		}
		scissor(old[0], old[1], old[2], old[3]);
		set(bg[0], bg[1], bg[2], bg[3]);
		if !active {
			disable(SCISSOR)
		}
	}
	Ok(())
}
