# Standalone 2D compositions (v1)

A composition is an immutable snapshot. Edit the JSON in the host, load a
replacement and swap handles after validation. Save returns a normalized UTF-8
document including nested scenes. Media stays external. This format is
independent of sequence project files and does not alter timeline playback.

## Frame workflow

1. Load a document with Rust `composition::Composition::load`, C
   `quercus_composition_load` or .NET `Quercus.Composition.Load`.
2. Plan at a rational timestamp. At half a second pass [1,2]. The result
   looks like `{"size":[1920,1080],"frames":[{"name":"title","time":[1,2],"size":[640,80]}]}`.
3. Decode or generate each requested image in order, including repeated names.
   Supply exactly the concatenated, top-down, tightly packed straight RGBA8
   bytes. The host chooses how to handle out-of-range media times. Use an
   empty buffer for a scene with no media. Plan and render must use the same
   document and time.
4. Render returns the canvas in the same pixel format. All sources must
   already be in the same working color space. The CPU path uses nearest
   sampling at pixel centers and rounds to 8 bits after each layer.

For C, copy operations 0, 1 and 2 select save, plan and render respectively.
Use a null destination to query byte length, then provide that capacity.
Short buffers are untouched. A render size query only returns canvas capacity.
Check the second call too. Zero means failure. JSON excludes a trailing NUL.
Keep input and destination separate. Balance each load or add_ref with release.

## Document

```json
{
  "version": 1,
  "root": {
    "size": [1920,1080],
    "duration": [5,1],
    "layers": [
      {"id":1,"source":{"solid":{"size":[1920,1080],"rgba":[20,30,40,255]}}},
      {"id":2,"source":"null","curves":{"x":[
        {"time":[0,1],"value":0,"mode":"bezier","outgoing":[0.4,0]},
        {"time":[1,1],"value":640,"mode":"bezier","incoming":[-0.4,0]}
      ]}},
      {"id":3,"parent":2,"source":{"media":{"name":"title","size":[640,80]}}}
    ]
  }
}
```

- Sizes are positive integer pixel pairs. Times are signed 32-bit numerator
  and positive 32-bit denominator in seconds. Duration is positive. Sample
  from zero inclusive to duration exclusive.
- Layers paint in array order with unique unsigned 64-bit IDs per scene.
  Optional fields default to enabled true, start and source_in zero, end at
  scene duration. Each span is half-open. Source time equals scene time
  minus start plus source_in. Animation ignores source_in.
- A source can also be `{"comp":<scene>}` with a complete inline scene in the
  same shape as root. Outside its duration it contributes transparent pixels.
  A parent ID must refer to an earlier layer. Parent transforms apply even
  while hidden. Opacity is local. Null layers only supply transforms.
- Curves accept x, y, anchor_x, anchor_y (pixels), scale_x, scale_y (ratios),
  rotation (clockwise degrees) and opacity (clamped to 0 through 1).
  Defaults are zero except unit scale and opacity. Apply negative anchor,
  scale, rotation, position, then parent. Keys are strictly increasing in
  layer-local time. Mode is linear by default, hold or bezier. Incoming and
  outgoing handles are [seconds offset, value offset] from the key.
- Blend is normal by default, multiply, screen or add. Optional matte consumes
  the immediately preceding layer as a canvas-space mask and hides it from
  the main stack. Use alpha, inverted_alpha, luma or inverted_luma. Luma uses
  weights 0.2126, 0.7152 and 0.0722 multiplied by alpha before inversion.
- Limits are 4096 layers per scene, 12 nested levels, 16,777,216 pixels per
  image and a conservative 384 MiB ancestor frame budget. Plan discards
  inactive layers. Transparent or offscreen active media may still be requested.

## Verification

Run `cargo test --locked -p quercus-render --lib composition` and
`cargo test --locked -p quercus-engine-rs --lib composition`. With a native
debug build and runtime libraries on the loader path, run the examples:

```sh
cc -std=c11 -Icrates/quercus-engine/include examples/c/composition.c -Ltarget/debug -lquercus_engine -o target/composition
target/composition
dotnet run --project examples/dotnet/Composition.csproj
```

The C example verifies every pixel of a 1080p frame. The .NET example
includes the source binding from bindings/Quercus.NET and exercises a
media frame, save/load and animated translation.
