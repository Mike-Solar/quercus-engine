# OpenFX ABI Conformance Audit

This document records the differences between the OpenFX 1.5.1 specification and the OFX host implemented by `crates/quercus-ofx-plugin`. It covers the binary interface (suite tables and entry-point signatures), the plug-in load protocol, and the string constants that cross the host/plugin boundary. It is an audit record, not a design document; the fixes listed here are proposals.

**Status (2026-11-30).** All findings are fixed. Source line numbers were captured at revision `b402df72`; the fixes shifted some of them. Functional (non-ABI) coverage is tracked separately in [ofx-host-coverage.md](ofx-host-coverage.md).

| Item | Value |
| --- | --- |
| Audit date | 2026-11-28 |
| Engine revision | `b402df72` (workspace `0.7.2`) |
| Specification | *OpenFX, Release 1.5.1*, readthedocs PDF built 2026-11-11, 723 PDF pages (`sha256 41c84e6b…1846c017`) |
| Vendored headers | `crates/quercus-ofx-plugin/ofx/*.h` (OFX 1.5-era: `ofxDrawSuite.h`, `StrChoice`, `ChoiceOrder`, Metal/CUDA properties) |
| Reference plugin framework | OpenFX Support library (`ofxs`) as vendored by OpenColorIO under `.cache/ocio-src/OpenColorIO/vendor/openfx/Support/` (verification reference only; not part of the build) |
| Assumed targets | 64-bit LP64/LLP64 (`size_t == usize` is 8 bytes) |

## 1. Method

1. Text was extracted from the PDF and the suite reference (§1.18), action/property reference (§1.21), property catalog (§1.19) and release notes (§3.3) were read in full.
2. Every `Ofx*SuiteV1/V2` struct in `crates/quercus-ofx-plugin/src/suites/` was compared field by field against the matching `typedef struct` in `ofx/*.h`, and every member prototype was compared for arity and argument types.
3. Each suite entry point was checked against the call sites in `ofxs` to confirm how a spec-conforming plug-in actually invokes it (this is how ABI-1 and ABI-2 were confirmed as real rather than theoretical).
4. Status codes, POD layouts, suite names/versions and the string constants used on the boundary were diffed against the 1.5.1 property catalog and the vendored headers.

Severities used below:

- **S1 (critical)** — a spec-conforming plug-in can hit undefined behavior (out-of-bounds read, write through garbage pointer, or a call through a mismatched prototype).
- **S2 (high)** — the plug-in loses a feature or gets a wrong result, or a required bootstrap step is missing.
- **S3 (low)** — a name or value differs from the specification; impact is limited because the value is unused or has a matching fallback.

## 2. Findings summary

| ID | Severity | Area | Impact | Status |
| --- | --- | --- | --- | --- |
| ABI-1 | S1 | `OfxMultiThreadSuiteV1::multiThreadIsSpawnedThread` | Wrong signature; host writes through garbage pointer when a plug-in calls it with no arguments | Done |
| ABI-2 | S1 | `OfxMessageSuiteV2` | Table has 1 of 3 members; `message` modelled as `va_list`; V2 table read out of bounds, V2 messaging unusable | Done |
| ABI-3 | S2 | `OfxImageEffectSuiteV1::imageMemoryAlloc` | `size_t` replaced by `int`; buffers ≥ 2 GiB are truncated or rejected | Done |
| BOOT-1 | S2 | Plug-in loading | `OfxSetHost` is never called; 1.5-era plugins/bundles are misloaded or not skipped | Done |
| SEM-1 | S2 | `kOfxImageEffectActionIsIdentity` out-args | Uses a non-existent property instead of `kOfxPropName`; identity pass-through never engages | Done |
| ACT-1 | S3 | `load`/`describe` arguments | Empty property sets passed where the spec requires NULL | Done |
| ACT-2 | S3 | Interact creation | Extra non-standard `OfxActionNewInteract` call before `DescribeInteract` | Done |
| VAL-1 | S2 | `kOfxImageEffectPropPreMultiplication` on GL texture handles | Invalid enum token; `ofxs` throws when constructing a texture → GL path fails | Done |
| VAL-2 | S3 | Host `kOfxPropType` | Reports `OfxTypeHost` instead of `OfxTypeImageEffectHost` | Done |
| VAL-3 | S3 | Clip descriptor `kOfxImageClipPropFieldExtraction` default | Reports `OfxImageFieldDoubled` instead of `OfxFieldDoubled` | Done |
| VAL-4 | S3 | Host render-thread-safety property | Property name does not exist in the specification; value is never read | Done |
| VAL-5 | S3 | `kOfxImageEffectHostPropNativeOrigin` value | Value does not match the header/spec constant; `ofxs` falls back to its default | Done |
| VAL-6 | S3 | Choice parameter properties | Defines `OfxParamPropChoiceLabelOption`, which does not exist | Done |
| VAL-7 | S3 | GL texture `format` argument | Private `OfxImageEffectGLFormat*` names; `format` is interpreted as components, spec describes a pixel format | Done |
| VAL-8 | S3 | `kOfxPropAPIVersion` | Host reports 1.4 while exposing 1.5-only features | Done |
| VAL-9 | S3 | `kOfxInteractPropViewport` | Writes a property removed in OFX 1.4 (host extension, unused) | Done |

## 3. Binary interface

### ABI-1 — `multiThreadIsSpawnedThread` has the wrong signature (S1)(Done)

**Specification.** `OfxMultiThreadSuiteV1::multiThreadIsSpawnedThread` takes no arguments and returns `int` (§1.18.8; `ofx/ofxMultiThread.h:102`):

```c
int (*multiThreadIsSpawnedThread)(void);
```

**Implementation.** The table declares an out-parameter and writes `0`/`1` through it (`src/suites/multithread.rs:61`, `src/suites/multithread.rs:183`):

```rust
pub is_spawned: unsafe extern "C" fn(*mut c_int) -> c_int,
```

**Why this is not theoretical.** `ofxs` calls the entry point with no arguments (`Support/Library/ofxsMultiThread.cpp:93-99`):

```cpp
bool isSpawnedThread(void) {
  if(OFX::Private::gThreadSuite){
      int v = OFX::Private::gThreadSuite->multiThreadIsSpawnedThread();
      return v != 0;
  }
  ...
}
```

The host function reads the first argument register as an `int *` and writes through it. For a plug-in built with the OFX headers this is a wild write, not a status-code difference.

The in-crate tests call the table directly with `&mut spawned` (`src/suites/multithread.rs:419`, `src/suites/multithread.rs:433`, `tests/suites_test.rs:771`), so they encode the wrong ABI and must be updated together with the fix.

**Fix.**

```rust
pub is_spawned: unsafe extern "C" fn() -> c_int,

unsafe extern "C" fn multi_thread_is_spawned() -> c_int {
    panic::catch_unwind(|| THREAD_INDEX.with(|t| t.get().is_some()) as c_int)
        .unwrap_or(0)
}
```

Update the three test call sites to call it with no arguments.

### ABI-2 — `OfxMessageSuiteV2` table layout and `message` signature (S1)(Done)

**Specification.** V2 has three members; both message entry points are C-variadic (§1.18.11; `ofx/ofxMessage.h:98-161`):

```c
typedef struct OfxMessageSuiteV2 {
  OfxStatus (*message)(void *handle, const char *messageType, const char *messageId,
                       const char *format, ...);
  OfxStatus (*setPersistentMessage)(void *handle, const char *messageType,
                                    const char *messageId, const char *format, ...);
  OfxStatus (*clearPersistentMessage)(void *handle);
} OfxMessageSuiteV2;
```

**Implementation.** `MessageSuiteV2` has a single field and models the variadic tail as a `va_list` pointer (`src/suites/message.rs:212`), fed by a C shim that takes a `va_list` (`cbits/ofx_message_shim.c:67`, `src/suites/message.rs:233`). The table returned by `fetchSuite("OfxMessageSuite", 2)` is that one-entry struct (`src/suites/message.rs:251`).

**Impact.**

- `ofxs` fetches the V2 suite at load (`ofxsImageEffect.cpp:1934`) and sets `supportsMessageSuiteV2 = gMessageSuiteV2 != NULL` (`ofxsImageEffect.cpp:1947`). When the plug-in calls `setPersistentMessage` / `clearPersistentMessage`, `ofxs` dispatches through that pointer (`ofxsImageEffect.cpp:1350-1362`). Those are at offsets 8 and 16 of a table that is one pointer wide: an out-of-bounds read of the `OnceLock` allocation. The call target is whatever memory follows; in practice it is usually zero, which turns into a "host is missing a suite" exception rather than a crash, but the read itself is undefined.
- A plug-in that calls V2 `message` directly passes varargs to a function whose fifth parameter is `*mut c_void`. The callee hands that value to `vsnprintf` as a `va_list`; on x86-64 the first variadic argument (e.g. an `int`) becomes the `va_list` pointer. This corrupts or crashes.

**Fix.** Make the struct match the header and route both variadic entries through the C shim:

```rust
#[repr(C)]
pub struct MessageSuiteV2 {
    pub message: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char,
                                      *const c_char, ...) -> c_int,
    pub set_persistent_message: unsafe extern "C" fn(*mut c_void, *const c_char,
                                                     *const c_char, *const c_char, ...) -> c_int,
    pub clear_persistent_message: unsafe extern "C" fn(*mut c_void) -> c_int,
}
```

`ofx_message_shim_v2` should have the same variadic prototype as `ofx_message_shim_v1` (both forward to the existing `forward()`), and a new `ofx_message_set_persistent_shim` should be added for `setPersistentMessage`. `clearPersistentMessage` can be a plain `extern "C"` function. Persistent-message storage is currently only a per-instance counter (`src/suites/message.rs:49-100`); the shim needs a real text store keyed by handle to implement the spec contract, otherwise it can at least store the formatted string and expose it through the existing counter/inspector path.

Update the table-shape test (`src/suites/message.rs:336-345`) to assert three distinct non-null entries.

### ABI-3 — `imageMemoryAlloc` uses `int` where the ABI says `size_t` (S2)(Done)

**Specification.** `OfxStatus (*imageMemoryAlloc)(OfxImageEffectHandle instanceHandle, size_t nBytes, OfxImageMemoryHandle *memoryHandle)` (§1.18.2; `ofx/ofxImageEffect.h:1665-1667`).

**Implementation.** The field and the implementation both use `c_int` (`src/suites/image_effect.rs:81`, `src/suites/image_effect.rs:543`), and the implementation does `byte_size as usize` (`src/suites/image_effect.rs:552`).

**Impact.** On 64-bit targets the host reads only the low 32 bits of the caller's `size_t`. `ofxs` passes the requested size straight through from `ImageMemory::ImageMemory` (`ofxsImageEffect.cpp:1773`). Requests between 2 GiB and 4 GiB become negative and, after `as usize`, sign-extend to a huge value, so allocation fails; requests above 4 GiB are truncated modulo 2³². Normal HD/4K/8K RGBA float buffers are far below 2 GiB, which is why this has not surfaced, but the interface is wrong.

**Fix.** Use `usize` for both the table field and the implementation parameter. `OfxMemorySuiteV1` already does this (`src/suites/memory.rs:94`), with the correct note that `size_t == usize` on the supported targets; the image-memory entry point should follow the same convention.

## 4. Bootstrap and action protocol

### BOOT-1 — `OfxSetHost` is never called (S2)(Done)

**Specification.** The load sequence is (§1.2.2 and §1.2.5; `ofx/ofxCore.h:568-579`):

1. load the binary,
2. call `OfxSetHost` if the plug-in exports it,
3. call `OfxGetNumberOfPlugins`,
4. for each plug-in: `OfxGetPlugin`, check `pluginApi`/`apiVersion`, cache, then `OfxPlugin::setHost`.

`OfxSetHost` returns `kOfxStatFailed` to tell the host "skip this binary"; the specification also allows a plug-in to return 0 from `OfxGetNumberOfPlugins` when the host supports `OfxSetHost` (it defers plug-in enumeration until `OfxSetHost` has been seen).

**Implementation.** `PluginCache::collect_plugins` (`src/host.rs:1031-1046`) resolves `OfxGetNumberOfPlugins` and `OfxGetPlugin` and calls `get_no()` immediately. `OfxSetHost` is not resolved anywhere in the crate; only the per-plugin `setHost` is invoked (`src/host.rs:1119`).

**Impact.** A binary whose plug-ins only initialize from `OfxSetHost` (or that reject the host there) is either loaded incorrectly or not skipped as required. This is the one 1.5 addition in the load path and it affects new plug-ins specifically.

**Fix.** After `dlopen`, before `get_no()`:

```rust
if let Some(set_host) =
    dlsym_fn::<unsafe extern "C" fn(*const OfxHost) -> c_int>(handle, "OfxSetHost")
{
    if set_host(global_ofx_host()) != status::OK {
        return Vec::new(); // not for this host
    }
}
```

Keep the per-plugin `setHost` call; both are required.

### ACT-1 — `load`/`describe` receive empty property sets instead of NULL (S3)(Done)

`kOfxActionLoad` specifies that `handle`, `inArgs` and `outArgs` are all NULL; `kOfxActionDescribe` specifies NULL for `inArgs`/`outArgs`, with the descriptor as the handle (§1.21; `ofxCore.h:207-208`). The host passes the descriptor handle for describe (correct) but empty `PropertySet`s for the argument sets in both actions (`src/host.rs:1141-1152`). Plug-ins that test for NULL will take the non-NULL branch; in practice most ignore both. Low risk, but easy to align.

### ACT-2 — Non-standard `OfxActionNewInteract` (S3)(Done)

`Instance::new_interact` sends `"OfxActionNewInteract"` to the interact entry before the describe/create-instance sequence (`src/host.rs:380`, `src/instance.rs:1271`). The specification has no such action; the interact lifecycle is `kOfxActionDescribeInteract` → `kOfxActionCreateInstanceInteract` → `kOfxActionDestroyInstanceInteract` (the vendored `ofxInteract.h:171/198/227` aliases all three to the generic `Describe`/`CreateInstance`/`DestroyInstance` names, which is why the subsequent `describe`/`create_instance` calls are correct). A conforming interact entry returns `kOfxStatReplyDefault` for the unknown action, so behavior is tolerable, but the extra call should be removed or documented as a Quercus extension.

### SEM-1 — `IsIdentity` out-args use a non-existent property (S2)(Done)

**Specification.** The `kOfxImageEffectActionIsIdentity` out-args are `kOfxPropName` (the clip the host should use as the output instead; defaults to the empty string) and `kOfxPropTime` (the time to fetch from that clip; defaults to the in-args time) (§1.21, `kOfxImageEffectActionIsIdentity`). The in-args are `kOfxPropTime`, `kOfxImageEffectPropFieldToRender`, `kOfxImageEffectPropRenderWindow` and `kOfxImageEffectPropRenderScale` (plus the optional `kOfxImageEffectPropThumbnailRender`).

**Implementation.** The host defines `PROP_IS_IDENTITY = "OfxImageEffectPropIsIdentity"` (`src/host.rs:533`), presets the out-args with that property (`src/instance.rs:578`) and reads only that property (`src/instance.rs:606`). `OfxImageEffectPropIsIdentity` is not defined by OFX 1.5.1 and appears in no header.

**Impact.** A spec-conforming plug-in writes the clip name to `kOfxPropName`. The host reads its own property, sees the preset empty string, and returns "not an identity", so the pass-through optimization never engages; pixels are still correct because the host falls back to a full render. In addition, the out-args do not contain `kOfxPropName`, so a plug-in that reads its documented default receives `kOfxStatErrUnknown`.

**Fix.** Preset `kOfxPropName` (empty string) and `kOfxPropTime` in the out-args and read `kOfxPropName`; remove `PROP_IS_IDENTITY`. The in-args already match §1.21.

## 5. Property names and enum values

These do not change struct layout, but they are part of the host/plugin contract and a conforming plug-in will not recognize them.

### VAL-1 — Invalid pre-multiplication token on GL texture handles (S2)(Done)

The valid values of `kOfxImageEffectPropPreMultiplication` are `OfxImageOpaque`, `OfxImageAlphaPremultiplied` and `OfxImageAlphaUnPremultiplied` (§1.19.3; `ofx/ofxImageEffect.h:987-990`). `src/suites/gl_render.rs:110` defines `PREMULT_NONE = "OfxImagePreMultipliedNone"`, and that value is used as the fallback for every texture handle (`src/suites/gl_render.rs:449`, `:469`, `:512`). The host never writes a `kOfxImageEffectPropPreMultiplication` value to `clip.props`: the clip-preferences action presets it in the out-args (`src/instance.rs:272-279`), but the result is not written back (the `ClipPreferences` struct carries components, depth, PAR, frame rate and field only, `src/instance.rs:1374-1385`), so in the normal path the fallback is what a texture handle reports.

`ofxs` maps this string in the `ImageBase` constructor, which `Texture` calls (`Support/Library/ofxsImageEffect.cpp:811`, `:871-879`). `mapStrToPreMultiplicationEnum` throws `std::invalid_argument` for unknown values (`ofxsImageEffect.cpp:330-344`), so constructing a texture from the host's handle throws. This breaks GL rendering for OFX Support-based plug-ins. `src/image.rs:321-326` already uses the correct token for CPU images, which shows the intended value.

**Fix.** Either use `"OfxImageAlphaPremultiplied"` (matching the host pipeline's premultiplied alpha) or `"OfxImageOpaque"`, and preferably write the negotiated value into `clip.props` during `get_clip_preferences` so the fallback is not needed.

### VAL-2 — Host `kOfxPropType` (S3)(Done)

The defined value is `kOfxTypeImageEffectHost = "OfxTypeImageEffectHost"` (§1.21; `ofxImageEffect.h:77`). `src/host.rs:1623` writes `"OfxTypeHost"`, which is not defined anywhere in 1.5.1 and does not match the sibling constants used for descriptors/instances/clips/images (`OfxTypeImageEffect`, `OfxTypeImageEffectInstance`, `OfxTypeClip`, `OfxTypeImage`). `ofxs`'s host descriptor validation does not check this value, so it is diagnostic-only; plug-ins that inspect the host type themselves see a non-standard token.

### VAL-3 — Clip descriptor `FieldExtraction` default (S3)(Done)

`kOfxImageFieldDoubled` is `"OfxFieldDoubled"` (`ofxImageEffect.h:1426`; valid values in §1.19.3). `src/descriptor.rs:51` defines `CLIP_FIELD_DOUBLED = "OfxImageFieldDoubled"` and uses it as the default at `src/descriptor.rs:84`. No OFX header defines this token; the spec default for `kOfxImageClipPropFieldExtraction` is `kOfxImageFieldDoubled` (“Fetch a single field, but doubling each line”, §1.13.4). Rename the constant to `"OfxFieldDoubled"`.

### VAL-4 — Host render-thread-safety property does not exist (S3)(Done)

There is no host property for render thread safety. `kOfxImageEffectPluginRenderThreadSafety` is a *plugin descriptor* property (§1.13.3; `ofxImageEffect.h:627`), and it is already set correctly on descriptors in `init_descriptor_props` (`src/host.rs:1297-1300`). The additional host-level `"OfxImageEffectPropRenderThreadSafety"` in `src/host.rs:1718` matches no macro in the headers and is never read by `ofxs`'s host description (`ofxsImageEffect.cpp:1822-1885`). Remove it; if the intent was to declare a host capability, there is no such property in OFX.

### VAL-5 — Native-origin value (S3)(Done)

`kOfxImageEffectHostPropNativeOrigin` takes `kOfxHostNativeOriginBottomLeft/TopLeft/Center`; the vendored header defines the first literal as `"kOfxImageEffectHostPropNativeOriginBottomLeft"` (note the leading `k`, reproduced in §1.21) at `ofxImageEffect.h:750`. `src/host.rs:1710` writes `"OfxHostNativeOriginBottomLeft"`, which matches neither the macro name nor its value. `ofxs` compares against the macro (`ofxsImageEffect.cpp:1854-1876`) and therefore ignores the property, falling back to BottomLeft. Impact is currently nil because the fallback is the same, but the property is dead. Use the header's literal (or omit the property and rely on the default).

### VAL-6 — `OfxParamPropChoiceLabelOption` does not exist (S3)(Done)

1.5 adds `kOfxParamPropChoiceOption`, `kOfxParamPropChoiceOrder` and `kOfxParamPropChoiceEnum` (`ofxParam.h:630-684`); 1.5.1 has no per-option label property. `src/param.rs:477-483` defines an empty `"OfxParamPropChoiceLabelOption"` in addition to the real `P_CHOICE_OPTION`. Remove it. While touching this area, the host also implements `kOfxParamTypeStrChoice` but never advertises `kOfxParamHostPropSupportsStrChoice` / `…SupportsStrChoiceAnimation` (`ofxParam.h:694-704`), so plug-ins that gate on those host properties will not use the type.

### VAL-7 — GL `format` constants and semantics (S3)(Done)

1.5.1 does not define `kOfxImageEffectGLFormat*`; `clipLoadTexture`'s `format` is documented as a pixel-format name (“none, byte, word, half, float”, §1.18.12), and the same wording exists in `ofxOpenGLRender.h` from 1.3. `src/suites/gl_render.rs:94-102` defines five private `OfxImageEffectGLFormat*` strings and maps them to *components* (`RGBA`/`RGB`/`Alpha`/…) at `src/suites/gl_render.rs:351-362`. Neither the 1.3 nor the 1.5.1 header defines those strings. The current code tolerates unknown formats by skipping the check, so nothing crashes, but the format contract is not implemented: the spec says the host must provide the requested format when one is requested. Either accept `kOfxBitDepth*` names (and fail with `kOfxStatErrValue`/`kOfxStatErrUnsupported` for formats the pipeline cannot provide), or document the divergence explicitly.

### VAL-8 — `kOfxPropAPIVersion` reports 1.4 (S3)(Done)

`src/host.rs:1624` sets `[1, 4]`, but the host fetches 1.5 suites (`OfxDrawSuite`, `OfxMessageSuite` v2) and implements 1.5 parameter types. Plug-ins that gate 1.5 behavior on the host API version will not enable it. If the 1.5 features are considered supported, report `[1, 5]`; if not, the 1.5-only code paths should not be advertised.

### VAL-9 — `OfxInteractPropViewport` was removed in 1.4 (S3)(Done)

`kOfxInteractPropViewportSize` was deprecated in 1.3 and removed in 1.4; 1.5.1 does not define it (see the deprecation list in §1.21). `src/host.rs:409` writes the deprecated name `"OfxInteractPropViewport"` into interact draw in-args as a Quercus extension; `ofxInteract.h` in the vendored 1.5 headers no longer declares any viewport property. Harmless, but it should be labeled as an extension (as `OfxInteractPropBackgroundImage` already is) rather than presented as an OFX property.

## 6. Verified conformant

The following were checked and match the 1.5.1 headers/spec; they are listed so that future changes know what is already covered by this audit.

- **Suite tables** (field order, arity and argument types): `OfxPropertySuiteV1` (18), `OfxMemorySuiteV1` (2), `OfxImageEffectSuiteV1` (13; `abort` returning `int` in the correct slot), `OfxParameterSuiteV1` (18), `OfxMessageSuiteV1` (1), `OfxProgressSuiteV1`/`V2` (3/3), `OfxTimeLineSuiteV1` (3), `OfxMultiThreadSuiteV1` (9 apart from ABI-1), `OfxImageEffectOpenGLRenderSuiteV1` (3), `OfxInteractSuiteV1` (3), `OfxDrawSuiteV1` (6), `OfxParametricParameterSuiteV1` (7).
- **Status codes**: `kOfxStatOK`…`kOfxStatReplyDefault` = 0…14 exactly (`src/suites/mod.rs:54-85`).
- **Core structs**: `OfxHost` (`host`, `fetchSuite`), `OfxPlugin` (`pluginApi`, `apiVersion`, `pluginIdentifier`, `pluginVersionMajor`, `pluginVersionMinor`, `setHost`, `mainEntry`), with `unsigned int` version fields (`src/host.rs:244-263`).
- **PODs**: `OfxRectD` (`x1,y1,x2,y2` doubles), `OfxRangeD` (`min,max` doubles), `OfxPointD`, `OfxRGBAColourF` (`r,g,b,a` floats).
- **Suite names and versions** registered by `fetch_suite` (`src/suites/mod.rs:280-299`): property/memory/image-effect/parameter/message(v1,v2)/progress(v1,v2)/timeline/multithread/GL/interact/draw/parametric.
- **Variadic C shims**: `paramGetValue`, `paramGetValueAtTime`, `paramGetDerivative`, `paramGetIntegral`, `paramSetValue`, `paramSetValueAtTime` (`cbits/ofx_param_shim.c`) have the exact prototypes and per-kind vararg decoding (`int*`/`double*`/`char**` for gets, values for sets).
- **Handle discipline**: opaque `void*` handles are tagged property-set addresses; this is invisible to plug-ins and does not change the ABI.

## 7. Optional suites not implemented

These return NULL from `fetchSuite`, which the specification allows for each of them (a plug-in should degrade):

- `OfxDialogSuiteV1` (`ofxDialog.h`: `RequestDialog`, `NotifyRedrawPending`) — optional UI-thread dialog suite.
- `OfxOpenCLProgramSuiteV1` — optional; the host does not advertise OpenCL.
- Metal/CUDA/OpenCL render properties — not advertised, therefore "false" by omission.

The 1.5.1 reference defines no `OfxMemorySuiteV2` struct; its only mention is an example of how a future suite version would be defined.

## 8. Remediation plan

Ordered by risk, with the tests that must change:

1. **ABI-1 + ABI-2** (**done**): fix the multithread signature and rebuild `MessageSuiteV2`. Update `src/suites/multithread.rs:419/433`, `tests/suites_test.rs:771`, and the message table-shape test. Add a compile-time assertion that `size_of::<MessageSuiteV2>() == 3 * size_of::<usize>()`.
2. **ABI-3 + BOOT-1** (**done**): switch `imageMemoryAlloc` to `usize` and call `OfxSetHost` before enumerating plug-ins. Add a fixture binary that exports `OfxSetHost` and deliberately returns 0 from `OfxGetNumberOfPlugins`, to prove the new load order.
3. **VAL-1 + SEM-1** (**done**): fix the pre-multiplication fallback and write the negotiated value onto clip properties; switch the IsIdentity out-args to `kOfxPropName` (preset it, and `kOfxPropTime`) and read it back.
4. **VAL-2…VAL-9** (**done**): rename/replace the constants, remove the dead host property, add the missing 1.5 host capability declarations, and decide between `[1,4]`/`[1,5]` for `kOfxPropAPIVersion`.
5. **Conformance harness** (**done**): `cbits/quercus_test_plugin.c` is compiled against the vendored headers and exercises `multiThreadIsSpawnedThread()` plus all three `MessageSuiteV2` entry points through their C prototypes. Its `OfxGetNumberOfPlugins` returns zero until `OfxSetHost` has been called, so every fixture load verifies the 1.5 bootstrap order; load/describe also assert their NULL argument contracts.

## 9. References

- OpenFX 1.5.1 PDF: §1.2.2, §1.2.5, §1.13.3-1.13.4, §1.18.2, §1.18.8, §1.18.11, §1.18.12, §1.19.3, §1.21, §3.3.
- Vendored headers: `ofx/ofxCore.h:44-140,568-579`, `ofx/ofxMultiThread.h:102`, `ofx/ofxMessage.h:98-161`, `ofx/ofxImageEffect.h:77,627-633,750,987-990,1426,1665-1667`, `ofx/ofxParam.h:630-704`, `ofx/ofxInteract.h:171,198,227`.
- `ofxs` call sites (verification): `ofxsMultiThread.cpp:93-99`, `ofxsImageEffect.cpp:330-344,811,871-879,1350-1362,1773,1822-1885,1934-1947`.
- [ofxOpenGLRender.h (OFX 1.3)](https://github.com/AcademySoftwareFoundation/openfx/blob/OFX_Release_1_3_TAG/include/ofxOpenGLRender.h) — confirms that the `format` wording predates `ofxGPURender.h` and that no `kOfxImageEffectGLFormat*` macro existed in 1.3 either.
