"""Require an actual compiler result for both native HUD layers."""
import json
import pathlib
import re
import sys

directory = pathlib.Path(sys.argv[1])
reports = list(directory.glob("*-composables.txt"))
if len(reports) != 1:
    raise SystemExit("Expected one Compose compiler report")
text = reports[0].read_text(encoding="utf-8")
for fn, parameter in (("ControlPlane", "controlsVisible"), ("SessionLayer", "editing"),
                      ("NativeLayer", "node")):
    signature = rf"restartable skippable fun dev\.aetherdeck\.hud\.{fn}\(\s+stable {parameter}: \w+\s*\)"
    if not re.search(signature, text):
        raise SystemExit(f"Missing or unstable Compose input in {fn}")
if re.search(r"\b(?:unstable|runtime|uncertain)\s+\w+:", text):
    raise SystemExit("Unexpected unstable parameter in HUD report")
metrics = list(directory.glob("*-module.json"))
if len(metrics) != 1:
    raise SystemExit("Expected one Compose metrics file")
values = json.loads(metrics[0].read_text(encoding="utf-8"))
if (values["knownUnstableArguments"] or values["unknownStableArguments"]
        or values["knownStableArguments"] != values["totalArguments"]
        or values["totalArguments"] < 3):
    raise SystemExit("Review HUD parameter stability in Compose metrics")
print("Compose compiler verified ControlPlane, SessionLayer and NativeLayer, 0 unstable parameters")
