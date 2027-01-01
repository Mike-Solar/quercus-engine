//! ORC sees only generated straight-line numeric instructions. No user strings,
//! imports, pointer operations, indirect calls or project-supplied objects.
mod cache;
use super::Expr;
use libloading::Library;
use std::{
	collections::HashMap,
	ffi::{c_char, c_void},
	ptr::null_mut,
	sync::{Mutex, OnceLock},
};
type Ptr = *mut c_void;
type Kernel = unsafe extern "C" fn(f64, f64) -> f64;
fn ir(expr: &Expr) -> Option<String> {
	fn emit(e: &Expr, out: &mut String, n: &mut u32) -> Option<String> {
		*n += 1;
		if *n > 96 {
			return None;
		}
		match e {
			Expr::Value => Some("%value".into()),
			Expr::Time => Some("%time".into()),
			Expr::Constant(v) if v.is_finite() => Some(format!("0x{:016X}", v.to_bits())),
			Expr::Add(pair) | Expr::Mul(pair) | Expr::Div(pair) => {
				let id = *n;
				let a = emit(&pair[0], out, n)?;
				let b = emit(&pair[1], out, n)?;
				if matches!(e, Expr::Div(_)) {
					// The interpreter rejects nonfinite quotients even when used as a
					// denominator. Propagate NaN so the root falls back to exact error handling.
					out.push_str(&format!("  %q{id} = fdiv double {a}, {b}\n  %check{id} = fsub double %q{id}, %q{id}\n  %ok{id} = fcmp ord double %check{id}, 0.0\n  %v{id} = select i1 %ok{id}, double %q{id}, double 0x7FF8000000000000\n"));
				} else {
					let op = if matches!(e, Expr::Add(_)) {
						"fadd"
					} else {
						"fmul"
					};
					out.push_str(&format!("  %v{id} = {op} double {a}, {b}\n"));
				}
				Some(format!("%v{id}"))
			}
			_ => None,
		}
	}
	let mut out = String::from("define double @sample(double %time, double %value) {\n");
	let v = emit(expr, &mut out, &mut 0)?;
	out.push_str(&format!("  ret double {v}\n}}\n"));
	Some(out)
}

// Each entry owns the executable memory that backs its function pointer.
struct Code {
	_cache: Option<Box<cache::Cache>>,
	jit: Ptr,
	call: Kernel,
	dispose: unsafe extern "C" fn(Ptr) -> Ptr,
	consume: unsafe extern "C" fn(Ptr),
}
// SAFETY: materialization is complete before publication. Calls are pure and
// the cache lock excludes teardown. The LLVM library lives for the process.
unsafe impl Send for Code {}
// The JIT is never mutated after publication and the function is reentrant.
unsafe impl Sync for Code {}
impl Drop for Code {
	fn drop(&mut self) {
		unsafe {
			let err = (self.dispose)(self.jit);
			if !err.is_null() {
				(self.consume)(err);
			}
		}
	}
}
fn compile(body: &str) -> Option<Code> {
	static LLVM: OnceLock<Option<Library>> = OnceLock::new();
	// SAFETY: fixed system library paths, LLVM 23 C signatures. Resolve every
	// dependency before allocating anything. ORC takes ownership of added modules.
	unsafe {
		let lib = LLVM
			.get_or_init(|| {
				let l = Library::new("/usr/lib/libLLVM-23.so").ok()?;
				for suffix in ["TargetInfo", "Target", "TargetMC", "AsmPrinter"] {
					let name = format!(
						"LLVMInitialize{}{suffix}",
						if cfg!(target_arch = "aarch64") {
							"AArch64"
						} else {
							"X86"
						}
					);
					(l.get::<unsafe extern "C" fn()>(name.as_bytes()).ok()?)();
				}
				Some(l)
			})
			.as_ref()?;
		macro_rules! api {($name:ident,($($t:ty),*) -> $ret:ty)=>{*lib.get::<unsafe extern "C" fn($($t),*)->$ret>(stringify!($name).as_bytes()).ok()?}}
		let create = api!(LLVMOrcCreateLLJIT,(*mut Ptr,Ptr)->Ptr);
		let dispose = api!(LLVMOrcDisposeLLJIT,(Ptr)->Ptr);
		let consume = api!(LLVMConsumeError,(Ptr)->());
		let context = api!(LLVMContextCreate,()->Ptr);
		let get = api!(LLVMOrcCreateNewThreadSafeContextFromLLVMContext,(Ptr)->Ptr);
		let release = api!(LLVMOrcDisposeThreadSafeContext,(Ptr)->());
		let buffer = api!(LLVMCreateMemoryBufferWithMemoryRangeCopy,(*const c_char,usize,*const c_char)->Ptr);
		let parse = api!(LLVMParseIRInContext,(Ptr,Ptr,*mut Ptr,*mut *mut c_char)->i32);
		let module = api!(LLVMOrcCreateNewThreadSafeModule,(Ptr,Ptr)->Ptr);
		let dylib = api!(LLVMOrcLLJITGetMainJITDylib,(Ptr)->Ptr);
		let add = api!(LLVMOrcLLJITAddLLVMIRModule,(Ptr,Ptr,Ptr)->Ptr);
		let lookup = api!(LLVMOrcLLJITLookup,(Ptr,*mut u64,*const c_char)->Ptr);
		let feature_string = api!(LLVMGetHostCPUFeatures,()->*mut c_char);
		let dispose_string = api!(LLVMDisposeMessage,(*mut c_char)->());
		let start = api!(LLVMGetBufferStart,(Ptr)->*const c_char);
		let size = api!(LLVMGetBufferSize,(Ptr)->usize);
		let layer = api!(LLVMOrcLLJITGetObjTransformLayer,(Ptr)->Ptr);
		type Callback = unsafe extern "C" fn(Ptr, *mut Ptr) -> Ptr;
		let transform = api!(LLVMOrcObjectTransformLayerSetTransform,(Ptr,Callback,Ptr)->());
		let load = api!(LLVMOrcLLJITAddObjectFile,(Ptr,Ptr,Ptr)->Ptr);
		let features = feature_string();
		let cache = if features.is_null() {
			None
		} else {
			let c = cache::Cache::new(
				body,
				std::ffi::CStr::from_ptr(features).to_bytes(),
				start,
				size,
			);
			dispose_string(features);
			c
		};
		let check = |e: Ptr| {
			if e.is_null() {
				Some(())
			} else {
				consume(e);
				None
			}
		};
		let mut jit = null_mut();
		check(create(&mut jit, null_mut()))?;
		let mut code = Code {
			_cache: cache,
			jit,
			call: identity,
			dispose,
			consume,
		};
		if let Some(bytes) = code._cache.as_deref().and_then(cache::Cache::read) {
			let obj = buffer(bytes.as_ptr().cast(), bytes.len(), c"oak".as_ptr());
			check(load(jit, dylib(jit), obj))?;
			if std::env::var_os("OAK_DEBUG_HW").is_some() {
				eprintln!("[expressions] loaded ORC object");
			}
		} else {
			if let Some(c) = code._cache.as_deref_mut() {
				transform(layer(jit), cache::capture, std::ptr::from_mut(c).cast());
			}
			let raw = context();
			let ts = get(raw);
			let mut m = null_mut();
			let mem = buffer(body.as_ptr().cast(), body.len(), c"oak".as_ptr());
			if parse(raw, mem, &mut m, null_mut()) != 0 {
				release(ts);
				return None;
			}
			let shared = module(m, ts);
			release(ts);
			check(add(jit, dylib(jit), shared))?;
		}
		let mut addr = 0;
		check(lookup(jit, &mut addr, c"sample".as_ptr()))?;
		if addr == 0 {
			return None;
		}
		code.call = std::mem::transmute::<usize, Kernel>(addr as usize);
		Some(code)
	}
}
extern "C" fn identity(_: f64, v: f64) -> f64 {
	v
}
use std::sync::{Arc, Weak};
type Slot = OnceLock<Option<Code>>;
type Cache = HashMap<String, Weak<Slot>>;
pub(super) struct Prepared(Arc<Slot>);
impl Prepared {
	pub fn new(expr: &Expr) -> Option<Self> {
		if !matches!(expr, Expr::Add(_) | Expr::Mul(_) | Expr::Div(_)) {
			return None;
		}
		let key = ir(expr)?;
		static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
		let mut entries = CACHE.get_or_init(Default::default).lock().ok()?;
		if let Some(slot) = entries.get(&key).and_then(Weak::upgrade) {
			return Some(Self(slot));
		}
		entries.retain(|_, slot| slot.strong_count() > 0);
		if entries.len() >= 64 {
			return None;
		}
		type Job = (String, Weak<Slot>);
		static WORKER: OnceLock<Option<std::sync::mpsc::SyncSender<Job>>> = OnceLock::new();
		let worker = WORKER
			.get_or_init(|| {
				let (tx, rx) = std::sync::mpsc::sync_channel::<Job>(64);
				std::thread::Builder::new()
					.name("quercus-orc".into())
					.spawn(move || {
						for (key, slot) in rx {
							if let Some(slot) = slot.upgrade() {
								let _ = slot.set(compile(&key));
							}
						}
					})
					.ok()?;
				Some(tx)
			})
			.as_ref()?;
		let slot = Arc::new(Slot::new());
		worker.try_send((key.clone(), Arc::downgrade(&slot))).ok()?;
		entries.insert(key, Arc::downgrade(&slot));
		Some(Self(slot))
	}
	pub fn sample(&self, time: f64, value: f64) -> Option<f64> {
		let code = self.0.get()?.as_ref()?;
		// SAFETY: only @sample can be published. Its owner lives for this call.
		let v = unsafe { (code.call)(time, value) };
		v.is_finite().then_some(v)
	}
}
#[test]
fn scalar_native() {
	let expr = Expr::Add(Box::new([
		Expr::Value,
		Expr::Mul(Box::new([Expr::Time, Expr::Constant(-2.5)])),
	]));
	let Some(code) = compile(&ir(&expr).unwrap()) else {
		assert!(std::env::var_os("QUERCUS_REQUIRE_LLVM").is_none());
		return;
	};
	for i in -120..120 {
		let t = i as f64 / 30.;
		assert_eq!(unsafe { (code.call)(t, 11.) }, 11. + t * (-2.5));
	}
	assert!(ir(&Expr::Wiggle(1., 2.)).is_none());
}

#[test]
fn prepared_division() {
	let e = Expr::Div(Box::new([
		Expr::Value,
		Expr::Div(Box::new([Expr::Value, Expr::Time])),
	]));
	let a = Prepared::new(&e).unwrap();
	let b = Prepared::new(&e).unwrap();
	assert!(Arc::ptr_eq(&a.0, &b.0));
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	while a.0.get().is_none() && std::time::Instant::now() < deadline {
		std::thread::sleep(std::time::Duration::from_millis(5));
	}
	if a.0.get().is_some_and(Option::is_some) || std::env::var_os("QUERCUS_REQUIRE_LLVM").is_some()
	{
		assert_eq!(a.sample(2., 4.), Some(2.));
		assert_eq!(b.sample(0., 4.), None);
	}
}
