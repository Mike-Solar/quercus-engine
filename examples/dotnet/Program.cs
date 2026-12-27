using System;
using System.Text;
using Quercus;

using var scene = Composition.Load("""
{
  "version": 1,
  "root": {
    "size": [2,1], "duration": [2,1],
    "layers": [
      {"id":1, "source":{"solid":{"size":[2,1],"rgba":[0,0,255,255]}}},
      {"id":2, "source":{"media":{"name":"icon","size":[1,1]}},
       "curves":{"x":[{"time":[0,1],"value":0},{"time":[1,1],"value":1}]}}
    ]
  }
}
"""u8);
using var loaded = Composition.Load(scene.Save());
Console.WriteLine(Encoding.UTF8.GetString(loaded.Plan(1, 1)));
byte[] icon = [255, 0, 0, 255];
byte[] expected = [0, 0, 255, 255, 255, 0, 0, 255];
if (!loaded.Render(1, 1, icon).AsSpan().SequenceEqual(expected))
    throw new Exception("Unexpected composite pixels.");
Console.WriteLine("Composition round trip passed.");
