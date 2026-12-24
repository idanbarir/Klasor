#!/usr/bin/env python3
"""Turns Lucide (https://lucide.dev, npm package lucide-static) into lucide.txt:
name, search words and one path a line. Usage: make.py PACKAGE_DIR > lucide.txt"""
import json, re, sys
d = sys.argv[1]
nodes, tags = (json.load(open(f"{d}/{f}.json")) for f in ("icon-nodes", "tags"))
# parts of an editor's toolbar, of no use as the picture of a folder
SKIP = re.compile(r"^(align|arrows?|axis|badge-(cent|euro|indian|japanese|pound|russian|swiss|turkish)|baseline|between|captions|carets|case|chevrons?|circle-(arrow|chevron|small|slash|divide|equal|minus|x|dashed)|columns|corner|decimals|ellipsis|equal|exclamation|gap|grid-lines|grip|handle|heading|iteration|layout-arrow|letter|line-(dot|height|style)|link-(horizontal|broken|interlocked)|list-(chevrons|collapse|end|indent|minus|restart|start|x|sort)|maximize|minimize|minus|mouse-pointer|move|octagon-|option|panels?|parentheses|picture-in|pilcrow|pointer|rectangle|redo|remove|replace|rows|scale-3d|separator|slash|spline|square-(arrow|axis|asterisk|bottom|chevron|dashed|dimensions|divide|dot|equal|exclamation|function|letter|mouse|minus|off|padding|pilcrow|round|scissors|slash|square|text-align|x)|squares|squircle|stretch|strikethrough|stroke|table-(cells|columns|rows|properties)|tally|text-(align|cursor|initial|wrap)|toggle|touchpad|underline|undo|ungroup|unlink|whole-word|x)(-|$)|(-off|-x|-minus|-slash|-dashed|-corner|-exclamation-point|-question-mark|-inside)$")
KEEP = {"badge-check", "circle-question-mark", "triangle-exclamation-point"}
n = lambda v: f"{float(v):g}"
def one(kind, a):
    if kind == "path":
        d = re.sub(r"\s+", " ", a["d"]).strip()
        if d[0] == "m":
            # its first point counts from the corner, not from the shape before it
            num = r"[-+]?(?:\d+\.?\d*|\.\d+)"
            m = re.match(rf"m ?({num})[ ,]?({num})[ ,]?", d)
            rest = d[m.end():]
            d = f"M{m[1]} {m[2]}" + ("l" if re.match(r"[-+.\d]", rest) else "") + rest
        return d
    if kind in ("circle", "ellipse"):
        x, y = float(a["cx"]), float(a["cy"])
        rx, ry = (float(a["r"]),) * 2 if kind == "circle" else (float(a["rx"]), float(a["ry"]))
        return f"M{n(x-rx)} {n(y)}a{n(rx)} {n(ry)} 0 1 0 {n(2*rx)} 0a{n(rx)} {n(ry)} 0 1 0 {n(-2*rx)} 0z"
    if kind == "line":
        return "M{} {}L{} {}".format(*(n(a[k]) for k in ("x1", "y1", "x2", "y2")))
    if kind == "polyline":
        return "M" + a["points"]
    if kind == "rect":
        x, y, w, h = (float(a.get(k, 0)) for k in ("x", "y", "width", "height"))
        r = min(float(a.get("rx", a.get("ry", 0))), w / 2, h / 2)
        if not r:
            return f"M{n(x)} {n(y)}h{n(w)}v{n(h)}h{n(-w)}z"
        c = lambda dx, dy: f"a{n(r)} {n(r)} 0 0 1 {n(dx)} {n(dy)}"
        return f"M{n(x+r)} {n(y)}h{n(w-2*r)}{c(r,r)}v{n(h-2*r)}{c(-r,r)}h{n(2*r-w)}{c(-r,-r)}v{n(2*r-h)}{c(r,-r)}z"
    raise SystemExit(kind)
for name in sorted(nodes):
    if name in KEEP or not SKIP.search(name):
        print(name, ", ".join(t.lower() for t in tags.get(name, [])), "".join(one(*e) for e in nodes[name]), sep="\t")
