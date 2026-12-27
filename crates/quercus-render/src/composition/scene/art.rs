//! Static artwork is rasterized once per snapshot, on first use.
use super::*;
use quercus_node::nodes::textbackend::{
	TextLayoutMode, TextLayoutRequest, TextRenderTarget, TextRenderTransform,
};
use std::sync::{Arc, OnceLock};
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Text {
	pub size: [u32; 2],
	pub text: String,
	pub rgba: [u8; 4],
	pub points: f64,
	#[serde(default)]
	pub font: String,
}
pub(super) struct Artwork {
	pub size: [u32; 2],
	rgba: [u8; 4],
	text: Option<Text>,
	pixels: OnceLock<Arc<[u8]>>,
}
impl Artwork {
	pub fn new(size: [u32; 2], rgba: [u8; 4], text: Option<Text>) -> Self {
		Self {
			size,
			rgba,
			text,
			pixels: OnceLock::new(),
		}
	}
	pub fn pixels(&self) -> Arc<[u8]> {
		self.pixels
			.get_or_init(|| {
				let [w, h] = self.size;
				let mut alpha = vec![0u8; (w * h) as usize];
				if let Some(t) = &self.text {
					let request = TextLayoutRequest {
						text: t.text.clone(),
						mode: TextLayoutMode::PlainText,
						font_family: t.font.clone(),
						font_size_pt: t.points,
						dots_per_meter: 3780,
						wrap_width: w as f64,
						center_horizontally: false,
					};
					let transform = TextRenderTransform {
						scale: 1.,
						..Default::default()
					};
					crate::textengine::render(
						&request,
						&transform,
						TextRenderTarget {
							data: &mut alpha,
							width: w as i32,
							height: h as i32,
							linesize_bytes: w as i32,
							channel_count: 1,
						},
					);
				} else {
					for y in 0..h {
						for x in 0..w {
							let u = (2. * x as f64 + 1.) / w as f64 - 1.;
							let v = (2. * y as f64 + 1.) / h as f64 - 1.;
							let edge = (1. - u.hypot(v)) * h as f64 / 2.;
							alpha[(y * w + x) as usize] =
								((edge + 1.).clamp(0., 1.) * 255.).round() as u8;
						}
					}
				}
				let [r, g, b, a] = self.rgba;
				alpha
					.into_iter()
					.flat_map(|v| [r, g, b, ((v as u16 * a as u16 + 127) / 255) as u8])
					.collect::<Vec<_>>()
					.into()
			})
			.clone()
	}
}

impl Artwork {
	// The original shape node produces associated color. Its unpremultiply
	// node restores the straight-alpha contract of the v1 canvas.
	pub fn image(&self, gpu: Option<&gpu::Gpu>) -> Result<raster::Image<'static>, &'static str> {
		let Some(gpu) = gpu.filter(|_| self.text.is_none()) else {
			return Ok(raster::Image::Shared(self.pixels()));
		};
		use quercus_node::{handle, jobs::ShaderJobPayload, value::NodeValueRow};
		let [w, h] = self.size;
		let [r, g, b, a] = self.rgba.map(|v| v as f64 / 255.);
		let mut hooks = crate::eval::RenderEvalHooks::new();
		hooks.frame_size = Some((w as i32, h as i32));
		let shape = hooks
			.process_shader_job(&ShaderJobPayload {
				type_id: "org.olivevideoeditor.Olive.shape".into(),
				shader_id: "shape".into(),
				params: NodeValueRow::from([
					(
						"color_in".into(),
						NodeValue::Color([r * a, g * a, b * a, a]),
					),
					("type_in".into(), NodeValue::Combo(1)),
					("size_in".into(), NodeValue::Vec2([w as f64, h as f64])),
					("pos_in".into(), NodeValue::Vec2([0., 0.])),
				]),
				..Default::default()
			})
			.ok_or("GPU shape failed")?;
		let straight = hooks
			.process_shader_job(&ShaderJobPayload {
				type_id: "org.olivevideoeditor.Olive.unpremult".into(),
				effect_input: "tex_in".into(),
				params: NodeValueRow::from([
					(
						"tex_in".into(),
						NodeValue::Texture(handle::make_owned(shape)),
					),
					("unpremult_channel_in".into(), NodeValue::Combo(4)),
				]),
				..Default::default()
			})
			.ok_or("GPU shape alpha failed")?;
		Ok(raster::Image::Device(gpu.pack(&straight, false)?))
	}
}
