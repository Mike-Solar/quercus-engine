// Quercus Video Editor - Non-Linear Video Editor
// Copyright (C) 2026 Quercus Team
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.

//! Pin stateful OFX spans to the calling task. Other frames use normal tickets.
//! The graph executor runs synchronously on this thread. An unplanned worker
//! ticket cannot join a span, even when it references the same node.
use crate::{
	handle::RefBox,
	instance::{Instance, OfxRangeD},
	node_factory, render_driver,
};
use quercus_core::{
	cancelatom::CancelAtom,
	error::{Error, Result},
	Rational,
};
use quercus_node::{
	block::{
		transition_input, AdjustmentBlockBehavior, ClipBlockBehavior, TransitionBlockBehavior,
	},
	id::NodeId,
	node::ENABLED_INPUT,
	nodes::plugin::PluginNode,
	project::Project,
	sequence::SequenceBehavior,
	track::{TrackBehavior, TrackListBehavior, TrackType},
	value::NodeValue,
};
use std::{
	cell::RefCell,
	rc::Rc,
	sync::{Arc, Condvar, Mutex},
	time::Duration,
};

#[derive(Clone, Copy)]
struct Span {
	id: u64,
	start: Rational,
	end: Rational,
}

/// Required sequential effects on enabled video clips of one viewer.
pub struct Plan {
	spans: Vec<Span>,
	step: Rational,
}
impl Plan {
	/// Collect enabled effects for a viewer or one track.
	pub fn scan(p: &Project, viewer: NodeId, track: Option<NodeId>) -> Self {
		let mut plan = Self {
			spans: Vec::new(),
			step: Rational::new(1, 24),
		};
		let g = &p.graph;
		let any = |n| g.get(n)?.behavior.as_any();
		let Some(seq) = any(viewer).and_then(|a| a.downcast_ref::<SequenceBehavior>()) else {
			return plan;
		};
		if let Some(params) = seq.video_params.first() {
			let (n, d) = (
				params.frame_rate.denominator(),
				params.frame_rate.numerator(),
			);
			if n > 0 && d > 0 {
				plan.step = Rational::new(n as i64, d as i64);
			}
		}
		for list in seq
			.track_lists
			.iter()
			.filter_map(|&n| any(n)?.downcast_ref::<TrackListBehavior>())
			.filter(|l| l.kind == TrackType::Video)
		{
			for &tid in &list.tracks {
				if track.is_some_and(|t| t != tid) {
					continue;
				}
				let Some(t) = any(tid).and_then(|a| a.downcast_ref::<TrackBehavior>()) else {
					continue;
				};
				if t.muted {
					continue;
				}
				// Both sides of a crossfade are sampled for its entire duration,
				// including the handles outside each clip's visible bounds.
				let mut handles = std::collections::HashMap::new();
				for &id in &t.blocks {
					let Some(tr) =
						any(id).and_then(|a| a.downcast_ref::<TransitionBlockBehavior>())
					else {
						continue;
					};
					if !tr.core.enabled {
						continue;
					}
					for side in [transition_input::IN_BLOCK, transition_input::OUT_BLOCK] {
						if let Some(block) = g.connected_output(id, side, -1) {
							let range = handles
								.entry(block)
								.or_insert((tr.core.in_(), tr.core.out()));
							range.0 = range.0.min(tr.core.in_());
							range.1 = range.1.max(tr.core.out());
						}
					}
				}
				for &block in &t.blocks {
					let Some(b) = any(block) else { continue };
					let Some(c) = b
						.downcast_ref::<ClipBlockBehavior>()
						.map(|v| &v.core)
						.or_else(|| b.downcast_ref::<AdjustmentBlockBehavior>().map(|v| &v.core))
					else {
						continue;
					};
					if !c.enabled {
						continue;
					}
					let mut current = block;
					let mut seen = Vec::new();
					while let Some(entry) = g.get(current) {
						if seen.contains(&current) {
							break;
						}
						seen.push(current);
						if let Some(plugin) =
							any(current).and_then(|a| a.downcast_ref::<PluginNode>())
						{
							let id = plugin.instance_handle().0;
							if matches!(
								entry.core.standard_value(ENABLED_INPUT, -1),
								NodeValue::Boolean(true)
							) && node_factory::instance_from_id(id)
								.is_some_and(|i| i.value.requires_order())
							{
								plan.spans.push(Span {
									id,
									start: handles
										.get(&block)
										.map_or(c.in_(), |r| r.0.min(c.in_())),
									end: handles.get(&block).map_or(c.out(), |r| r.1.max(c.out())),
								});
							}
						}
						if entry.core.effect_input.is_empty() {
							break;
						}
						let Some(up) = g.connected_output(current, &entry.core.effect_input, -1)
						else {
							break;
						};
						current = up;
					}
				}
			}
		}
		plan
	}
	/// Whether a time must stay on the task thread.
	pub fn contains(&self, time: Rational) -> bool {
		self.spans.iter().any(|s| s.start <= time && time < s.end)
	}
	/// Duration of one sequence frame.
	pub fn step(&self) -> Rational {
		self.step
	}
	/// Include overlapping prerequisites when warming a preview from the clip boundary.
	pub fn start(&self, mut time: Rational) -> Rational {
		loop {
			let next = self
				.spans
				.iter()
				.filter(|s| s.start <= time && time < s.end)
				.map(|s| s.start)
				.min()
				.unwrap_or(time);
			if next == time {
				return time;
			}
			time = next;
		}
	}
}

struct Active {
	id: u64,
	instance: Arc<RefBox<Instance>>,
	range: OfxRangeD,
	rate: f64,
}
// Reserve the entire set atomically before entering graph evaluation. Two
// overlapping jobs must never hold one instance while waiting for another.
static OWNERS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static RELEASED: Condvar = Condvar::new();
#[derive(Default)]
struct Lease(Vec<u64>);
impl Lease {
	fn acquire(
		&mut self,
		plan: &Plan,
		start: Rational,
		stop: Rational,
		cancel: &CancelAtom,
	) -> Result<()> {
		if !self.0.is_empty() {
			return Ok(());
		}
		let ids: Vec<_> = plan
			.spans
			.iter()
			.filter(|s| s.start < stop && start < s.end)
			.map(|s| s.id)
			.collect();
		let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
		while ids.iter().any(|id| owners.contains(id)) {
			if cancel.is_cancelled() {
				return Err(Error::Failed("Ordered render cancelled".into()));
			}
			owners = RELEASED
				.wait_timeout(owners, Duration::from_millis(10))
				.unwrap_or_else(|e| e.into_inner())
				.0;
		}
		owners.extend_from_slice(&ids);
		self.0 = ids;
		Ok(())
	}
}
impl Drop for Lease {
	fn drop(&mut self) {
		if !self.0.is_empty() {
			OWNERS
				.lock()
				.unwrap_or_else(|e| e.into_inner())
				.retain(|id| !self.0.contains(id));
			RELEASED.notify_all();
		}
	}
}
struct State {
	lease: Lease,
	plan: Plan,
	active: Vec<Active>,
	time: Rational,
	stop: Rational,
	cancel: Arc<CancelAtom>,
}
thread_local! {
 static CURRENT:RefCell<Option<Rc<RefCell<State>>>>=const {RefCell::new(None)};
}
pub(crate) fn cancelled() -> bool {
	CURRENT.with_borrow(|r| r.as_ref().is_some_and(|s| s.borrow().cancel.is_cancelled()))
}

/// An ordered job stays on one task thread and owns all its begin/end pairs.
pub struct Run(Rc<RefCell<State>>);
impl Run {
	/// Create an ordered job with an exclusive end time.
	pub fn new(plan: Plan, stop: Rational, cancel: Arc<CancelAtom>) -> Self {
		Self(Rc::new(RefCell::new(State {
			plan,
			lease: Lease::default(),
			active: Vec::new(),
			time: stop,
			stop,
			cancel,
		})))
	}
	/// Whether a time must stay on the task thread.
	pub fn contains(&self, t: Rational) -> bool {
		self.0.borrow().plan.contains(t)
	}
	/// Evaluate one frame on this thread, honouring cancellation.
	pub fn frame<T>(&self, time: Rational, render: impl FnOnce() -> Result<T>) -> Result<T> {
		if self.0.borrow().cancel.is_cancelled() {
			return Err(Error::Failed("Ordered render cancelled".into()));
		}
		if CURRENT.with_borrow(Option::is_some) {
			return Err(Error::State);
		}
		{
			let mut state = self.0.borrow_mut();
			let State {
				plan,
				lease,
				stop,
				cancel,
				..
			} = &mut *state;
			lease.acquire(plan, time, *stop, cancel)?;
			state.time = time;
		}
		CURRENT.set(Some(self.0.clone()));
		struct Reset;
		impl Drop for Reset {
			fn drop(&mut self) {
				CURRENT.take();
			}
		}
		let _reset = Reset;
		let result = quercus_render::eval::ordered_frame(render);
		if cancelled() {
			return Err(Error::Failed("Ordered render cancelled".into()));
		}
		result
	}
	/// Complete all brackets, including after a failed or cancelled frame.
	pub fn finish(&self) -> Result<()> {
		let mut result = Ok(());
		let active = std::mem::take(&mut self.0.borrow_mut().active);
		for a in active.into_iter().rev() {
			let inst = &a.instance.value;
			let end = || {
				let _lock =
					crate::param::lock_instance_action(inst, true).map_err(|_| Error::State)?;
				let _clock =
					crate::suites::FrameClock::enter(a.rate).map_err(|_| Error::Invalid)?;
				render_driver::end_sequence_locked(inst, a.range)
					.map_err(|e| Error::Failed(format!("OFX end sequence failed: {e}")))
			};
			result = result.and(end());
		}
		self.0.borrow_mut().lease = Lease::default();
		result
	}
}
impl Drop for Run {
	fn drop(&mut self) {
		let _ = self.finish();
	}
}

/// Called only while holding the instance action lock and frame clock.
pub(crate) fn execute(
	id: u64,
	inst: &Arc<RefBox<Instance>>,
	job: &render_driver::RenderJob,
) -> Result<quercus_core::texture::Texture> {
	let Some(run) = CURRENT.with_borrow(Clone::clone) else {
		return Err(Error::Failed(
			"Sequential OFX needs an ordered render task".into(),
		));
	};
	if cancelled() {
		return Err(Error::Failed("Ordered render cancelled".into()));
	}
	let rate = job.project.sanitized().frame_rate;
	let new_range = {
		let state = run.borrow();
		let span = state
			.plan
			.spans
			.iter()
			.find(|s| s.id == id && s.start <= state.time && state.time < s.end)
			.ok_or_else(|| Error::Failed("Unplanned sequential OFX request".into()))?;
		if state.active.iter().any(|a| a.id == id) {
			None
		} else {
			let frames = ((span.end.min(state.stop) - state.time).to_f64() * rate - 1e-8)
				.ceil()
				.max(1.);
			Some(OfxRangeD {
				min: job.time,
				max: job.time + (frames - 1.) / rate,
			})
		}
	};
	if let Some(range) = new_range {
		if inst.value.ordered_sequence() {
			return Err(Error::Failed(
				"Sequential OFX effect is busy. Retry after the active render finishes.".into(),
			));
		}
		render_driver::begin_sequence_locked(&inst.value, range, job.renderer.clone())
			.map_err(|e| Error::Failed(format!("OFX begin sequence failed: {e}")))?;
		run.borrow_mut().active.push(Active {
			id,
			instance: inst.clone(),
			range,
			rate,
		});
	}
	render_driver::render_frame_locked(&inst.value, job)
		.map(|v| v.0)
		.map_err(|e| Error::Failed(format!("Sequential OFX frame failed: {e}")))
}
