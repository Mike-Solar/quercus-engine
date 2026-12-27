use super::*;
use crate::{eval, ticket::MontageEffect};
use quercus_core::{texture::Texture, PixelFormat};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Effect {
	#[serde(default = "visible")]
	pub enabled: bool,
	type_id: String,
	#[serde(default)]
	params: BTreeMap<String, f64>,
	#[serde(default)]
	input: Option<String>,
}
impl Effect {
	pub fn run(
		&self,
		image: &raster::Image,
		size: [u32; 2],
		time: Rational,
	) -> Result<Vec<u8>, String> {
		let [w, h] = size;
		let value = |key: &str, d| self.params.get(key).copied().unwrap_or(d);
		match self.type_id.as_str() {
			"blur" | "exposure" | "saturation" => {
				return Ok(filter::apply(
					image,
					size,
					value("radius", 0.).clamp(0., 128.) as usize,
					value("stops", 0.).clamp(-16., 16.),
					value("factor", 1.).clamp(0., 8.),
				))
			}
			"invert" => {
				return Ok((0..bytes(size)?)
					.step_by(4)
					.flat_map(|i| {
						let [r, g, b, a] = image.get(i);
						[255 - r, 255 - g, 255 - b, a]
					})
					.collect())
			}
			_ => {}
		}
		let mut frame = eval::generate_frame(time, (w as i32, h as i32), PixelFormat::F32)
			.map_err(|e| e.to_string())?;
		let stride = frame.linesize_bytes();
		for (y, row) in frame
			.data
			.chunks_exact_mut(stride)
			.take(h as usize)
			.enumerate()
		{
			for (x, p) in row.chunks_exact_mut(16).take(w as usize).enumerate() {
				let rgba = image.get((y * w as usize + x) * 4);
				let a = rgba[3] as f32 / 255.;
				for (i, c) in p.chunks_exact_mut(4).enumerate() {
					c.copy_from_slice(
						&if i == 3 { a } else { a * rgba[i] as f32 / 255. }.to_le_bytes(),
					)
				}
			}
		}
		let fx = MontageEffect {
			type_id: self.type_id.clone(),
			enabled: true,
			params: self
				.params
				.iter()
				.map(|(k, v)| (k.clone(), NodeValue::Float(*v)))
				.collect(),
			metadata: Default::default(),
			project: Default::default(),
			effect_input_id: Some(self.input.clone().unwrap_or_else(|| "Source".into())),
		};
		let out = eval::checked_plugins(false, || {
			eval::apply_montage_effect(Texture::Cpu(frame), &fx, time).to_frame()
		})
		.map_err(|e| e.to_string())?;
		let stride = out.linesize_bytes();
		if out.format != PixelFormat::F32
			|| out.channels != 4
			|| out.width != w as i32
			|| out.height != h as i32
			|| stride < w as usize * 16
			|| out.data.len() / stride < h as usize
		{
			return Err("invalid effect output".into());
		}
		let mut result = Vec::with_capacity(bytes(size)?);
		for row in out.data.chunks_exact(stride).take(h as usize) {
			for p in row.chunks_exact(16).take(w as usize) {
				let read = |i: usize| f32::from_le_bytes(p[i..i + 4].try_into().unwrap());
				let a = read(12);
				let byte = |v: f32| (v * 255.).round() as u8;
				result.extend([0, 4, 8].map(|i| if a > 0. { byte(read(i) / a) } else { 0 }));
				result.push(byte(a));
			}
		}
		Ok(result)
	}
}
