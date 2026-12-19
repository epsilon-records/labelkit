"""LabelKit app icon on Apple's macOS grid: a 824 px squircle (continuous corners,
superellipse n=5) centred on a 1024 px canvas, so it lines up with the shape macOS 26
draws and is not put in a grey plate. Drawn at 4x and downsampled."""
import math, sys
from PIL import Image, ImageDraw

S = 4                    # supersampling
W = 1024 * S
C = W / 2
HALF = 412 * S           # 824 / 2
GREEN = (199, 244, 52, 255)   # malachite-lime fill from the current icon
BLACK = (0, 0, 0, 255)
GROOVE = (64, 64, 64, 255)

def squircle(half, n=5.0, steps=2000):
    pts = []
    for i in range(steps):
        t = 2 * math.pi * i / steps
        c, s = math.cos(t), math.sin(t)
        x = half * math.copysign(abs(c) ** (2 / n), c)
        y = half * math.copysign(abs(s) ** (2 / n), s)
        pts.append((C + x, C + y))
    return pts

im = Image.new("RGBA", (W, W), (0, 0, 0, 0))
d = ImageDraw.Draw(im)
d.polygon(squircle(HALF), fill=BLACK)                 # outer black border
d.polygon(squircle(HALF - 34 * S), fill=GREEN)        # green face, uniform 34 px border

def ring(r, fill=None, outline=None, width=0):
    d.ellipse([C - r, C - r, C + r, C + r], fill=fill, outline=outline, width=width)

ring(270 * S, fill=BLACK)                              # record
ring(214 * S, outline=GROOVE, width=4 * S)             # grooves
ring(164 * S, outline=GROOVE, width=4 * S)
ring(100 * S, fill=GREEN)                              # label
ring(20 * S, fill=BLACK)                               # spindle hole

im = im.resize((1024, 1024), Image.BOX)
im.save(sys.argv[1])
