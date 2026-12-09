#!/usr/bin/env python3
"""Seiri desktop icon pipeline (transparent source -> AppIcon.ico + Assets PNGs).

  python -m pip install pymupdf pillow
  python tools/MakeIcons/make_icons.py branding Seiri.App/Assets

Inputs  (in <branding>): Hearts-square.svg (full mark), Hearts-small.svg (simplified, <=24 px)
Outputs (in <assets>)  : AppIcon.ico + the existing MSIX PNG names (same pixel sizes as today)
Renderer is isolated in render(); PyMuPDF is used because it needs no native DLLs on Windows.
ICO entries: 16,20,24 = small glyph; 32,40,48,64,128,256 = full glyph. <=48 px stored as
32-bit BMP/DIB (safest for NotifyIcon/System.Drawing.Icon), 64+ as PNG. No plate, real alpha.
"""
import io, struct, sys
from pathlib import Path
import pymupdf
from PIL import Image

PLATE = (0xED, 0xFF, 0xFD, 255)           # branding/bg-EDFFFD.txt
ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
SMALL_MAX = 24

def render(svg: Path, n: int) -> Image.Image:
    page = pymupdf.open(str(svg))[0]
    z = n / page.rect.width
    pix = page.get_pixmap(matrix=pymupdf.Matrix(z, z), alpha=True)
    return Image.open(io.BytesIO(pix.tobytes("png"))).convert("RGBA")

def dib(im: Image.Image) -> bytes:
    w, h = im.size
    px = im.load()
    xor = bytearray()
    for y in range(h - 1, -1, -1):
        for x in range(w):
            r, g, b, a = px[x, y]
            xor += bytes((b, g, r, a))
    mask = bytes((((w + 31) // 32) * 4) * h)
    hdr = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0, len(xor) + len(mask), 0, 0, 0, 0)
    return hdr + bytes(xor) + mask

def write_ico(full, small, out: Path):
    blobs = []
    for n in ICO_SIZES:
        im = render(small if n <= SMALL_MAX else full, n)
        if n <= 48:
            data = dib(im)
        else:
            b = io.BytesIO(); im.save(b, "PNG", optimize=True); data = b.getvalue()
        blobs.append((n, data))
    off = 6 + 16 * len(blobs)
    out_bytes = struct.pack("<HHH", 0, 1, len(blobs)); body = b""
    for n, data in blobs:
        out_bytes += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(data), off + len(body))
        body += data
    out.write_bytes(out_bytes + body)

def transparent(svg, n):            # square, no plate
    return render(svg, n)

def plated(svg, w, h, frac=0.80):   # mint plate, square glyph box = frac of the short side, centred
    canvas = Image.new("RGBA", (w, h), PLATE)
    s = int(min(w, h) * frac)
    g = render(svg, s)
    canvas.alpha_composite(g, ((w - s) // 2, (h - s) // 2))
    return canvas

def main(branding: Path, assets: Path):
    full, small = branding / "Hearts-square.svg", branding / "Hearts-small.svg"
    write_ico(full, small, assets / "AppIcon.ico")
    jobs = {
        "AppIcon.png":                                             lambda: transparent(full, 600),
        "StoreLogo.png":                                           lambda: plated(full, 50, 50, 0.90),
        "Square44x44Logo.scale-200.png":                           lambda: plated(full, 88, 88, 0.90),
        "Square44x44Logo.targetsize-24_altform-unplated.png":      lambda: transparent(small, 24),
        "Square44x44Logo.targetsize-48_altform-lightunplated.png": lambda: transparent(full, 48),
        "Square150x150Logo.scale-200.png":                         lambda: plated(full, 300, 300, 0.80),
        "Wide310x150Logo.scale-200.png":                           lambda: plated(full, 620, 300, 0.80),
        "SplashScreen.scale-200.png":                              lambda: plated(full, 1240, 600, 0.60),
        "LockScreenLogo.scale-200.png":                            lambda: transparent(full, 48),
    }
    for name, make in jobs.items():
        make().save(assets / name, "PNG", optimize=True)
        print("wrote", name)

if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
