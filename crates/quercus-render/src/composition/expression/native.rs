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
			Expr::Add(pair) | Expr::Mul(pair) => {
				let id = *n;
				let a = emit(&pair[0], out, n)?;
				let b = emit(&pair[1], out, n)?;
				let op = if matches!(e, Expr::Add(_)) {
					"fadd"
				} else {
					"fmul"
				};
				out.push_str(&format!("  %v{id} = {op} double {a}, {b}\n"));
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
type Cache = HashMap<String, Option<Code>>;
pub(super) fn evaluate(expr: &Expr, time: f64, value: f64) -> Option<f64> {
	static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
	if !matches!(expr, Expr::Add(_) | Expr::Mul(_)) {
		return None;
	}
	let key = ir(expr)?;
	let cache = CACHE.get_or_init(Default::default);
	let mut entries = cache.try_lock().ok()?;
	if let Some(entry) = entries.get(&key) {
		// SAFETY: exact signature of sample, owner retained throughout the call.
		return entry.as_ref().map(|c| unsafe { (c.call)(time, value) });
	}
	if entries.len() >= 64 {
		return None;
	}
	entries.insert(key.clone(), None);
	drop(entries);
	static WORKER: OnceLock<Option<std::sync::mpsc::SyncSender<String>>> = OnceLock::new();
	let worker = WORKER
		.get_or_init(|| {
			let (tx, rx) = std::sync::mpsc::sync_channel::<String>(64);
			std::thread::Builder::new()
				.name("quercus-orc".into())
				.spawn(move || {
					for key in rx {
						let result = compile(&key);
						if let Ok(mut map) = cache.lock() {
							map.insert(key, result);
						}
					}
				})
				.ok()?;
			Some(tx)
		})
		.as_ref()?;
	let _ = worker.try_send(key);
	None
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
