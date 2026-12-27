use super::*;
use crate::composition::playback::Media;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mix {
	#[serde(default)]
	gain_db: f32,
	#[serde(default)]
	pan: f32,
	#[serde(default)]
	mute: bool,
}
impl Default for Mix {
	fn default() -> Self {
		Self {
			gain_db: 0.,
			pan: 0.,
			mute: false,
		}
	}
}
impl Mix {
	pub fn validate(&self) -> Result<(), &'static str> {
		if !(-120.0..=24.).contains(&self.gain_db) || !(-1.0..=1.).contains(&self.pan) {
			return Err("audio controls out of range");
		}
		Ok(())
	}
}
fn tick(t: Rational) -> i64 {
	(t.to_f64() * 48000.).round() as i64
}
impl Composition<Content> {
	pub(in crate::composition) fn audible(&self) -> bool {
		self.layers.iter().any(|l| {
			l.enabled
				&& !l.source.audio.as_ref().is_some_and(|m| m.mute)
				&& match &l.source.kind {
					Kind::Comp(c) => c.audible(),
					_ => l.source.audio.is_some(),
				}
		})
	}
	pub(in crate::composition) fn mix(
		&self,
		media: &mut Media,
		start: i64,
		out: &mut [f32],
		gain: [f32; 2],
	) -> Result<(), String> {
		for layer in &self.layers {
			let c = &layer.source;
			let mix = c.audio.as_ref();
			if !layer.enabled || mix.is_some_and(|m| m.mute) {
				continue;
			}
			let origin = tick(layer.start);
			let begin = start.max(origin).max(0);
			let end = (start + (out.len() / 2) as i64)
				.min(tick(layer.end))
				.min(tick(self.duration));
			if begin >= end {
				continue;
			}
			let source = tick(layer.source_in) + begin - origin;
			let dst = &mut out[(begin - start) as usize * 2..(end - start) as usize * 2];
			let levels = if let Some(m) = mix {
				let v = 10f32.powf(m.gain_db / 20.);
				[
					gain[0] * v * (1. - m.pan.max(0.)),
					gain[1] * v * (1. + m.pan.min(0.)),
				]
			} else {
				gain
			};
			match &c.kind {
				Kind::Comp(child) => child.mix(media, source, dst, levels)?,
				Kind::Media(_, name) | Kind::Audio(name) if mix.is_some() => {
					let skip = ((-source).max(0) as usize).min(dst.len() / 2) * 2;
					if skip == dst.len() {
						continue;
					}
					let data = media.samples(name, source.max(0), dst.len() - skip)?;
					for (j, (d, v)) in dst[skip..].iter_mut().zip(data).enumerate() {
						*d += v * levels[j % 2]
					}
				}
				_ => {}
			}
		}
		Ok(())
	}
}
