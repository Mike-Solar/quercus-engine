using System;
using System.IO;
using System.Runtime.InteropServices;

namespace Quercus;

/// <summary>Immutable composition loaded from a Quercus v1 document.</summary>
public sealed unsafe partial class Composition : SafeHandle
{
    private Composition(nint pointer) : base(IntPtr.Zero, true) => SetHandle(pointer);
    public override bool IsInvalid => handle == IntPtr.Zero;

    [LibraryImport("quercus_engine", EntryPoint = "quercus_composition_load")]
    private static partial nint LoadNative(byte* data, nuint length);

    [LibraryImport("quercus_engine", EntryPoint = "quercus_composition_release")]
    private static partial void Release(nint pointer);

    [LibraryImport("quercus_engine", EntryPoint = "quercus_composition_copy")]
    private static partial nuint CopyNative(Composition scene, uint operation, int num, int den,
        byte* frames, nuint length, byte* output, nuint capacity);

    protected override bool ReleaseHandle()
    {
        Release(handle);
        return true;
    }

    public static Composition Load(ReadOnlySpan<byte> json)
    {
        fixed (byte* data = json)
        {
            nint pointer = LoadNative(data, (nuint)json.Length);
            if (pointer == 0) throw new InvalidDataException("Invalid composition document.");
            return new Composition(pointer);
        }
    }

    public byte[] Save() => Copy(0, 0, 1, default);
    public byte[] Plan(int num, int den) => Copy(1, num, den, default);
    public byte[] Render(int num, int den, ReadOnlySpan<byte> rgba) => Copy(2, num, den, rgba);

    private byte[] Copy(uint operation, int num, int den, ReadOnlySpan<byte> frames)
    {
        fixed (byte* input = frames)
        {
            nuint size = CopyNative(this, operation, num, den, input, (nuint)frames.Length, null, 0);
            if (size == 0) throw new InvalidDataException("Cannot sample composition at this time.");
            var result = new byte[checked((int)size)];
            fixed (byte* output = result)
            {
                if (CopyNative(this, operation, num, den, input, (nuint)frames.Length, output, size) != size)
                    throw new InvalidDataException("Composition rendering failed. Check input frames and time.");
            }
            return result;
        }
    }
}
