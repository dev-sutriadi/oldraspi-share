#!/usr/bin/env python3
"""Ruztpi Berbagi icon: a folder with the three joined dots of sharing.

    python3 make.py        # writes share.svg, ruztpi-share-{16,32,48}.png and icon-{16,32}.argb

Needs cairosvg and Pillow. The .argb files are little-endian 0xAARRGGBB words (_NET_WM_ICON).
"""
import io, os
INK, F, FL, W, R = '#3a1020', '#d9a441', '#f3cd72', '#fff3dc', '#b8143c'
BODY = (f'<path d="M1 6h11l3 4h16v19H1z" fill="{INK}"/><path d="M3 8h8l3 4h15v15H3z" fill="{F}"/>'
        f'<rect x="3" y="13" width="26" height="14" fill="{FL}"/>'
        f'<path d="M10 20L22 15M10 20L22 25" stroke="{INK}" stroke-width="2" fill="none"/>'
        + ''.join(f'<circle cx="{x}" cy="{y}" r="4" fill="{INK}"/><circle cx="{x}" cy="{y}" r="2.5" fill="{R}"/>'
                  for x, y in ((10, 20), (22, 15), (22, 25))))

def render():
    import cairosvg
    from PIL import Image
    here = os.path.dirname(os.path.abspath(__file__))
    svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" width="32" height="32">{BODY}</svg>\n'
    open(f"{here}/share.svg", "w").write(svg)
    for n in (16, 32, 48):
        png = cairosvg.svg2png(bytestring=svg.encode(), output_width=n, output_height=n)
        open(f"{here}/ruztpi-share-{n}.png", "wb").write(png)
        if n < 48:
            rgba = Image.open(io.BytesIO(png)).convert("RGBA").tobytes()
            argb = bytearray(rgba)
            argb[0::4], argb[2::4] = rgba[2::4], rgba[0::4]
            open(f"{here}/icon-{n}.argb", "wb").write(argb)

if __name__ == "__main__":
    render()
