#!/usr/bin/env python3
"""Generate the installer artwork committed next to this file.

    python src-tauri/installer/generate.py

Outputs, all committed so a build never depends on this script running:

    header.bmp          150x57   NSIS page header (Tauri: bundle.windows.nsis.headerImage)
    sidebar.bmp         164x314  NSIS welcome/finish panel (sidebarImage)

The two BMPs are 24-bit, which is what NSIS wants; an alpha channel there
renders as garbage rather than transparency, so everything is flattened onto
the ink ground.

The mark is src-tauri/icons/icon.png scaled down, so regenerate the icons first.

Requires Pillow. Text uses Segoe UI, so regenerating on a machine without it
will substitute a different face; the committed output is the reference.
"""

from PIL import Image, ImageDraw, ImageFont
import os

HERE = os.path.dirname(os.path.abspath(__file__))

INK = (0x0F, 0x10, 0x14)
INK_DEEP = (0x0A, 0x0B, 0x0E)
CLOUD = (0xF6, 0xF7, 0xF8)
CORAL = (0xFF, 0x7A, 0x59)


def font(name, size):
    for candidate in (name, "segoeui.ttf", "arial.ttf"):
        try:
            return ImageFont.truetype(candidate, size)
        except OSError:
            continue
    return ImageFont.load_default()


def draw_mark(size):
    """The app icon, `size` px square."""
    icon = Image.open(os.path.join(HERE, "..", "icons", "icon.png")).convert("RGBA")
    return icon.resize((size, size), Image.LANCZOS)


def vertical_gradient(size, top, bottom):
    w, h = size
    img = Image.new("RGB", (w, h))
    d = ImageDraw.Draw(img)
    for y in range(h):
        t = y / max(1, h - 1)
        d.line(
            [(0, y), (w, y)],
            fill=tuple(round(top[i] + (bottom[i] - top[i]) * t) for i in range(3)),
        )
    return img


def save_bmp(img, name):
    path = os.path.join(HERE, name)
    img.convert("RGB").save(path, "BMP")
    print(f"  {name}  {img.size[0]}x{img.size[1]}")


# --- header.bmp: 150x57, sits in the NSIS page header -----------------------
# MUI pins this flush to the window's right edge, so whatever sits at the right
# of the bitmap sits against the window border. An earlier draft carried a
# subtitle here and left 3px of right padding, which read
# as clipped text rather than a caption. 150x57 has room for the mark and the
# wordmark, and nothing else.
def header():
    img = Image.new("RGB", (150, 57), INK)
    mark = draw_mark(34)
    img.paste(mark, (14, (57 - 34) // 2), mark)

    d = ImageDraw.Draw(img)
    f = font("segoeuib.ttf", 15)
    text = "Code Logins"
    bbox = d.textbbox((0, 0), text, font=f)
    d.text((56, (57 - (bbox[3] - bbox[1])) / 2 - bbox[1]), text, font=f, fill=CLOUD)
    save_bmp(img, "header.bmp")


# --- sidebar.bmp: 164x314, the welcome and finish panels --------------------
# The name and nothing else: the installer runs in Portuguese or English, and a
# sentence baked into the bitmap would be wrong in one of them.
def sidebar():
    img = vertical_gradient((164, 314), INK, INK_DEEP)
    mark = draw_mark(92)
    img.paste(mark, ((164 - 92) // 2, 54), mark)

    d = ImageDraw.Draw(img)

    def centred(y, text, f, fill):
        w = d.textbbox((0, 0), text, font=f)[2]
        d.text(((164 - w) / 2, y), text, font=f, fill=fill)

    centred(168, "Code Logins", font("segoeuib.ttf", 19), CLOUD)

    # A coral rule, well clear of the NSIS button row.
    d.line([(46, 206), (118, 206)], fill=CORAL, width=1)
    save_bmp(img, "sidebar.bmp")


if __name__ == "__main__":
    print("writing installer artwork:")
    header()
    sidebar()
