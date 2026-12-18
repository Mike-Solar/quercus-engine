# Third-party OFX matrix v1

Frozen before pixel measurements on Linux x86-64, Quercus b5dcfc02d91617d8588cc3bd80969a6bd4d8cdb7. Re-run on the commit containing this test for host fixes. Both locally installed bundles report 0.0.1d1. Source families are [Invert](https://github.com/NatronGitHub/openfx-misc/tree/master/Invert) and [CImg](https://github.com/NatronGitHub/openfx-misc/tree/master/CImg) in openfx-misc (GPL-2.0). These are separate binaries from the same upstream project. Exact build commits and distribution provenance are unknown. Supply your own copies.

| Filter | Bundle | Linux-x86-64 executable SHA-256 |
|---|---|---|
| net.sf.openfx.Invert 2.0 | Misc.ofx.bundle | 33b6a9c0cc9cc6b85ef323111927468ae129aaf897a0114914c3743bf4e98d9e |
| net.sf.cimg.CImgBlur 3.0 | CImg.ofx.bundle | e1f3a2b545cca24daa25cef546c522e5faca42211825f181fa91666035772686 |

Project v1 uses generated 8×8 RGBA float frames at 30 fps. Linear keys at 0 and 1 seconds. Playback at 0, 0.5, 1 then seek to 0.5 and 0. Test both local and worker results, including repeated renders and XML roundtrip. Absolute error limits are 1e-5 per channel and 1e-8 per parameter. Reject nonfinite values.

* Invert on (0.1,0.2,0.3,1), RGB on, alpha off. Animate mix from 0 to 1. Expect input + mix × mask × (1 − 2 × input) per RGB channel and unchanged alpha. Mask is absent (factor 1), black, half, white, disconnected and reconnected. Repeat GL if supported.
* CImgBlur uses size (0,0) to (4,2) with independent axes. A constant source with Neumann boundary stays constant. On a red impulse the center decreases for positive blur and adjacent samples receive energy. Compare full worker and local frames. Inspect dynamic UI properties during control changes.
* GPU gates require a declaring third-party plugin on NVIDIA CUDA or Apple Metal hardware. Require actual GPU dispatch, repeatability, cancellation or failure, destroy/recreate and CPU fallback when supported. A host capability or a bundled fixture alone cannot pass these gates.

### Dynamic UI extension and results

After an exploratory property scan, v1.1 adds net.sf.openfx.CropPlugin 1.0 from the same Misc binary. Toggle extent 1, 0, 1. The size control must switch from enabled and visible to disabled and hidden and back. The source is [Crop](https://github.com/NatronGitHub/openfx-misc/tree/master/Crop). The CImgBlur control probe alone did not establish dynamic updates.

Build quercus-worker, then run `cargo test -p quercus-engine --lib third_party_ofx_v1 -- --ignored --nocapture --test-threads=1` with the two pinned bundles under /usr/OFX/Plugins. This loads native code. Use a dedicated environment with only trusted bundles. The test compares interactive and noninteractive RenderJob requests and a worker using XML-restored tracks. Full editor preview and encoded delivery remain separate checks.

On Linux the baseline ignored RGB defaults, returned identity for an overlapping mask because IsIdentity received an empty window, and lost vector Y on reopen. The regression checks cover these failures and alpha-only clip negotiation. Neither selected filter declares GL, CUDA or Metal rendering. RTX 5070 Ti synthetic tests cannot establish third-party GPU compatibility. Metal needs Apple hardware. Keep #11 open for the missing real-device gates and independent distribution evidence.

Linux x86-64 verification on the revision introducing this matrix passed 35 Invert cases, 10 CImgBlur cases and the Crop control cycle. Both filters matched local and worker pixels, including interactive requests and restored tracks. Separately, one bundled CUDA test and three GL tests passed on an RTX 5070 Ti. On the GL zero-copy path, descriptor count rose from 83 to 90 on the first frame and stayed at 90 through frame 50. The regression test counts transfers from frame one and checks descriptor growth across 25 subsequent frames.
