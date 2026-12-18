# OpenFX Host Functional Coverage

This document records how much of the OpenFX 1.5.1 image-effect protocol the Quercus host implements, as opposed to whether the binary interface matches. The ABI itself is audited separately in [ofx-abi-audit.md](ofx-abi-audit.md); this document is about behaviour: which actions, properties, parameter features and capabilities are actually supported.

| Item | Value |
| --- | --- |
| Audit date | 2026-12-18 |
| Engine revision | `82d0369+` (workspace `0.7.2`) |
| Implementation | `crates/quercus-ofx-plugin` (host side, `src/host.rs`, `src/instance.rs`, `src/clip.rs`, `src/render_driver.rs`, `src/suites/*`) |
| Specification | *OpenFX, Release 1.5.1* (readthedocs PDF, 2026-11-11) |
| Companion | [ofx-abi-audit.md](ofx-abi-audit.md) |
| Assumed targets | 64-bit macOS / Linux / Windows |

Legend:

- **Full** — the protocol behaviour is implemented and used by the production path.
- **Partial** — implemented for a subset of the cases the specification describes (the narrowing is noted).
- **Missing** — not implemented at all.
- **Advertised, not backed** — the host declares a capability it does not actually provide. This is the dangerous category: a conforming plug-in will rely on the declaration.

## 1. Headline findings

1. **Random temporal access is implemented.** The host advertises `kOfxImageEffectPropTemporalClipAccess = 1`, asks for `GetFramesNeeded`, evaluates the requested upstream times, and stores each job's input textures in a time-keyed clip cache. The same frames cross the isolated-worker protocol, and the cache is released after rendering.
2. **Clip metadata is available from instance creation.** Source format and time domains remain separate from the negotiated output.
3. **Several host capability flags overshoot the implementation**: tiles, multi-resolution and multiple clip PARs are advertised, while clip regions fail, render scale is pinned to 1 and CPU images always report PAR 1.0.
4. **Custom parameter interacts are advertised but never created.** `kOfxParamHostPropSupportsCustomInteract = 1` (`src/host.rs:1682`), yet only overlay interacts are instantiated; `kOfxParamPropInteractV1` is only pre-set to null (`src/param.rs:536`) and never consumed.

## 2. Capability advertisement vs. implementation

| Host property | Declared | Actual behaviour | Risk |
| --- | --- | --- | --- |
| `kOfxImageEffectPropTemporalClipAccess` | `1` | Time-keyed input snapshots honour non-current `clipGetImage` and `GetFramesNeeded` ranges | OK |
| `kOfxImageEffectPropSupportsMultiResolution` | `1` (`src/host.rs:1688`) | Render scale is pinned to 1 in the production driver (`src/render_driver.rs:433/469/491/512`); input fetch ignores scale (`src/clip.rs:260`) | Medium — proxy/multi-res rendering not available |
| `kOfxImageEffectPropSupportsTiles` | `1` | Full CPU frames for valid regions. GL still requires full frames. | Medium |
| `kOfxImageEffectPropSupportsMultipleClipPARs` | `1` (`src/host.rs:1690`) | CPU images hard-code `OfxImagePropPixelAspectRatio = 1.0` (`src/image.rs:317`) even when the clip negotiated another PAR | Medium — wrong geometry for anamorphic clips |
| `kOfxParamHostPropSupportsCustomInteract` | `1` (`src/host.rs:1682`) | Only overlay interacts are created; custom parameter UIs are not | **High** — custom-parameter plug-ins get no UI |
| `kOfxImageEffectPropSupportsOverlays` | `1` | Overlay interacts and the Draw suite are implemented | OK |
| `kOfxImageEffectPropOpenGLRenderSupported` | `"true"` (`src/host.rs:1728`) | GL render path exists on all three supported platforms | OK (platform-dependent) |
| `kOfxImageEffectPropRenderQualityDraft` | `1` (`src/host.rs:1709`) | Render in-args always pass `0` (`src/instance.rs:693`) | Low — capability unused |
| `kOfxParamHostPropSupportsStrChoice` | `1` (`src/host.rs:1677`) | `StrChoice` is implemented and advertised | OK |
| `kOfxImageEffectPropSetableFrameRate` | `0` | Plug-ins cannot change the output frame rate | Limitation (retimers) |
| `kOfxImageEffectPropSetableFielding` | `0` | No field output control | Limitation |
| `kOfxImageEffectPropSupportsMultipleClipDepths` | `0` | Consistent: the pipeline is float-only | OK |

## 3. Action coverage

### 3.1 Core and lifecycle actions

| Action | Status | Notes |
| --- | --- | --- |
| `kOfxActionLoad` | Full | Called after `setHost` |
| `kOfxActionDescribe` | Full | |
| `kOfxActionDescribeInContext` | Full | |
| `kOfxActionCreateInstance` | Full | |
| `kOfxActionDestroyInstance` | Full | |
| `kOfxActionInstanceChanged` | Full | User/plugin/time reasons, null `outArgs`, queued nested writes without recursive dispatch |
| `kOfxActionBeginInstanceChanged` | Full | Outermost scope of a single change or a nested batch |
| `kOfxActionEndInstanceChanged` | Full | Paired by RAII scope; original OFX errors are preserved |
| `kOfxActionBeginInstanceEdit` | Full | First overlay interact editor; nested editors are counted per instance |
| `kOfxActionEndInstanceEdit` | Full | Last overlay interact closes before interact/effect destruction |
| `kOfxActionPurgeCaches` | Full | Best-effort fan-out to all live instances on local and isolated-host cache eviction |
| `kOfxActionSyncPrivateData` | Full | Project-scoped, deduplicated sync before path/bytes/editor/storage serialization |
| `kOfxActionUnload` | Full | Once per binary after instance destruction and before `dlclose`, including post-Load rejection paths |
| `kOfxActionDialog` | Missing | No `OfxDialogSuite` (see §9) |

Lifecycle ordering and failure semantics:

```text
setHost → Load → Describe → DescribeInContext → CreateInstance
overlay Describe/CreateInstance → BeginInstanceEdit
BeginInstanceChanged → InstanceChanged (one or more) → EndInstanceChanged
cache eviction → PurgeCaches (all live instances)
project save → SyncPrivateData (project instances only) → serialize
EndInstanceEdit → DestroyInstanceInteract → DestroyInstance → Unload (per binary) → dlclose
```

- Nested InstanceChanged scopes emit only the outermost bracket. A nested plug-in edit writes the value and undo command immediately. Its notification runs after the current callback returns, with duplicate pending changes coalesced.
- `paramEditBegin`/`paramEditEnd` remain the undo-transaction boundary and are distinct from the editor-open InstanceEdit bracket. One interactive param edit transaction produces one undo entry.
- Unload errors are logged and ignored because destruction cannot be rolled back. PurgeCaches continues after individual failures and returns the first error. SyncPrivateData skips null placeholder handles. A stale nonzero handle or a failed sync aborts serialization. Synchronous parameter writes during sync update the saved values without adding undo entries or sending nested InstanceChanged actions.
- Cache clearing, budget pruning and explicit prune notify both the in-process host and the isolated OFX host through `plugin_purge_caches`. A normal isolated-host shutdown performs the same DestroyInstance/Unload sequence.
- InstanceEdit currently covers overlay interacts. Custom parameter interacts remain unsupported (#37); tracker/paint workspaces and their additional UI requirements are covered by #10.
- `tests/lifecycle_test.rs` and the engine persistence/worker tests use the real C fixture to verify Load/Purge/Sync/Unload ordering. Rust fixtures additionally cover multiple effects per binary, post-Load Describe failure, nested edits, recursion suppression, undo grouping, post-Unload guards and isolated-host control messages.

### 3.2 Image-effect actions

| Action | Status | Notes |
| --- | --- | --- |
| `kOfxImageEffectActionGetClipPreferences` | Full | Re-evaluated for every render |
| `kOfxImageEffectActionGetRegionOfDefinition` | Full | Render scale is always 1 |
| `kOfxImageEffectActionGetRegionsOfInterest` | Partial | Action is sent, but the result is advisory: inputs are always fetched full-frame (`src/render_driver.rs:395-397`) |
| `kOfxImageEffectActionIsIdentity` | Full | Uses `kOfxPropName` for the pass-through clip |
| `kOfxImageEffectActionRender` | Full | CPU and GL paths |
| `kOfxImageEffectActionBeginSequenceRender` | Full | |
| `kOfxImageEffectActionEndSequenceRender` | Full | |
| `kOfxImageEffectActionGetFramesNeeded` | Full | Sent before rendering for effects declaring temporal access. Requested ranges drive upstream evaluation and worker input slots |
| `kOfxImageEffectActionGetTimeDomain` | Partial | General context only, before clip preferences. Valid ranges replace the default duration. |
| `kOfxImageEffectActionGetOutputColourspace` | Full | ofxColour path |
| `kOfxActionOpenGLContextAttached` | Full | Called around GL renders (`src/instance.rs:836`) |
| `kOfxActionOpenGLContextDetached` | Full | Called around GL renders (`src/instance.rs:860`) |

Contexts: the loader keeps only Filter, Generator, Transition and General (`src/host.rs:1193-1199`), matching the host's supported-context declaration (`src/host.rs:1669-1672`). **Paint and Retimer are not supported**; plug-ins that declare only those contexts are dropped at load.

Project/composition metadata is populated at three points:

- **Creation**: inspector/other non-render instances use the snapshot supplied by `quercus_ofx_set_project_metadata` (or `quercus_ofx_set_project_extent` for width/height only).
- **Every render**: `JobSpec::Plugin` and `OfxJobMsg` carry an independent snapshot, so a shared isolated worker cannot reuse another project's values. The instance is updated before input collection, General-context `GetTimeDomain` and `GetClipPreferences`.
- **Graph evaluation**: sequence width/height, offset, extent, PAR and frame rate come from `SequenceBehavior::video_params`; interactive/background status comes from the render entry point. Clip, transition and adjustment durations come from the current block range, with sequence duration as fallback.

Sequence width in raster pixels is multiplied by PAR for OFX canonical size and extent. A 3840×2160 raster at PAR 1.5 reports 5760×2160 even for a proxy render. Explicit API coordinates are already canonical. The output raster for a source-free generator comes from the render target. Montage effects retain native geometry and their block duration across worker dispatch.

Geometry, PAR, frame rate and duration must be finite and positive; invalid values use the documented defaults (1920×1080, PAR 1.0, 24 fps, one second). Offsets may be any finite value. `quercus_node::value::VideoParams` persists optional PAR and offset attributes without changing the legacy XML shape when they are 1:1 and zero.

Only the General context receives `GetTimeDomain`, as required by the bundled OpenFX header. The host controls duration for Generator, Filter and Transition. On `ReplyDefault` or an invalid range the General action uses the instance fallback `[0, EffectDuration]` requested in #34. The full OFX default based on mandatory input ranges or an infinite domain is still pending. A valid plugin-provided `OfxImageEffectPropFrameRange` replaces the instance range and duration. Project/block durations cross the render API in seconds and are converted to the frame units required by OFX using the project frame rate. Tests cover 1920×1080@24, 3840×2160@25 with PAR 1.5, project and per-block transition durations, graph rendering and interactive status (`tests/project_metadata_test.rs`).

### 3.3 Interact actions

| Action | Status | Notes |
| --- | --- | --- |
| `kOfxActionDescribeInteract` | Full | Sent through the aliased generic `kOfxActionDescribe` |
| `kOfxActionCreateInstanceInteract` | Full | Aliased generic `kOfxActionCreateInstance` |
| `kOfxActionDestroyInstanceInteract` | Full | Aliased generic `kOfxActionDestroyInstance` |
| `kOfxInteractActionDraw` | Partial | Draw suite `drawText` is unsupported (§7) |
| `kOfxInteractActionPenMotion` / `PenDown` / `PenUp` | Full | |
| `kOfxInteractActionKeyDown` / `KeyUp` | Full | |
| `kOfxInteractActionKeyRepeat` | Missing | Not defined or sent |
| `kOfxInteractActionGainFocus` / `LoseFocus` | Full | |
| `kOfxInteractActionIdle` | Non-standard | Host extension; not an OFX action |

## 4. Parameter coverage

### 4.1 Parameter types

| Type | Status | Notes |
| --- | --- | --- |
| Integer / Integer2D / Integer3D | Full | |
| Double / Double2D / Double3D | Full | |
| Boolean | Full | |
| Choice | Full | `ChoiceOption`/`ChoiceEnum`/`ChoiceOrder` honoured (`src/node_factory.rs:795-816`) |
| StrChoice | Full | Type, values and keyframes not animatable |
| String | Full | |
| RGB / RGBA | Full | |
| Custom | Partial | Value stored as binary; no custom GUI (see §4.3) |
| Bytes | Partial | Value stored; no variadic get/set |
| Group / Page | Full | Page/group hierarchy is built in `src/node_factory.rs` |
| PushButton | Full | Fires `InstanceChanged` |
| Parametric | Partial | Type and `OfxParametricParameterSuite` are implemented; no interactive curve editor |

Host capability flags declare string, choice, boolean and custom animation as unsupported (`src/host.rs:1689-1692`); numeric parameters (integer/double/RGB/RGBA) are animatable.

### 4.2 Parameter operations

| Operation | Status | Notes |
| --- | --- | --- |
| `paramGetValue` / `paramSetValue` / `...AtTime` | Full | Variadic C shim per parameter kind |
| Keyframe queries (`paramGetNumKeys`, `paramGetKeyTime`, `paramGetKeyIndex`, `paramDeleteKey`, `paramDeleteAllKeys`) | Full | |
| `paramGetDerivative` | Full | Double/RGB/RGBA, component-wise Hold/Linear/Bezier; other types return `kOfxStatErrUnsupported` |
| `paramGetIntegral` | Full | Double/RGB/RGBA, analytic Bezier integration, reverse intervals and constant pre/post-key regions |
| `paramCopy` | Partial | Core value/track replacement is implemented; uncommon filtered and self-copy edge cases remain hardening work |
| `paramEditBegin` / `paramEditEnd` | Full | Maps to the undo transaction brackets |
| `OfxParametricParameterSuite` | Full | Control-point get/set/add/delete (`src/suites/parametric.rs`) |

### 4.3 Parameter UI

- Dynamic Secret, Enabled, Label, Hint, Min/Max, DisplayMin/DisplayMax and Choice options
  synchronize incrementally into `NodeCore::Input` without rebuilding the node; edits are
  undoable and preserve values, tracks, connections and identity.
- Loop, ping-pong, relative and independent pre/post-key extrapolation are serializable and
  deterministic across value, derivative, integral, XML and worker snapshots; ease remains a
  Bezier preset rather than a new interpolation type.
- Graph-mode worker instances are isolated by `(type_id, instance_key)`; main-process and worker
  renders agree for animated values across random seek and crash/retry in that path. The montage
  path still uses `instance = 0` and does not forward animation tracks, so this guarantee does
  not cover montage jobs.
- **Overlay interacts** are implemented (`RefBox<Instance>::new_interact`), including Begin/EndInstanceEdit on create/destroy and cleanup during effect destruction.
- **Custom parameter interacts** (`kOfxParamPropInteractV1`) are **not** implemented: the property is only pre-set to null (`src/param.rs:536`), and nothing reads the plug-in's value to construct an interact. This contradicts the advertised `kOfxParamHostPropSupportsCustomInteract = 1`.
- Parametric parameters are exposed as a JSON text value; there is no host curve editor bound to the parametric suite.

## 5. Clips and images

### 5.1 Clip instance properties

The clip instance property set is built by cloning the descriptor (`src/clip.rs:94-128`) and then writing components, depth and PAR after clip-preferences negotiation (`src/instance.rs:354-364`). `ofxs` validates the following properties on every `Clip` construction (`Support/Library/ofxsPropertyValidation.cpp:437-463`) and reads most of them without defaults:

| Property | Host writes it? | Consequence if a plug-in reads it |
| --- | --- | --- |
| `OfxPropType`, `OfxPropName`, `OfxPropLabel`, short/long label | Yes | — |
| `kOfxImageEffectPropSupportedComponents` | Yes | — |
| `kOfxImageClipPropFieldExtraction` | Yes | — |
| `kOfxImageEffectPropPixelDepth` / `Components` | Yes (after prefs) | — |
| `kOfxImageClipPropUnmappedPixelDepth` / `UnmappedComponents` | Yes | Available before render and refreshed for each job |
| `kOfxImageEffectPropPreMultiplication` | Yes (after prefs) | — |
| `kOfxImageClipPropFieldOrder` | Yes | — |
| `kOfxImageEffectPropTemporalClipAccess` / `Optional` / `IsMask` / `SupportsTiles` / `Connected` | Yes | — |
| `kOfxImageClipPropContinuousSamples` | Yes | Available before render and refreshed for each job |
| `kOfxImagePropPixelAspectRatio` | Yes (after prefs) | CPU images still report 1.0 |
| `kOfxImageEffectPropFrameRate` | Yes | Available before render and refreshed for each job |
| `kOfxImageEffectPropFrameRange` | Yes | Available before render and refreshed for each job |
| `kOfxImageEffectPropUnmappedFrameRate` / `UnmappedFrameRange` | Yes | Available before render and refreshed for each job |

Each side of a transition uses its own media interval during evaluation. The output stays on the job frame grid because the host disables frame-rate overrides. Graph jobs carry the block interval in seconds and source metadata from unambiguous upstream media. The host converts half-open intervals to inclusive frame ranges. Unconnected clips expose safe defaults from creation. When neither an interval nor a media duration is known, the range covers the current sample only. Montage jobs carry the sequence time base. Render actions and time-based suite calls translate between engine seconds and OFX frames. Legacy jobs default to 24 fps.

### 5.2 Time and space

- `clipGetImage(time, region)` looks up `time` in the job's time-keyed cache and returns `kOfxStatFailed` when it is absent. Valid CPU region requests receive the full frame.
- Graph jobs reuse upstream samples within a traversal. Montage clips and adjustment layers replay the lower stack at requested times. Isolated graph and montage jobs ask the worker for ranges before dispatching frames. Graph adjustments re-evaluate lower tracks across cuts. Montage snapshots can only sample clips included in the snapshot. Missing samples fail explicitly. Each clip request is capped at 256 samples. Graph traversal also limits additional upstream pulls to 256 and nested temporal depth to 32. Graph adjustment sampling stops after eight nested sweeps. Each temporal plan, graph adjustment stack, graph traversal memo and worker pool payload has its own 4 GiB budget. These limits do not cap total process memory. An oversized job leaves the worker crash budget intact.
- Input images are always allocated at `0,0..width,height` (`src/clip.rs:292-300`); project offsets and negative bounds are not represented.
- The region of definition is stored in a single slot per clip; `set_region_of_definition` ignores its `time` argument (`src/clip.rs:162-173`), so time-varying RoDs collapse to the last write.
- `set_input_frames` replaces the clip's snapshot for each render job; the render guard releases all time-keyed input textures on every exit path.
- Clip preferences are re-negotiated on every render, so `ClipPreferencesSlaveParam` has no practical effect.

### 5.3 Images

Image handles carry the full required property set (`Data`, `RowBytes`, `Bounds`, `RoD`, `Components`, `PixelDepth`, `PreMultiplication`, `Field`, `PAR`, `UniqueIdentifier`, `RenderScale`) — see `src/image.rs:278-340`. Two caveats:

- `OfxImagePropPixelAspectRatio` is hard-coded to 1.0 on the CPU path.
- All images are float RGBA/RGB/Alpha; the source texture is converted to F32 on fetch (`src/clip.rs:269-340`).

## 6. Rendering pipeline

### 6.1 Project metadata

`init_instance_props` uses the current project snapshot, falling back to 1920×1080, offset 0,0, PAR 1.0, 24 fps, one second and non-interactive status only when no project values are available. Each render job reapplies its own snapshot before any plug-in action. Graph evaluation derives geometry and frame rate from the sequence and effect duration from the active block (or the sequence as fallback). The public metadata setter covers instances created outside render jobs, including inspector instances.

### 6.2 Render request

`render_in_args` (`src/instance.rs:656-668`) supplies `kOfxPropTime`, `kOfxImageEffectPropRenderScale`, `kOfxImageEffectPropRenderWindow`, `kOfxImageEffectPropFieldToRender`, sequential/interactive/draft status, and `kOfxImageEffectPropOpenGLEnabled` on the GL path. In production:

- render scale is always `1,1` (`src/render_driver.rs:433`);
- the render window is always the full frame (`src/render_driver.rs:402-407`);
- `kOfxImageEffectPropFieldToRender` is always `OfxFieldNone` (field rendering is not implemented);
- interactive status comes from the render entry point and per-job project snapshot; draft status is always `0`;
- the render output is allocated full-frame; sub-window rendering is not exercised.

### 6.3 Sequence and sequential rendering

- `BeginSequenceRender`/`EndSequenceRender` are called with a frame range and step 1.
- `BeginSequenceRender` declares `kOfxImageEffectPropSequentialRenderStatus = 1` (`src/instance.rs:1116`), but each per-frame `Render` declares `0` (`src/instance.rs:691`). A plug-in that checks the per-frame status sees an inconsistent picture.
- A plug-in's own `kOfxImageEffectInstancePropSequentialRender` requirement is never read; the host may render frames in any order. Temporal plug-ins that require sequential rendering can produce wrong results.
- Host-frame threading is not performed even though `kOfxImageEffectPluginPropHostFrameThreading` defaults to 1 (performance only).

### 6.4 Pixel formats and fields

- Host-supported pixel depths: `OfxBitDepthFloat` only (`src/host.rs:1646-1651`). Plug-ins that support only byte/short/half depths will typically decline to load when they check the host description.
- Supported components: RGBA, RGB, Alpha.
- Field rendering is not implemented: fielding is advertised as non-settable, field extraction is not performed, and every image/clip is progressive.

### 6.5 Multi-view

The host renders a single view. Interacts are drawn once with one viewport/pixel scale; the multi-view interact semantics of §1.14 are not implemented.

## 7. GPU and colour

- **OpenGL**: `OfxImageEffectOpenGLRenderSuiteV1` is implemented, with `clipLoadTexture`, `clipFreeTexture` and `flushResources`; GL context attach/detach actions are sent; the host advertises `OpenGLRenderSupported = "true"`.
- **GL `format`**: the suite accepts NULL and `OfxBitDepthFloat`; other standardized depths return `kOfxStatErrUnsupported`, and unknown names return `kOfxStatErrValue`.
- **CUDA**: OFX 1.5 CUDA render properties and device-backed images are implemented on 64-bit Linux and Windows. The host advertises CUDA only after the NVIDIA Driver API, a device primary context, and an allocation/copy round trip succeed. Stream support is advertised separately only when non-blocking streams and asynchronous copies are available.
- **CUDA formats**: Byte, Short, Half and Float depths with RGBA, RGB or Alpha components are supported and assembled back into the engine's F32 frames. Input upload, output initialization/readback, and released-image retention use the active sequence stream when one was negotiated. Recoverable CUDA render failures can retry on OpenGL or CPU when the plug-in permits them.
- **CUDA limitations**: the host currently selects device ordinal 0 and its primary context, has no CUDA/Vulkan zero-copy interop, and reads the result back to CPU memory. CUDA is not provided on macOS; device pointers and stream state are valid only for the negotiated render action/sequence lifetime. Real-device tests remain opt-in through `QUERCUS_CUDA_TESTS=1`.
- **Metal / OpenCL**: not implemented and not advertised. `OfxOpenCLProgramSuiteV1` is not provided.
- **Colour management (ofxColour)**: host/instance/clip properties are set, and `GetOutputColourspace` is implemented (`src/instance.rs:893-970`). This crate records the negotiated space; pixel conversion is outside the OFX host layer.

## 8. Interact and Draw

- Overlay interacts (V1 OpenGL and V2 Draw) are implemented; the host sends describe/create/draw/pen/key/focus/destroy actions.
- `OfxDrawSuiteV1` implements `getColour`, `setColour`, `setLineWidth`, `setLineStipple`, `draw`; `drawText` returns `kOfxStatErrUnsupported` because there is no font rasterizer (`src/suites/draw.rs:48-52`, `:487-504`).
- `KeyRepeat` is not sent.
- Viewport size is exposed as the vendor-prefixed `QuercusOfxInteractPropViewportSize` extension.
- Custom parameter interacts are missing (see §4.3).

## 9. Auxiliary suites

| Suite | Status | Notes |
| --- | --- | --- |
| `OfxPropertySuite` | Partial | `propReset` returns `kOfxStatErrUnsupported` (`src/suites/property.rs:1059-1070`); read-only properties are not enforced |
| `OfxMemorySuite` | Full | 16-byte alignment, ledger-backed frees |
| `OfxMultiThreadSuite` | Full | After the ABI-1 fix |
| `OfxMessageSuite` v1/v2 | Full | Persistent messages implemented |
| `OfxProgressSuite` v1/v2 | Full | |
| `OfxTimeLineSuite` | Partial | `getTime`/`getTimeBounds` work; `gotoTime` is an explicit no-op (`src/suites/timeline.rs:25-27`) |
| `OfxDialogSuite` | Missing | Not provided; `RequestDialog`/`NotifyRedrawPending` unavailable |
| `OfxOpenCLProgramSuite` | Missing | Not advertised |
| `OfxImageEffectOpenGLRenderSuite` | Full | See §7 |
| `OfxInteractSuite` | Full | |
| `OfxDrawSuite` | Partial | `drawText` unsupported |
| `OfxParametricParameterSuite` | Full | |

## 10. Prioritized remediation

**P0 — wrong output for conforming plug-ins**

1. Random temporal access is implemented.
2. Clip instance metadata is implemented (see §5).
3. Stop advertising tiles, multi-resolution and multiple clip PARs until regions, render scale and PAR are actually honoured.

**P1 — missing capability that is currently advertised or commonly used**

5. Implement custom parameter interacts (or set `kOfxParamHostPropSupportsCustomInteract = 0`).
6. Honour `kOfxImageEffectInstancePropSequentialRender` and make `Render` status consistent with `BeginSequenceRender`.
7. General effects support GetTimeDomain.
8. Support the Paint and Retimer contexts (or document the narrower context set as a product limitation).
9. Make CPU images carry the negotiated PAR.

**P2 — feature breadth**

10. Byte/Short/Half pixel-depth support.
11. `KeyRepeat`.
12. `drawText`.
13. Dialog and OpenCL program suites; Metal/OpenCL rendering.
14. `propReset`, functional `gotoTime`, `SingleInstance`/`Obsolete` handling.

## 11. Issue tracking

The functional gaps above are tracked in the upstream repository:

| Gap | Issue |
| --- | --- |
| Random temporal access / `GetFramesNeeded` implemented | [#32](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/32) |
| Clip instance metadata implemented | [#33](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/33) |
| Project metadata / `GetTimeDomain` | Implemented for [#34](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/34) |
| Tiles / multi-resolution / multiple-clip PAR / RoI | [#35](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/35) |
| Sequential render requirement | [#36](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/36) |
| Custom parameter interacts | [#37](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/37) |
| Lifecycle actions | Implemented for [#38](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/38) |
| Retimer context | [#39](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/39) |
| Byte/Short/Half pixel depths | [#40](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/40) |
| `KeyRepeat` / `drawText` | [#41](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/41) |
| OpenCL render / `OfxOpenCLProgramSuite` | [#42](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/42) |
| `propReset`, `gotoTime`, `SingleInstance`/`Obsolete`, Dialog, Bytes | [#43](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/43) |
| Field rendering / draft-interactive flags / multi-view | [#44](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/44) |
| CUDA / Metal render suites | [#7](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/7), [#8](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/8) |
| Dynamic parameter properties and advanced track behavior | [#9](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/9) |
| Tracker and paint contexts | [#10](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/10) |
| Optional mask lifecycle and tests | [#5](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/5), [#14](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/14), [#15](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/15) |
| Third-party compatibility validation | [#11](https://github.com/OakVideoEditorCommunity/quercus-engine/issues/11) |

## 12. References

- OpenFX 1.5.1: §1.2 (loading), §1.4 (actions), §1.11-1.13 (images/clips/rendering), §1.14 (interacts), §1.18 (suites), §1.19 (properties), §1.21 (action/property index).
- Code: `crates/quercus-ofx-plugin/src/host.rs`, `instance.rs`, `clip.rs`, `render_driver.rs`, `suites/*.rs`, `node_factory.rs`, `param.rs`.
- `ofxs` validation and getters: `Support/Library/ofxsPropertyValidation.cpp:437-463`, `Support/Library/ofxsImageEffect.cpp:1014-1135`.
