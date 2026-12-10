"""Makes the app icon from the logo artwork: assets/litebrisk-battery.png,
assets/litebrisk-battery-64.png and assets/litebrisk-battery.ico. Needs Pillow:
`python assets/make_icon.py`.

The artwork's rounded square sits on a grey background and has a rough edge; it is cut out
and given a clean, transparent one."""
from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).parent
# The rounded square in the 2048 px artwork.
LEFT, TOP, SIZE, RADIUS = 226, 227, 1592, 360
# Room around the square, as Windows icons have.
MARGIN = 0.03
OUT = 1024


def draw():
    art = Image.open(HERE / "litebrisk-battery-source.png").convert("RGBA")
    square = art.crop((LEFT, TOP, LEFT + SIZE, TOP + SIZE))
    # The mask is drawn four times larger and scaled down, for a smooth edge; it sits 6 px
    # inside the artwork's edge, which carries a grey fringe.
    big = Image.new("L", (SIZE * 4, SIZE * 4), 0)
    inset = 6 * 4
    ImageDraw.Draw(big).rounded_rectangle(
        (inset, inset, SIZE * 4 - inset, SIZE * 4 - inset), radius=RADIUS * 4, fill=255
    )
    square.putalpha(big.resize((SIZE, SIZE), Image.LANCZOS))
    inner = round(OUT * (1 - 2 * MARGIN))
    icon = Image.new("RGBA", (OUT, OUT), (0, 0, 0, 0))
    offset = (OUT - inner) // 2
    icon.alpha_composite(square.resize((inner, inner), Image.LANCZOS), (offset, offset))
    return icon


def main():
    icon = draw()
    icon.resize((256, 256), Image.LANCZOS).save(HERE / "litebrisk-battery.png", optimize=True)
    # The logo in the window's navigation, drawn at 24 px, sharp up to 250% scaling.
    icon.resize((64, 64), Image.LANCZOS).save(HERE / "litebrisk-battery-64.png", optimize=True)
    sizes = [(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)]
    icon.save(HERE / "litebrisk-battery.ico", sizes=sizes)


if __name__ == "__main__":
    main()
