#[cfg(all(
	any(target_os = "linux", target_os = "macos", target_os = "windows"),
	any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod native;
use super::*;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Expr {
	TextIndex,
	TextTotal,
	SelectorValue,
	Time,
	Value,
	Constant(f64),
	Property(u64, String),
	Loop(f64),
	LoopOut(String),
	ValueAtTime(Box<Expr>),
	Wiggle(f64, f64),
	Random(f64, f64),
	Seeded(f64, bool, Box<Expr>),
	Div(Box<[Expr; 2]>),
	Sin(Box<Expr>),
	Cos(Box<Expr>),
	Add(Box<[Expr; 2]>),
	Mul(Box<[Expr; 2]>),
}
/// A compiled composition shares immutable expression programs across samples.
/// No parsing, code generation or global cache lock on the frame path.
#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct Program {
	tree: Expr,
	#[cfg(all(
		any(target_os = "linux", target_os = "macos", target_os = "windows"),
		any(target_arch = "x86_64", target_arch = "aarch64")
	))]
	#[serde(skip)]
	native: Option<native::Prepared>,
}
impl std::fmt::Debug for Program {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		self.tree.fmt(f)
	}
}
impl<'de> serde::Deserialize<'de> for Program {
	fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		let tree = Expr::deserialize(d)?;
		fn selector_supported(e: &Expr) -> bool {
			match e {
				Expr::Add(v) | Expr::Mul(v) | Expr::Div(v) => v.iter().all(selector_supported),
				Expr::Sin(v) | Expr::Cos(v) => selector_supported(v),
				Expr::Seeded(..)
				| Expr::ValueAtTime(_)
				| Expr::LoopOut(_)
				| Expr::Loop(_)
				| Expr::Property(..) => false,
				_ => true,
			}
		}
		if !selector_supported(&tree) {
			return Err(serde::de::Error::custom("invalid text selector expression"));
		}
		Ok(Self::new(tree))
	}
}
impl Program {
	pub(super) fn prepare(tree: Expr) -> std::sync::Arc<Self> {
		std::sync::Arc::new(Self::new(tree))
	}
	fn new(tree: Expr) -> Self {
		Self {
			#[cfg(all(
				any(target_os = "linux", target_os = "macos", target_os = "windows"),
				any(target_arch = "x86_64", target_arch = "aarch64")
			))]
			native: native::Prepared::new(&tree),
			tree,
		}
	}
	pub(crate) fn selector(
		&self,
		time: f64,
		index: usize,
		total: usize,
		amount: f64,
	) -> Option<f64> {
		#[cfg(all(
			any(target_os = "linux", target_os = "macos", target_os = "windows"),
			any(target_arch = "x86_64", target_arch = "aarch64")
		))]
		if let Some(kernel) = &self.native {
			if let Some(v) = kernel.sample(time, amount * 100., |node, _, _, _| {
				node.selector(time, index, total, amount)
			}) {
				return Some(v);
			}
		}
		self.tree.selector(time, index, total, amount)
	}
	fn eval<S>(
		&self,
		scene: &Composition<S>,
		time: Rational,
		local: Rational,
		base: &KeyframeTrack,
		default: f64,
		seed: u64,
		timeless: bool,
	) -> Option<f64> {
		#[cfg(all(
			any(target_os = "linux", target_os = "macos", target_os = "windows"),
			any(target_arch = "x86_64", target_arch = "aarch64")
		))]
		if let Some(kernel) = &self.native {
			let value = match base.value_at(local) {
				Some(NodeValue::Float(v)) => Some(v),
				None if base.is_empty() => Some(default),
				_ => None,
			};
			if let Some(v) = value.and_then(|v| {
				kernel.sample(local.to_f64(), v, |node, delta, fixed, arg| {
					if matches!(node, Expr::ValueAtTime(_)) {
						if !arg.is_finite() || arg.abs() > 1e8 {
							return None;
						}
						return match base.value_at(Rational::from_double(arg)) {
							Some(NodeValue::Float(n)) => Some(n),
							None if base.is_empty() => Some(default),
							_ => None,
						};
					}
					node.eval(
						scene,
						time,
						local,
						base,
						default,
						seed.wrapping_add(delta),
						fixed.unwrap_or(timeless),
					)
				})
			}) {
				return Some(v);
			}
		}
		self.tree
			.eval(scene, time, local, base, default, seed, timeless)
	}
}
impl Transform {
	pub fn property(&mut self, name: &str) -> Option<(&mut KeyframeTrack, f64)> {
		Some(match name {
			"x" => (&mut self.position[0], 0.),
			"y" => (&mut self.position[1], 0.),
			"anchor_x" => (&mut self.anchor[0], 0.),
			"anchor_y" => (&mut self.anchor[1], 0.),
			"scale_x" => (&mut self.scale[0], 1.),
			"scale_y" => (&mut self.scale[1], 1.),
			"rotation" => (&mut self.rotation, 0.),
			"opacity" => (&mut self.opacity, 1.),
			"blur" => (&mut self.blur, 0.),
			"exposure" => (&mut self.exposure, 0.),
			"saturation" => (&mut self.saturation, 1.),
			"source_time" => (&mut self.remap, 0.),
			_ => return None,
		})
	}
}
fn noise_at(i: i64, u: f64, seed: u64) -> f64 {
	let noise = |n: i64| {
		let mut z = (n as u64).wrapping_add(seed.wrapping_mul(0x9e3779b97f4a7c15));
		z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
		(z ^ (z >> 31)) as f64 / u64::MAX as f64 * 2. - 1.
	};
	noise(i) + (noise(i.saturating_add(1)) - noise(i)) * u * u * (3. - 2. * u)
}
impl Expr {
	pub(crate) fn selector(
		&self,
		time: f64,
		index: usize,
		total: usize,
		amount: f64,
	) -> Option<f64> {
		let eval = |e: &Expr| e.selector(time, index, total, amount);
		let v = match self {
			Self::Time => time,
			Self::TextIndex => (index + 1) as f64,
			Self::TextTotal => total as f64,
			Self::SelectorValue | Self::Value => amount * 100.,
			Self::Constant(v) => *v,
			Self::Sin(e) => eval(e)?.sin(),
			Self::Cos(e) => eval(e)?.cos(),
			Self::Add(e) => eval(&e[0])? + eval(&e[1])?,
			Self::Mul(e) => eval(&e[0])? * eval(&e[1])?,
			Self::Div(e) => eval(&e[0])? / eval(&e[1])?,
			Self::Random(a, b) => {
				a + (b - a) * (0.5 + 0.5 * noise_at(index as i64, 0., (time * 1e6).round() as u64))
			}
			Self::Wiggle(freq, amp) => {
				let t = time * freq;
				amount * 100. + amp * noise_at(t.floor() as i64, t - t.floor(), index as u64 + 1)
			}
			_ => return None,
		};
		v.is_finite().then_some(v)
	}

	pub fn valid(&self, exists: &impl Fn(u64) -> bool) -> bool {
		match self {
			Self::TextIndex | Self::TextTotal | Self::SelectorValue => false,
			Self::Loop(d) => (0.000001..=1e8).contains(d),
			Self::Property(id, k) => {
				exists(*id) && Transform::default().property(k).is_some() && k != "source_time"
			}
			Self::LoopOut(mode) => matches!(mode.as_str(), "cycle" | "pingpong" | "offset"),
			Self::Wiggle(freq, amp) => (0.0..=1e6).contains(freq) && amp.abs() <= 1e9,
			Self::Seeded(_, _, e) | Self::ValueAtTime(e) | Self::Sin(e) | Self::Cos(e) => {
				e.valid(exists)
			}
			Self::Div(e) | Self::Add(e) | Self::Mul(e) => e.iter().all(|v| v.valid(exists)),
			_ => true,
		}
	}
	fn eval<S>(
		&self,
		scene: &Composition<S>,
		time: Rational,
		local: Rational,
		base: &KeyframeTrack,
		default: f64,
		seed: u64,
		timeless: bool,
	) -> Option<f64> {
		let eval = |e: &Expr| e.eval(scene, time, local, base, default, seed, timeless);
		let raw = |track: &KeyframeTrack, t, d| match track.value_at(t) {
			Some(NodeValue::Float(v)) => Some(v),
			None if track.is_empty() => Some(d),
			_ => None,
		};
		Some(match self {
			Self::TextIndex | Self::TextTotal | Self::SelectorValue => return None,
			Self::Time => local.to_f64(),
			Self::Seeded(n, fixed, inner) => inner.eval(
				scene,
				time,
				local,
				base,
				default,
				seed.wrapping_add(n.to_bits().rotate_left(17)),
				*fixed,
			)?,
			Self::Random(a, b) => {
				let tick = if timeless {
					0
				} else {
					(local.to_f64() * 1e6).round() as i64
				};
				a + (b - a) * (0.5 + 0.5 * noise_at(tick, 0., seed))
			}
			Self::Constant(v) => *v,
			Self::Value => raw(base, local, default)?,
			Self::Div(e) => {
				let x = eval(&e[0])? / eval(&e[1])?;
				if !x.is_finite() {
					return None;
				}
				x
			}
			Self::ValueAtTime(e) => {
				let t = eval(e)?;
				if !t.is_finite() || t.abs() > 1e8 {
					return None;
				}
				raw(base, Rational::from_double(t), default)?
			}
			Self::Wiggle(freq, amp) => {
				let t = local.to_f64() * freq;
				let i = t.floor() as i64;
				let u = t - t.floor();
				raw(base, local, default)? + amp * noise_at(i, u, seed)
			}
			Self::LoopOut(mode) => {
				let keys = base.keys();
				if keys.len() < 2 || local <= keys.last()?.time {
					return raw(base, local, default);
				}
				let first = keys.first()?.time;
				let last = keys.last()?.time;
				let span = (last - first).to_f64();
				if span <= 0. {
					return None;
				}
				let elapsed = (local - first).to_f64();
				let cycles = (elapsed / span).floor();
				let phase = elapsed.rem_euclid(span);
				let t = if mode == "pingpong" && cycles.rem_euclid(2.) >= 1. {
					span - phase
				} else {
					phase
				};
				let delta = if mode == "offset" {
					cycles * (raw(base, last, default)? - raw(base, first, default)?)
				} else {
					0.
				};
				raw(base, first + Rational::from_double(t), default)? + delta
			}
			Self::Loop(d) => raw(
				base,
				Rational::from_double(local.to_f64().rem_euclid(*d)),
				default,
			)?,
			Self::Property(id, k) => {
				let l = scene.layers.iter().find(|l| l.id == *id)?;
				let mut t = l.transform.clone();
				let (track, d) = t.property(k)?;
				raw(track, time - l.start, d)?
			}
			Self::Sin(e) => eval(e)?.sin(),
			Self::Cos(e) => eval(e)?.cos(),
			Self::Add(e) => eval(&e[0])? + eval(&e[1])?,
			Self::Mul(e) => eval(&e[0])? * eval(&e[1])?,
		})
	}
}
impl<S> Layer<S> {
	pub fn evaluated(
		&self,
		scene: &Composition<S>,
		time: Rational,
	) -> Result<Sample<'_, S>, Error> {
		if self.transform.expressions.is_empty() {
			return self.at(time, &self.transform);
		}
		let mut t = self.transform.clone();
		for (name, e) in &self.transform.expressions {
			let (track, d) = t.property(name).ok_or(Error::InvalidAnimation(self.id))?;
			let v = e
				.eval(
					scene,
					time,
					time - self.start,
					track,
					d,
					name.bytes()
						.fold(self.id, |s, b| s.wrapping_mul(257).wrapping_add(b as u64)),
					false,
				)
				.ok_or(Error::InvalidAnimation(self.id))?;
			*track = KeyframeTrack::default();
			track.set_key(quercus_node::keyframe::Keyframe {
				time: time - self.start,
				value: NodeValue::Float(v),
				interpolation: quercus_node::keyframe::Interpolation::Hold,
				bezier_in: (0., 0.),
				bezier_out: (0., 0.),
			});
		}
		self.at(time, &t)
	}
}
