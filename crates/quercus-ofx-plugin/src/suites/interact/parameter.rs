//! Per-parameter controls use the same event dispatch as viewer overlays.
use super::*;
use crate::param::{self, ParamInstance};

thread_local! {
	static EVENT:std::cell::Cell<Option<(usize,f64)>>=const {std::cell::Cell::new(None)};
}

struct EventScope(Option<(usize, f64)>);
impl Drop for EventScope {
	fn drop(&mut self) {
		EVENT.set(self.0);
	}
}

pub(crate) fn event_time(instance: &Instance) -> f64 {
	EVENT
		.get()
		.filter(|(owner, _)| *owner == std::ptr::from_ref(instance) as usize)
		.map_or(0., |(_, time)| time)
}

fn dimensions(p: &ParamInstance, requested: Option<(f64, f64)>) -> Option<(f64, f64)> {
	let positive = |key: &str, index| match p.props.get(key, index) {
		Some(Value::Int(n)) if n > 0 => n as f64,
		Some(Value::Double(n)) if n.is_finite() && n > 0. => n,
		_ => 10.,
	};
	let min = (
		positive(param::P_INTERACT_MIN_SIZE, 0),
		positive(param::P_INTERACT_MIN_SIZE, 1),
	);
	let (w, h) = requested.unwrap_or_else(|| {
		(
			positive(param::P_INTERACT_PREF_SIZE, 0),
			positive(param::P_INTERACT_PREF_SIZE, 1),
		)
	});
	if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. {
		return None;
	}
	let (w, h) = match p.props.get(param::P_INTERACT_ASPECT, 0) {
		Some(Value::Double(a)) if a.is_finite() && a > 0. => {
			let height = h.min(w / a).max(min.1).max(min.0 / a);
			(height * a, height)
		}
		_ => (w.max(min.0), h.max(min.1)),
	};
	(w >= 1. && h >= 1. && w <= i32::MAX as f64 && h <= i32::MAX as f64).then_some((w, h))
}

fn set_size(p: &ParamInstance, size: (f64, f64)) {
	p.props.define(
		param::P_INTERACT_SIZE,
		vec![Value::Double(size.0), Value::Double(size.1)],
	);
}

impl RefBox<Instance> {
	/// Open a custom control for a parameter. Returns None for an ordinary
	/// parameter, duplicate open, or failed plugin initialization.
	pub fn new_parameter_interact(self: &Arc<Self>, name: &str) -> Option<Arc<Interact>> {
		let instance = &self.value;
		let p = instance.params.find(name)?;
		let Value::Pointer(ptr) = p.def.props.get(param::P_INTERACT_V1, 0)? else {
			return None;
		};
		if ptr.is_null() {
			return None;
		}
		let size = dimensions(p, None)?;
		// SAFETY: OpenFX defines the descriptor's InteractV1 pointer as an
		// OfxPluginEntryPoint. The owning Plugin retains the library.
		let entry = unsafe { std::mem::transmute::<*mut c_void, EntryPoint>(ptr) };
		let handle = tag::make(&instance.props as *const PropertySet, tag::INSTANCE);
		let mut control = Interact::new(
			instance.plugin.clone(),
			entry,
			handle,
			Some(Arc::downgrade(self)),
		);
		Arc::get_mut(&mut control)?.parameter = Some(name.into());
		control.props.set_one(
			param::PROP_NAME,
			Value::String(std::ffi::CString::new(name).ok()?),
		);
		control
			.props
			.set_one(crate::host::PROP_EFFECT_INSTANCE, Value::Pointer(handle));
		{
			let _lock = param::lock_instance_action(instance, false).ok()?;
			let mut slot = p.control.lock().unwrap_or_else(|e| e.into_inner());
			if slot.is_some() || instance.destroyed.load(Ordering::Acquire) {
				return None;
			}
			set_size(p, size);
			*slot = Some(control.clone());
		}
		if !matches!(control.describe(), status::OK | status::REPLY_DEFAULT)
			|| !matches!(
				control.create_instance(),
				status::OK | status::REPLY_DEFAULT
			) {
			control.destroy();
			return None;
		}
		Some(control)
	}
}

impl Interact {
	/// Current parameter viewport in screen pixels. Overlays have no parameter size.
	pub fn parameter_size(&self) -> Option<(f64, f64)> {
		let owner = self.owner.as_ref()?.upgrade()?;
		let p = owner.value.params.find(self.parameter.as_deref()?)?;
		if self.destroyed.load(Ordering::Acquire) {
			return None;
		}
		read_double2(&p.props, param::P_INTERACT_SIZE)
	}

	pub(super) fn controlled_action(
		&self,
		instance: &Instance,
		action: &str,
		args: &PropertySet,
		out: &PropertySet,
	) -> i32 {
		use crate::host::*;
		let lock = if action == ACTION_INTERACT_DRAW {
			param::try_control_action(instance)
		} else {
			param::lock_instance_action(instance, false)
		};
		let Ok(_guard) = lock else {
			return status::FAILED;
		};
		if self.destroyed.load(Ordering::Acquire)
			|| (!self.created.load(Ordering::Acquire) && action != ACTION_DESCRIBE)
		{
			return status::ERR_BAD_HANDLE;
		}
		let name = self.parameter.as_deref().unwrap_or(&instance.context);
		let parameter = if self.parameter.is_some() {
			let Some(p) = instance.params.find(name) else {
				return status::ERR_BAD_HANDLE;
			};
			Some(p)
		} else {
			None
		};
		let invalid = || {
			if parameter.is_none()
				|| matches!(action, ACTION_INTERACT_PEN_UP | ACTION_INTERACT_LOSE_FOCUS)
			{
				self.end_drag(instance);
			}
			status::ERR_VALUE
		};
		let rate = match instance.props.get(PROP_FRAME_RATE, 0) {
			Some(Value::Double(v)) => v,
			_ => instance.creation_project.frame_rate,
		};
		let Ok(_clock) = crate::suites::FrameClock::enter(rate) else {
			return invalid();
		};
		let _event = if let Some(Value::Double(t)) = args.get(PROP_TIME, 0) {
			if !t.is_finite() || !crate::suites::frame_time(t).is_finite() {
				return invalid();
			}
			args.set_one(PROP_TIME, Value::Double(crate::suites::frame_time(t)));
			Some(EventScope(
				EVENT.replace(Some((std::ptr::from_ref(instance) as usize, t))),
			))
		} else {
			None
		};
		if action == ACTION_INTERACT_DRAW {
			let Some(size) = read_double2(args, PROP_INTERACT_VIEWPORT_SIZE) else {
				return invalid();
			};
			let Some((x, y)) = read_double2(args, PROP_INTERACT_PIXEL_SCALE) else {
				return invalid();
			};
			if !x.is_finite() || !y.is_finite() || x <= 0. || y <= 0. {
				return invalid();
			}
			if let Some(p) = parameter {
				set_size(p, size);
			} else {
				if x < 1e-6
					|| y < 1e-6
					|| size.0 < x
					|| size.1 < y
					|| !size.0.is_finite()
					|| !size.1.is_finite()
					|| size.0 <= 0.
					|| size.1 <= 0.
				{
					return invalid();
				}
				args.define(
					PROP_INTERACT_PIXEL_SCALE,
					vec![Value::Double(x.recip()), Value::Double(y.recip())],
				);
				if let Some(Value::Pointer(ctx)) = args.get(PROP_INTERACT_DRAW_CONTEXT, 0) {
					crate::suites::draw::set_origin(
						ctx,
						read_double2(&instance.props, PROP_PROJECT_OFFSET).unwrap_or_default(),
					);
				}
			}
			self.sync_draw_properties(args);
		}
		if parameter.is_none() && action != ACTION_INTERACT_DRAW && action != ACTION_DESCRIBE {
			// Map the raw top-left viewport point under the same lock as Draw and render.
			let (w, h) = read_double2(&instance.props, PROP_PROJECT_SIZE).unwrap_or((1., 1.));
			let par = match instance.props.get(PROP_PROJECT_PAR, 0) {
				Some(Value::Double(v)) => v,
				_ => 1.,
			};
			let viewport = read_double2(&self.props, PROP_INTERACT_VIEWPORT_SIZE)
				.filter(|v| v.0 > 0. && v.1 > 0.);
			let (sx, sy) = viewport.map_or((par, 1.), |_| self.pixel_scale());
			let height = viewport.unwrap_or((w / par, h)).1;
			args.define(
				PROP_INTERACT_PIXEL_SCALE,
				vec![Value::Double(sx), Value::Double(sy)],
			);
			if let Some((x, y)) = read_double2(args, PROP_INTERACT_PEN_POSITION) {
				let (ox, oy) =
					read_double2(&instance.props, PROP_PROJECT_OFFSET).unwrap_or_default();
				let bottom = height - y;
				let (cx, cy) = (ox + x * sx, oy + bottom * sy);
				args.define(
					PROP_INTERACT_PEN_VIEWPORT_POSITION,
					vec![
						Value::Int(x.round() as i32),
						Value::Int(bottom.round() as i32),
					],
				);
				if !cx.is_finite() || !cy.is_finite() {
					return invalid();
				}
				args.define(
					PROP_INTERACT_PEN_POSITION,
					vec![Value::Double(cx), Value::Double(cy)],
				);
			}
		}
		if parameter.is_none()
			&& !self.drag.load(Ordering::Acquire)
			&& (action == ACTION_INTERACT_PEN_UP
				|| (action == ACTION_INTERACT_PEN_MOTION
					&& matches!(args.get(PROP_INTERACT_PEN_PRESSURE,0),Some(Value::Double(v)) if v>0.)))
		{
			return status::ERR_VALUE;
		}
		let down = action == ACTION_INTERACT_PEN_DOWN;
		let key = matches!(action, ACTION_INTERACT_KEY_DOWN | ACTION_INTERACT_KEY_UP);
		if down && self.drag.swap(true, Ordering::AcqRel) {
			if parameter.is_none() {
				self.end_drag(instance);
			}
			return status::FAILED;
		}
		if down || key {
			instance.edit_begin_with_label(Some(name));
		}
		let result = self.dispatch(action, args, out);
		if key {
			instance.edit_end();
		}
		if (down && result != status::OK)
			|| matches!(action, ACTION_INTERACT_PEN_UP | ACTION_INTERACT_LOSE_FOCUS)
			|| !matches!(result, status::OK | status::REPLY_DEFAULT)
		{
			self.end_drag(instance);
		}
		result
	}

	pub(super) fn end_drag(&self, instance: &Instance) {
		if self.drag.swap(false, Ordering::AcqRel) {
			instance.edit_end();
		}
	}

	pub(super) fn release_parameter(&self, instance: &Instance) {
		let Some(p) = self
			.parameter
			.as_deref()
			.and_then(|n| instance.params.find(n))
		else {
			return;
		};
		let mut slot = p.control.lock().unwrap_or_else(|e| e.into_inner());
		if slot.as_deref().is_some_and(|c| std::ptr::eq(c, self)) {
			*slot = None;
			set_size(p, (0., 0.));
		}
	}

	pub(super) fn viewport(&self, requested: (f64, f64)) -> Option<(f64, f64)> {
		let Some(name) = self.parameter.as_deref() else {
			return Some(requested);
		};
		let owner = self.owner.as_ref()?.upgrade()?;
		let (w, h) = dimensions(owner.value.params.find(name)?, Some(requested))?;
		// The caller owns the GL viewport. Never silently change its dimensions.
		((w - requested.0).abs() < 1e-6 && (h - requested.1).abs() < 1e-6).then_some(requested)
	}
}
