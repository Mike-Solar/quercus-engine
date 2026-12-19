//! Sidecars are staged next to the destination and published only on success.
use super::{Captions, Id};
use std::path::{Path, PathBuf};
use std::{fs, io};

#[derive(Clone, Debug, Default)]
pub struct Delivery {
	pub burn: Vec<Id>,
	pub sidecars: Vec<Id>,
	pub overwrite: Vec<PathBuf>,
}
impl Captions {
	pub fn delivery(&self) -> Delivery {
		Delivery {
			burn: self
				.tracks
				.iter()
				.filter(|t| t.visible)
				.map(|t| t.id)
				.collect(),
			..Default::default()
		}
	}
	/// Build an immutable delivery plane without editing timeline visibility.
	pub fn burn_plane(&self, d: &Delivery) -> Result<Self, String> {
		self.validate()?;
		if d.burn
			.iter()
			.chain(&d.sidecars)
			.any(|id| !self.tracks.iter().any(|t| t.id == *id))
		{
			return Err("Subtitle selection changed".into());
		}
		Ok(Self {
			tracks: self
				.tracks
				.iter()
				.filter(|t| d.burn.contains(&t.id))
				.cloned()
				.map(|mut t| {
					t.visible = true;
					t
				})
				.collect(),
		})
	}
	/// Enumerate output names without serializing cues outside the selected range.
	pub fn sidecar_paths(&self, d: &Delivery, path: &Path) -> Result<Vec<PathBuf>, String> {
		self.validate()?;
		let stem = path
			.file_stem()
			.and_then(|s| s.to_str())
			.ok_or("Invalid output path")?;
		Ok(self
			.tracks
			.iter()
			.enumerate()
			.filter(|(_, t)| d.sidecars.contains(&t.id))
			.map(|(i, t)| path.with_file_name(format!("{stem}.S{:02}.{}.srt", i + 1, t.language)))
			.collect())
	}
	/// The range is in seconds, start inclusive and end exclusive. Timestamps
	/// are relative to that start and rounded to nearest ms, half up.
	pub fn sidecars(
		&self,
		d: &Delivery,
		path: &Path,
		tb: (i64, i64),
		range: Option<((i32, i32), (i32, i32))>,
	) -> Result<Vec<(PathBuf, String)>, String> {
		self.burn_plane(d)?;
		let ((a, ad), (b, bd)) = range.unwrap_or(((0, 1), (i32::MAX, 1)));
		if a < 0
			|| ad <= 0
			|| bd <= 0
			|| a as i64 * bd as i64 >= b as i64 * ad as i64
			|| !(1..=i32::MAX as i64).contains(&tb.0)
			|| !(1..=i32::MAX as i64).contains(&tb.1)
		{
			return Err("Invalid delivery clock".into());
		}
		let (a, ad, b, bd) = (a as i128, ad as i128, b as i128, bd as i128);
		let den = tb.1 as i128;
		let ms = |n: i128, d: i128| (((n * ad - a * d) * 1000 + d * ad / 2) / (d * ad)) as i64;
		let names = self.sidecar_paths(d, path)?;
		let mut result = vec![];
		for (name, t) in names
			.into_iter()
			.zip(self.tracks.iter().filter(|t| d.sidecars.contains(&t.id)))
		{
			let mut data = String::new();
			let mut n = 0;
			for c in &t.cues {
				let start = c.start as i128 * tb.0 as i128;
				let end = c.end as i128 * tb.0 as i128;
				if end * ad <= a * den || start * bd >= b * den {
					continue;
				}
				let start = if start * ad <= a * den {
					0
				} else {
					ms(start, den)
				};
				let end = if end * bd >= b * den {
					ms(b, bd)
				} else {
					ms(end, den)
				};
				if end <= start
					|| end >= 3600000000000
					|| c.text.trim().is_empty()
					|| c.text.ends_with('\n')
					|| c.text.contains('\r')
					|| c.text
						.lines()
						.any(|l| l.trim().is_empty() || super::srt::range_like(l))
				{
					return Err(format!(
						"{}: cannot represent cue at frame {} in SRT",
						t.name, c.start
					));
				}
				n += 1;
				data.push_str(&format!(
					"{n}\n{} --> {}\n{}\n\n",
					stamp(start),
					stamp(end),
					c.text
				));
			}
			if n == 0 {
				return Err(format!("{}: no cues in export range", t.name));
			}
			result.push((name, data));
		}
		Ok(result)
	}
}
pub(super) fn stamp(t: i64) -> String {
	format!(
		"{:02}:{:02}:{:02},{:03}",
		t / 3600000,
		t / 60000 % 60,
		t / 1000 % 60,
		t % 1000
	)
}

pub struct StagedSidecars {
	dir: PathBuf,
	paths: Vec<PathBuf>,
	overwrite: Vec<PathBuf>,
}
impl Drop for StagedSidecars {
	fn drop(&mut self) {
		for i in 0..self.paths.len() {
			let _ = fs::remove_file(self.dir.join(i.to_string()));
		}
		let _ = fs::remove_dir(&self.dir);
	}
}
impl StagedSidecars {
	pub fn new(files: &[(PathBuf, String)], overwrite: Vec<PathBuf>) -> io::Result<Self> {
		let parent = files
			.first()
			.and_then(|p| p.0.parent())
			.ok_or(io::ErrorKind::InvalidInput)?;
		let dir = parent.join(format!(".oak-{}", Id::new_v4()));
		fs::create_dir(&dir)?;
		let mut stage = Self {
			dir,
			paths: vec![],
			overwrite,
		};
		for (i, (path, data)) in files.iter().enumerate() {
			if path.parent() != Some(parent) || stage.paths.contains(path) {
				return Err(io::ErrorKind::InvalidInput.into());
			}
			if path.try_exists()? && (!stage.overwrite.contains(path) || !path.is_file()) {
				return Err(io::Error::new(
					io::ErrorKind::AlreadyExists,
					path.display().to_string(),
				));
			}
			stage.paths.push(path.clone());
			fs::write(stage.dir.join(i.to_string()), data)?;
		}
		Ok(stage)
	}
	pub fn publish(self) -> io::Result<()> {
		let mut backups = vec![];
		let mut installed = vec![];
		let result = (|| {
			for (i, path) in self.paths.iter().enumerate() {
				if self.overwrite.contains(path) && path.try_exists()? {
					if !path.is_file() {
						return Err(io::ErrorKind::AlreadyExists.into());
					}
					let backup = self.dir.join(format!("{i}.bak"));
					fs::rename(path, &backup)?;
					backups.push((backup, path));
				}
				let staged = self.dir.join(i.to_string());
				match fs::hard_link(&staged, path) {
					Ok(()) => installed.push(path),
					Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
					Err(_) => {
						// On volumes without hard links, keep no-clobber semantics
						// and register the new file for rollback before copying.
						let mut input = fs::File::open(staged)?;
						let mut output = fs::File::create_new(path)?;
						installed.push(path);
						io::copy(&mut input, &mut output)?;
						output.sync_all()?;
					}
				}
			}
			Ok(())
		})();
		if result.is_err() {
			for path in installed {
				let _ = fs::remove_file(path);
			}
			for (backup, path) in backups {
				if !path.exists() {
					let _ = fs::rename(backup, path);
				}
			}
		} else {
			for (backup, _) in backups {
				let _ = fs::remove_file(backup);
			}
		}
		result
	}
}
#[test]
fn isolated_delivery() {
	use super::{parse_srt, Cue, Track};
	let mut doc = Captions::default();
	for _ in 0..3 {
		let mut t = Track::new("../title", "zh");
		t.cues.push(Cue::new(0, 24, "你好\nHello"));
		t.cues.push(Cue::new(24, 48, "B"));
		doc.tracks.push(t);
	}
	doc.tracks[1].visible = false;
	let mut d = doc.delivery();
	assert_eq!(d.burn.len(), 2);
	d.sidecars = doc.tracks.iter().map(|t| t.id).collect();
	let dir = std::env::temp_dir().join(Id::new_v4().to_string());
	fs::create_dir(&dir).unwrap();
	let files = doc
		.sidecars(&d, &dir.join("clip.mp4"), (1, 24), Some(((1, 2), (1, 1))))
		.unwrap();
	let out = dir.join("title.mp4");
	assert!(doc
		.sidecars(&d, &out, (1, 24), Some(((2, 1), (3, 1))))
		.is_err());
	let mut test = doc.clone();
	test.tracks[0].cues[0].start = 12;
	assert!(test.sidecars(&d, &out, (1001, 24000), None).unwrap()[0]
		.1
		.contains("00:00:00,501"));
	test.tracks[0].cues = vec![Cue::new(49, 80, "Hi")];
	assert!(test
		.sidecars(&d, &out, (1, 48), Some(((4, 48), (2, 1))))
		.unwrap()[0]
		.1
		.contains("00:00:00,938"));
	assert_eq!(files.len(), 3);
	assert_ne!(files[0].0, files[1].0);
	drop(StagedSidecars::new(&files, vec![]).unwrap());
	assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
	let staged = StagedSidecars::new(&files, vec![]).unwrap();
	fs::write(&files[1].0, "old").unwrap();
	assert!(staged.publish().is_err());
	assert!(!files[0].0.exists());
	assert!(StagedSidecars::new(&files, vec![]).is_err());
	assert_eq!(fs::read_to_string(&files[1].0).unwrap(), "old");
	let stage = StagedSidecars::new(&files, vec![files[1].0.clone()]).unwrap();
	fs::write(&files[2].0, "concurrent").unwrap();
	assert!(stage.publish().is_err());
	assert_eq!(fs::read_to_string(&files[2].0).unwrap(), "concurrent");
	assert_eq!(fs::read_to_string(&files[1].0).unwrap(), "old");
	fs::remove_file(&files[2].0).unwrap();
	StagedSidecars::new(&files, vec![files[1].0.clone()])
		.unwrap()
		.publish()
		.unwrap();
	for (p, _) in files {
		let cues = parse_srt(&fs::read(p).unwrap(), (1, 24), 0).unwrap();
		assert_eq!(cues.len(), 1);
		assert_eq!(
			(cues[0].start, cues[0].end, cues[0].text.as_str()),
			(0, 12, "你好\nHello")
		)
	}
	fs::remove_dir_all(dir).unwrap();
}
