"""生成 Android 的位图图标：旧版（Android 7.x）启动图标、自适应前景图、应用内 Logo 与电视横幅。

Android 8+ 的自适应图标通过 res/mipmap-anydpi-v26/ic_launcher.xml 引用
res/drawable/ic_launcher_background.xml、res/drawable-nodpi/ic_launcher_foreground.png
与 res/drawable/ic_launcher_monochrome.xml。

所有位图均以仓库根目录的 assets/logo.png（1024×1024 透明底青翠渐变缎带 "A" 主图）为源图生成。

用法（在仓库根目录）：
    python3 android/scripts/gen_icons.py
    python3 android/scripts/gen_icons.py --out /tmp/android-res
"""

import argparse
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_RES = ROOT / "android/app/src/main/res"
MASTER_LOGO = ROOT / "assets/logo.png"

SIZES = {"mdpi": 48, "hdpi": 72, "xhdpi": 96, "xxhdpi": 144, "xxxhdpi": 192}


def trim_and_center(logo: Image.Image, canvas_size: int, fill_ratio: float) -> Image.Image:
    """裁去源图透明白边，并按给定占空比居中缩放到正方形画布。"""
    bbox = logo.getbbox()
    cropped = logo.crop(bbox) if bbox else logo
    target = max(1, round(canvas_size * fill_ratio))
    cw, ch = cropped.size
    scale = min(target / cw, target / ch)
    nw, nh = max(1, round(cw * scale)), max(1, round(ch * scale))
    resized = cropped.resize((nw, nh), Image.LANCZOS)
    canvas = Image.new("RGBA", (canvas_size, canvas_size), (0, 0, 0, 0))
    canvas.alpha_composite(resized, ((canvas_size - nw) // 2, (canvas_size - nh) // 2))
    return canvas


def make_badge(logo: Image.Image, size: int) -> Image.Image:
    """生成白底圆角方块 + 浅绿细描边 + 居中缎带 A 徽标。"""
    scale = 4
    big_size = size * scale
    img = Image.new("RGBA", (big_size, big_size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    pad = max(1, round(big_size * 0.01))
    radius = round(big_size * 0.22)
    border_w = max(scale, round(big_size * 0.012))
    d.rounded_rectangle(
        [pad, pad, big_size - pad - 1, big_size - pad - 1],
        radius=radius,
        fill=(255, 255, 255, 255),
        outline=(220, 238, 228, 255),
        width=border_w,
    )
    mark = trim_and_center(logo, big_size, 0.66)
    img.alpha_composite(mark)
    return img.resize((size, size), Image.LANCZOS)


def tv_background(w: int, h: int) -> Image.Image:
    """浅薄荷白渐变底 + 右上角柔和浅绿光晕。"""
    img = Image.new("RGBA", (w, h))
    px = img.load()
    top = (255, 255, 255)
    bot = (244, 251, 247)
    for y in range(h):
        t = y / max(1, h - 1)
        c = tuple(round(a + (b - a) * t) for a, b in zip(top, bot)) + (255,)
        for x in range(w):
            px[x, y] = c
    overlay = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    od = ImageDraw.Draw(overlay)
    # 右上角柔和装饰圆
    od.ellipse([200, -90, 390, 100], fill=(230, 246, 237, 150))
    return Image.alpha_composite(img, overlay)


def load_font(size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    for name in (
        "segoeuib.ttf",
        "arialbd.ttf",
        "DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ):
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            continue
    return ImageFont.load_default()


def generate(res_dir: Path) -> None:
    logo = Image.open(MASTER_LOGO).convert("RGBA")

    # 1. 旧版桌面启动图标（mipmap-*）
    for density, px in SIZES.items():
        out = res_dir / f"mipmap-{density}"
        out.mkdir(parents=True, exist_ok=True)
        make_badge(logo, px).save(out / "ic_launcher.png")

    # 2. Android 8+ 自适应图标前景（66/108 安全区内居中）
    nodpi = res_dir / "drawable-nodpi"
    nodpi.mkdir(parents=True, exist_ok=True)
    trim_and_center(logo, 432, 0.54).save(nodpi / "ic_launcher_foreground.png")

    # 3. 应用内品牌 Logo
    drawable = res_dir / "drawable"
    drawable.mkdir(parents=True, exist_ok=True)
    trim_and_center(logo, 256, 0.88).save(drawable / "ic_airhand_logo.png")

    # 4. 电视横幅：320×180（xhdpi）
    w, h = 320, 180
    banner = tv_background(w, h)
    badge = make_badge(logo, 76)
    badge_x = 39
    badge_y = (h - badge.height) // 2
    banner.alpha_composite(badge, (badge_x, badge_y))

    d = ImageDraw.Draw(banner)
    font = load_font(26)
    text = "Airhand Plus"
    tw = d.textlength(text, font=font)
    tx = min(badge_x + badge.width + 18, w - tw - 24)
    d.text((tx, h / 2), text, font=font, fill=(31, 41, 55, 255), anchor="lm")

    xhdpi = res_dir / "drawable-xhdpi"
    xhdpi.mkdir(parents=True, exist_ok=True)
    banner.convert("RGB").save(xhdpi / "tv_banner.png")
    print(f"ok: generated Android icons in {res_dir}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Generate Android bitmap icons from assets/logo.png")
    parser.add_argument("--out", type=Path, default=DEFAULT_RES, help="Output res directory")
    args = parser.parse_args()
    generate(args.out)


if __name__ == "__main__":
    main()
