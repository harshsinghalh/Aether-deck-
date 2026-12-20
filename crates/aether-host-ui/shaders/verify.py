"""Compile strict DXIL and exercise the Android shader sources via Skia.

Run with DXC=/path/to/dxc, Python 3.12, skia-python 144.1 and NumPy 2.3.5.
Host Skia is a preflight. Android RuntimeShader still needs target validation.
"""
import os
from pathlib import Path
import subprocess
import tempfile

import numpy as np
import skia

HERE = Path(__file__).resolve().parent
ASSETS = HERE.parents[2] / "android/app/src/main/assets/shaders"
PAIRS = [
    ("LiquidGlass", "liquid_glass_lens", 256, 256),
    ("BorderBeam", "border_beam", 320, 48),
    ("HelixRibbon", "helix_ribbon", 86, 42),
]


def compile_dxil(name: str, target: Path):
    binary = target / (name + ".dxil")
    subprocess.run([
        os.environ.get("DXC", "dxc"), "-T", "ps_6_0", "-E", "main", "-Ges", "-WX",
        str(HERE / (name + ".hlsl")), "-Fo", str(binary)
    ], check=True)
    if not binary.read_bytes().startswith(b"DXBC"):
        raise ValueError(f"{name} missing the DXIL container")


def render(effect, name: str, width: int, height: int, phase: float, color: int):
    builder = skia.RuntimeShaderBuilder(effect)
    builder.setUniform("size", [float(width), float(height)])
    if name == "liquid_glass_lens":
        builder.setChild("backdrop", skia.Shaders.Color(color))
        builder.setUniform("radius", 64.0)
        builder.setUniform("deflection", [0.25 * phase, -0.56 * phase])
        builder.setUniform("press", phase)
    else:
        builder.setUniform("phase", phase)
        if name == "border_beam":
            builder.setUniform("radius", 24.0)
        else:
            builder.setUniform("level", phase)
    surface = skia.Surface(width, height)
    canvas = surface.getCanvas()
    canvas.clear(skia.ColorTRANSPARENT)
    paint = skia.Paint()
    paint.setShader(builder.makeShader())
    canvas.drawPaint(paint)
    return surface.makeImageSnapshot().toarray(
        colorType=skia.ColorType.kRGBA_8888_ColorType,
        alphaType=skia.AlphaType.kPremul_AlphaType,
    )


def exercise_asset(name: str, width: int, height: int):
    source = (ASSETS / (name + ".agsl")).read_text(encoding="utf-8")
    effect = skia.RuntimeEffect.MakeForShader(source)
    for color in [skia.ColorWHITE, skia.ColorBLACK]:
        idle = render(effect, name, width, height, 0.0, color)
        active = render(effect, name, width, height, 1.0, color)
        if np.array_equal(idle, active):
            raise ValueError(f"{name} failed to respond to input")
        for pixels in [idle, active]:
            alpha = pixels[:, :, 3:]
            if not alpha.any() or alpha.min() != 0:
                raise ValueError(f"{name} has invalid coverage")
            if np.any(pixels[:, :, :3] > alpha):
                raise ValueError(f"{name} emitted non-premultiplied color")
            center = alpha[height // 2, width // 2, 0]
            if name == "border_beam" and center != 0:
                raise ValueError("beam leaked into center")
            if name == "liquid_glass_lens" and (center == 0 or alpha[0, 0, 0] != 0):
                raise ValueError("invalid lens curvature")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="aether-shaders-") as temp:
        for hlsl, agsl, w, h in PAIRS:
            compile_dxil(hlsl, Path(temp))
            exercise_asset(agsl, w, h)
            print(f"Passed DXC -WX for {hlsl} and host Skia raster checks for {agsl}")
