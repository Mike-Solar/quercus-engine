use super::*;
use std::collections::HashMap;

fn compose(p: Matrix, m: Matrix) -> Matrix {
	p.map(|[a, b, c]| {
		[
			a * m[0][0] + b * m[1][0],
			a * m[0][1] + b * m[1][1],
			a * m[0][2] + b * m[1][2] + c,
		]
	})
}

enum Image<'a> {
	Solid([u8; 4]),
	Pixels(&'a [u8]),
	Nested(Vec<u8>),
}
impl Image<'_> {
	fn get(&self, i: usize) -> [u8; 4] {
		let data = match self {
			Self::Solid(c) => return *c,
			Self::Pixels(d) => *d,
			Self::Nested(d) => d.as_slice(),
		};
		data[i..i + 4].try_into().unwrap()
	}
}
fn unit(v: u8) -> f64 {
	f64::from(v) / 255.
}
fn quantize(v: f64) -> u8 {
	(255. * v.clamp(0., 1.)).round() as u8
}
fn over(dst: &mut [u8], src: [u8; 4], opacity: f64, mode: Blend) {
	let a = unit(src[3]) * opacity;
	if a == 0. {
		return;
	}
	let b = unit(dst[3]);
	let alpha = a + b * (1. - a);
	for i in 0..3 {
		let s = unit(src[i]);
		let d = unit(dst[i]);
		let mixed = match mode {
			Blend::Normal => s,
			Blend::Multiply => s * d,
			Blend::Screen => s + d - s * d,
			Blend::Add => (s + d).min(1.),
		};
		dst[i] = quantize((a * ((1. - b) * s + b * mixed) + (1. - a) * b * d) / alpha);
	}
	dst[3] = quantize(alpha);
}
fn mask(m: Matte, p: &[u8]) -> f64 {
	let a = unit(p[3]);
	let value = match m {
		Matte::Alpha | Matte::InvertedAlpha => a,
		_ => a * (0.2126 * unit(p[0]) + 0.7152 * unit(p[1]) + 0.0722 * unit(p[2])),
	};
	if matches!(m, Matte::InvertedAlpha | Matte::InvertedLuma) {
		1. - value
	} else {
		value
	}
}
struct Pass<'a> {
	input: Option<&'a [u8]>,
	requests: Vec<serde_json::Value>,
	remaining: usize,
}
impl Pass<'_> {
	fn paint(
		&mut self,
		scene: &Composition<Content>,
		time: Rational,
	) -> Result<Vec<u8>, &'static str> {
		let len = bytes(scene.size())?;
		let render = self.input.is_some();
		let mut canvas = if render { vec![0; len] } else { vec![] };
		if time.numerator() < 0 || time >= scene.duration {
			return Ok(canvas);
		}
		let mut world = HashMap::new();
		let mut matte = Vec::new();
		let samples = scene.sample(time).map_err(|_| "invalid animation")?;
		for (i, sample) in samples.into_iter().enumerate() {
			let content = sample.source;
			let matrix = match content.parent {
				None => sample.matrix,
				Some(id) => compose(world[&id], sample.matrix),
			};
			if matrix.iter().flatten().any(|v| !v.is_finite()) {
				return Err("parent overflow");
			}
			world.insert(sample.id, matrix);
			let is_mask = scene
				.layers
				.get(i + 1)
				.is_some_and(|n| n.source.matte.is_some());
			let previous = std::mem::take(&mut matte);
			let dst = if is_mask {
				if render {
					matte.resize(len, 0)
				}
				&mut matte
			} else {
				&mut canvas
			};
			if !sample.visible {
				continue;
			}
			let t = sample.source_time;
			let (size, image) = match &content.kind {
				Kind::Null => continue,
				Kind::Solid(size, c) => (*size, Image::Solid(*c)),
				Kind::Media(size, name) => {
					let count = bytes(*size)?;
					if let Some(data) = self.input {
						let (head, tail) =
							data.split_at_checked(count).ok_or("short frame input")?;
						self.input = Some(tail);
						(*size, Image::Pixels(head))
					} else {
						self.requests.push(
							serde_json::json!({"name":name,"time":[t.numerator(),t.denominator()],"size":size}),
						);
						continue;
					}
				}
				Kind::Comp(child) => {
					let cost = len * 3;
					self.remaining = self
						.remaining
						.checked_sub(cost)
						.ok_or("nested frame budget exceeded")?;
					let frame = self.paint(child, t)?;
					self.remaining += cost;
					(child.size, Image::Nested(frame))
				}
			};
			if !render {
				continue;
			}
			let [[a, b, c], [d, e, f]] = matrix;
			let det = a * e - b * d;
			if !det.is_finite() {
				return Err("transform overflow");
			}
			if det == 0. {
				continue;
			}
			let width = scene.size[0] as usize;
			// Restrict inverse sampling to the transformed source bounds.
			let bounds = |[p, q, t]: [f64; 3], limit: u32| {
				let dx = p * f64::from(size[0]);
				let dy = q * f64::from(size[1]);
				let start = (t + dx.min(0.) + dy.min(0.)).floor() as usize;
				let end = (t + dx.max(0.) + dy.max(0.)).ceil() as usize;
				start..end.min(limit as usize)
			};
			let columns = bounds(matrix[0], scene.size[0]);
			for row in bounds(matrix[1], scene.size[1]) {
				let y = row as f64 + 0.5 - f;
				for column in columns.clone() {
					let index = row * width + column;
					let pixel = &mut dst[index * 4..][..4];
					let x = column as f64 + 0.5 - c;
					let u = (e * x - b * y) / det;
					let v = (a * y - d * x) / det;
					if !(0.0..size[0] as f64).contains(&u) || !(0.0..size[1] as f64).contains(&v) {
						continue;
					}
					let alpha = content
						.matte
						.map_or(1., |m| mask(m, &previous[index * 4..][..4]));
					over(
						pixel,
						image.get(4 * (v as usize * size[0] as usize + u as usize)),
						sample.opacity * alpha,
						content.blend,
					);
				}
			}
		}
		Ok(canvas)
	}
}
impl Project {
	/// Number of bytes required for the tightly packed straight RGBA8 output.
	pub fn output_len(&self) -> usize {
		bytes(self.root.size()).unwrap()
	}
	fn run(&self, time: Time, frames: Option<&[u8]>) -> Result<Vec<u8>, &'static str> {
		let t = seconds(time)?;
		if t.numerator() < 0 || t >= self.root.duration {
			return Err("outside composition");
		}
		let mut pass = Pass {
			input: frames,
			requests: vec![],
			remaining: 384 * 1024 * 1024,
		};
		let output = pass.paint(&self.root, t)?;
		match pass.input {
			None => serde_json::to_vec(
				&serde_json::json!({"size":self.root.size,"frames":pass.requests}),
			)
			.map_err(|_| "invalid plan"),
			Some([]) => Ok(output),
			Some(_) => Err("excess frame data"),
		}
	}
	/// JSON list of decoded frames required at this composition time.
	pub fn plan(&self, time: Time) -> Result<Vec<u8>, &'static str> {
		self.run(time, None)
	}
	/// Composite packed straight RGBA8 frames in request order.
	pub fn render(&self, time: Time, frames: &[u8]) -> Result<Vec<u8>, &'static str> {
		self.run(time, Some(frames))
	}
}
