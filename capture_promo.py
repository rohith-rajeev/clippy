#!/usr/bin/env python3
"""Capture Clippy promo frames from the real UI, using only fake Northwind data."""

import os
import shutil
import subprocess
import textwrap
import time
import zipfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path("/home/rohith/personal_projects/git/clippy")
PROMO = Path("/tmp/clippy-promo")
BIN = ROOT / "target/release/clippy"
SHOTS = ROOT / "screenshots"
FILES = Path("/tmp/northwind-launch")
CFG_HOME = PROMO / "config-home"
DATA_HOME = PROMO / "data-home"
RUNTIME = PROMO / "runtime"
BLOB = PROMO / "files"
NORTHWIND = FILES

SANS = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
SANS_B = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
MONO = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
MONO_B = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf"

INK = (0x14, 0x12, 0x2B)
VIOLET = (0x7C, 0x5C, 0xFF)
TEAL = (0x22, 0xD3, 0xC5)
SPARK = (0xFF, 0xC5, 0x3D)
TEXT = (0xEC, 0xEA, 0xFF)
MUTED = (0x9C, 0x97, 0xC9)
SURFACE = (0x1D, 0x1A, 0x3A)

# Newest first. Wheel selection is 0-based; picker CLIPPY_DEBUG_SEL is 1-based.
CLIPS = [
    ("ssh", "ssh deploy@staging.northwind.example -p 2222", False),
    ("export", "export APP_ENV=staging", False),
    ("url", "https://docs.example.com/northwind/launch", False),
    ("kubectl", "kubectl logs -f deploy/storefront --tail=100", True),
    ("pdf", None, True),
    ("files", None, False),
    ("image", None, False),
    (
        "code",
        'fn greet(name: &str) -> String {\n    format!("Hello, {name} — welcome to Northwind.")\n}',
        True,
    ),
    (
        "sql",
        "SELECT name, plan\nFROM northwind.customers\nWHERE trial = true\nLIMIT 12;",
        False,
    ),
    ("missing", None, False),
]


def font(path, size):
    return ImageFont.truetype(path, size)


def base_env():
    env = os.environ.copy()
    for key in list(env):
        if key.startswith("CLIPPY_"):
            del env[key]
    env["XDG_CONFIG_HOME"] = str(CFG_HOME)
    env["XDG_DATA_HOME"] = str(DATA_HOME)
    env["XDG_RUNTIME_DIR"] = str(RUNTIME)
    env["CLIPPY_FILES_DIR"] = str(BLOB)
    env["CLIPPY_NO_WATCH"] = "1"
    env["CLIPPY_DRY_PASTE"] = "1"
    env["DISPLAY"] = os.environ.get("DISPLAY", ":0")
    if os.environ.get("WAYLAND_DISPLAY"):
        env["WAYLAND_DISPLAY"] = os.environ["WAYLAND_DISPLAY"]
    if os.environ.get("XDG_SESSION_TYPE"):
        env["XDG_SESSION_TYPE"] = os.environ["XDG_SESSION_TYPE"]
    return env


def write_config(bulk: str, pinned: bool):
    path = CFG_HOME / "clippy" / "config"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        "\n".join(
            [
                "hotkey = super+shift+v",
                "wheel_hotkey = alt+backquote",
                "wheel_sound = true",
                f'bulk_delimiter = "{bulk}"',
                f"always_on_top = {'true' if pinned else 'false'}",
                "max_items = 300",
                "auto_paste = true",
                "paste_keys = shift+insert",
                "paste_delay_ms = 120",
                "max_text_bytes = 2097152",
                "images = true",
                "ignore_secrets = true",
                "",
            ]
        )
    )


def make_pdf(path: Path):
    body = "\\n".join(
        [
            "NORTHWIND OUTFITTERS",
            "Brand guidelines — sample, not a real company",
            "",
            "Violet  #7C5CFF",
            "Teal    #22D3C5",
            "Spark   #FFC53D",
            "Ink     #14122B",
            "",
            "Wordmark sits on the ink field.",
            "Do not redraw the mark.",
        ]
    )
    stream = f"BT /F1 18 Tf 72 720 Td ({body}) Tj ET\n".encode("latin-1", "replace")
    stream += b"% " + (b"sample " * 4000) + b"\n"
    objects = []
    objects.append(b"1 0 obj<< /Type /Catalog /Pages 2 0 R >>endobj\n")
    objects.append(b"2 0 obj<< /Type /Pages /Kids [3 0 R] /Count 1 >>endobj\n")
    objects.append(
        b"3 0 obj<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>endobj\n"
    )
    objects.append(f"4 0 obj<< /Length {len(stream)} >>stream\n".encode() + stream + b"endstream\nendobj\n")
    objects.append(b"5 0 obj<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>endobj\n")
    out = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for obj in objects:
        offsets.append(len(out))
        out += obj
    xref = len(out)
    out += f"xref\n0 {len(offsets)}\n".encode()
    out += b"0000000000 65535 f \n"
    for off in offsets[1:]:
        out += f"{off:010d} 00000 n \n".encode()
    out += f"trailer<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    path.write_bytes(out)


def make_chart(path: Path):
    w, h = 960, 540
    im = Image.new("RGBA", (w, h), INK + (255,))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((36, 36, w - 36, h - 36), 28, fill=SURFACE)
    d.rounded_rectangle((64, 64, 112, 112), 16, fill=VIOLET)
    d.text((132, 62), "Northwind Outfitters", font=font(SANS_B, 32), fill=TEXT)
    d.text((132, 104), "Q3 pipeline  ·  sample data", font=font(SANS, 20), fill=MUTED)
    labels = ["Apr", "May", "Jun", "Jul", "Aug", "Sep"]
    values = [42, 55, 48, 70, 66, 88]
    colors = [VIOLET, TEAL, VIOLET, TEAL, VIOLET, SPARK]
    base_y = 430
    for i, (lab, val, col) in enumerate(zip(labels, values, colors)):
        x = 110 + i * 130
        bh = int(val * 2.6)
        d.rounded_rectangle((x, base_y - bh, x + 72, base_y), 12, fill=col)
        d.text((x + 18, base_y + 16), lab, font=font(SANS, 18), fill=MUTED)
        d.text((x + 14, base_y - bh - 32), str(val), font=font(MONO_B, 18), fill=TEXT)
    d.text((64, 470), "Units are made up. Nothing here is a real metric.", font=font(SANS, 16), fill=MUTED)
    path.parent.mkdir(parents=True, exist_ok=True)
    im.save(path)


def seed():
    if NORTHWIND.exists():
        shutil.rmtree(NORTHWIND)
    NORTHWIND.mkdir(parents=True)
    (NORTHWIND / "notes").mkdir()
    make_pdf(NORTHWIND / "brand-guidelines.pdf")
    (NORTHWIND / "launch-checklist.md").write_text(
        textwrap.dedent(
            """\
            # Northwind launch checklist (sample)

            - [x] Freeze the violet / teal palette
            - [ ] Record the clip-wheel demo
            - [ ] Send the press kit to the sample list
            """
        )
    )
    (NORTHWIND / "social-copy.txt").write_text(
        "Northwind Outfitters — clipboard history at the speed of thought.\n"
        "One hotkey. Type. Enter. Sample copy only.\n"
    )
    zpath = NORTHWIND / "press-kit.zip"
    with zipfile.ZipFile(zpath, "w") as zf:
        zf.write(NORTHWIND / "launch-checklist.md", "launch-checklist.md")
        zf.write(NORTHWIND / "social-copy.txt", "social-copy.txt")
        # Uncompressed padding so the clip shows a real-looking size.
        zf.writestr(zipfile.ZipInfo("sample-padding.bin"), b"N" * 280_000, compress_type=zipfile.ZIP_STORED)

    chart = BLOB / "images" / "00000000000000ab.png"
    make_chart(chart)

    now = int(time.time() * 1000)
    ages = [
        20_000,
        2 * 60_000,
        8 * 60_000,
        18 * 60_000,
        45 * 60_000,
        2 * 3600_000,
        5 * 3600_000,
        26 * 3600_000,
        3 * 86_400_000,
        6 * 86_400_000,
    ]
    pdf = str(NORTHWIND / "brand-guidelines.pdf")
    many = "\n".join(
        str(NORTHWIND / name) for name in ("launch-checklist.md", "social-copy.txt", "press-kit.zip")
    )
    missing = str(NORTHWIND / "archive" / "q2-draft.docx")
    entries = []
    for i, ((key, text, pinned), age) in enumerate(zip(CLIPS, ages)):
        eid = 10 - i
        ts = now - age
        if key == "pdf":
            entries.append(
                {
                    "id": eid,
                    "kind": "files",
                    "text": pdf,
                    "ts": ts,
                    "pinned": pinned,
                    "size": (NORTHWIND / "brand-guidelines.pdf").stat().st_size,
                }
            )
        elif key == "files":
            size = sum((NORTHWIND / n).stat().st_size for n in ("launch-checklist.md", "social-copy.txt", "press-kit.zip"))
            entries.append({"id": eid, "kind": "files", "text": many, "ts": ts, "pinned": pinned, "size": size})
        elif key == "image":
            entries.append(
                {
                    "id": eid,
                    "kind": "image",
                    "text": "",
                    "image": {"file": "00000000000000ab.png", "w": 960, "h": 540},
                    "ts": ts,
                    "pinned": pinned,
                    "size": chart.stat().st_size,
                }
            )
        elif key == "missing":
            entries.append({"id": eid, "kind": "files", "text": missing, "ts": ts, "pinned": pinned, "size": 0})
        else:
            entries.append(
                {"id": eid, "kind": "text", "text": text, "ts": ts, "pinned": pinned, "size": len(text.encode())}
            )
    hist = DATA_HOME / "clippy" / "history.json"
    hist.parent.mkdir(parents=True, exist_ok=True)
    import json

    hist.write_text(json.dumps({"next_id": 100, "entries": entries}, indent=2))
    os.chmod(hist, 0o600)
    write_config(", ", False)


def start_daemon():
    RUNTIME.mkdir(parents=True, exist_ok=True)
    os.chmod(RUNTIME, 0o700)
    log_path = PROMO / "daemon.log"
    log = open(log_path, "w")
    proc = subprocess.Popen(
        [str(BIN), "daemon"],
        env=base_env(),
        stdout=log,
        stderr=log,
        start_new_session=True,
    )
    sock = RUNTIME / "clippy.sock"
    for _ in range(100):
        if sock.exists():
            break
        if proc.poll() is not None:
            break
        time.sleep(0.05)
    time.sleep(0.3)
    listed = subprocess.run([str(BIN), "list"], env=base_env(), capture_output=True, text=True, timeout=10)
    print(listed.stdout)
    if listed.returncode != 0:
        print(listed.stderr)
        print(log_path.read_text()[-2000:])
        raise SystemExit("daemon did not serve history")
    if "northwind" not in listed.stdout.lower() and "Northwind" not in listed.stdout:
        # list is one-line previews; northwind should be in several
        print(log_path.read_text()[-2000:])
        raise SystemExit("fake history did not load")
    # Real clipboard contents must not have been prepended.
    first = listed.stdout.splitlines()[0] if listed.stdout.splitlines() else ""
    if "ssh deploy@staging.northwind.example" not in first:
        print("UNEXPECTED newest clip:", first)
        print(log_path.read_text()[-2000:])
        raise SystemExit("history was polluted")
    return proc


def stop_daemon(proc):
    subprocess.run([str(BIN), "stop"], env=base_env(), timeout=5, capture_output=True)
    time.sleep(0.2)
    if proc.poll() is None:
        proc.kill()


def looks_real(path: Path) -> bool:
    if not path.exists() or path.stat().st_size < 8000:
        return False
    im = Image.open(path)
    return im.size[0] >= 80 and im.size[1] >= 80


def picker(name, extra=None, after_ms=None):
    out = SHOTS / name
    sock = RUNTIME / "clippy-popup.sock"
    sock.unlink(missing_ok=True)
    env = base_env()
    # The Wayland picker exits before egui can grab the framebuffer. XWayland can.
    env.pop("WAYLAND_DISPLAY", None)
    env["CLIPPY_SCREENSHOT"] = str(out)
    if after_ms:
        env["CLIPPY_SCREENSHOT_AFTER_MS"] = str(after_ms)
    if extra:
        env.update(extra)
    try:
        subprocess.run([str(BIN), "show"], env=env, timeout=25, capture_output=True, text=True)
    except subprocess.TimeoutExpired:
        print("TIMEOUT", name)
    sock.unlink(missing_ok=True)
    ok = looks_real(out)
    print(("ok " if ok else "BAD "), name, out.stat().st_size if out.exists() else 0)
    return ok


def wheel(name, extra=None, settle=0.3):
    out = SHOTS / name
    dump = PROMO / "wheel-dump.png"
    dump.unlink(missing_ok=True)
    sock = RUNTIME / "clippy-wheel.sock"
    sock.unlink(missing_ok=True)
    env = base_env()
    env["CLIPPY_WHEEL_DUMP"] = str(dump)
    env["CLIPPY_WHEEL_AT"] = "2880,560"
    env["CLIPPY_DEBUG_GUESS_MS"] = "0"
    env["CLIPPY_DEBUG"] = "1"
    if extra:
        env.update(extra)
    logf = open(PROMO / "wheel.log", "w")
    proc = subprocess.Popen(
        [str(BIN), "wheel"],
        env=env,
        stdout=logf,
        stderr=logf,
        start_new_session=True,
    )
    deadline = time.time() + 8
    while time.time() < deadline:
        if dump.exists() and dump.stat().st_size > 1000:
            break
        if proc.poll() is not None:
            break
        time.sleep(0.05)
    time.sleep(settle)
    if dump.exists():
        shutil.copy(dump, out)
    if proc.poll() is None:
        proc.kill()
    sock.unlink(missing_ok=True)
    logf.close()
    ok = looks_real(out)
    print(("ok " if ok else "BAD "), name, out.stat().st_size if out.exists() else 0)
    if not ok:
        log = (PROMO / "wheel.log").read_text()[-1500:]
        print(log)
    return ok


def rounded(draw, box, r, fill):
    draw.rounded_rectangle(box, r, fill=fill)


def keycap(draw, xy, label, wide=False):
    w = 118 if wide else 64
    h = 56
    x, y = xy
    draw.rounded_rectangle((x, y + 4, x + w, y + h + 4), 10, fill=(0x0C, 0x0A, 0x1C))
    draw.rounded_rectangle((x, y, x + w, y + h), 10, fill=(0x2A, 0x25, 0x58))
    draw.rounded_rectangle((x, y, x + w, y + h), 10, outline=VIOLET, width=2)
    f = font(SANS_B, 18 if wide else 22)
    tw = draw.textlength(label, font=f)
    draw.text((x + (w - tw) / 2, y + 14), label, font=f, fill=TEXT)
    return w


def composite_hotkey(picker_path: Path):
    W, H = 1920, 1080
    im = Image.new("RGB", (W, H), (0x10, 0x0E, 0x22))
    d = ImageDraw.Draw(im)
    # fake editor the hotkey was pressed over
    rounded(d, (70, 60, 1850, 1020), 18, INK)
    d.rectangle((70, 60, 1850, 108), fill=SURFACE)
    d.ellipse((92, 76, 108, 92), fill=(0xF2, 0x5C, 0x7A))
    d.ellipse((116, 76, 132, 92), fill=SPARK)
    d.ellipse((140, 76, 156, 92), fill=TEAL)
    d.text((180, 70), "launch.rs  —  Northwind", font=font(SANS, 18), fill=MUTED)
    code = [
        "fn main() {",
        "    let banner = greet(\"Ada\");",
        "    println!(\"{banner}\");",
        "}",
        "",
        "fn greet(name: &str) -> String {",
        "    format!(\"Hello, {name} — welcome to Northwind.\")",
        "}",
    ]
    y = 150
    for i, line in enumerate(code, 1):
        d.text((100, y), f"{i:>2}", font=font(MONO, 22), fill=(0x5C, 0x57, 0x88))
        d.text((160, y), line, font=font(MONO, 22), fill=TEXT if line else MUTED)
        y += 36
    d.text((100, 860), "staging.northwind.example   ·   sample session", font=font(SANS, 16), fill=MUTED)

    picker = Image.open(picker_path).convert("RGBA")
    # keep the real window crisp; cap width so the editor still shows
    max_w = 760
    if picker.width > max_w:
        scale = max_w / picker.width
        picker = picker.resize((max_w, int(picker.height * scale)), Image.Resampling.LANCZOS)
    px, py = 1040, 230
    shadow = Image.new("RGBA", im.size, (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow)
    sd.rounded_rectangle((px + 16, py + 22, px + picker.width + 16, py + picker.height + 22), 16, fill=(0, 0, 0, 140))
    im = im.convert("RGBA")
    im.alpha_composite(shadow)
    im.alpha_composite(picker, (px, py))
    d = ImageDraw.Draw(im)

    # keycaps
    x, y = 120, 620
    d.text((x, y - 36), "tap the hotkey", font=font(SANS, 18), fill=TEAL)
    x += keycap(d, (x, y), "Super", wide=True) + 16
    d.text((x, y + 14), "+", font=font(SANS, 22), fill=MUTED)
    x += 28
    x += keycap(d, (x, y), "Shift", wide=True) + 16
    d.text((x, y + 14), "+", font=font(SANS, 22), fill=MUTED)
    x += 28
    keycap(d, (x, y), "V")
    im.convert("RGB").save(SHOTS / "01-hotkey-spawn.png", quality=95)
    print("ok  01-hotkey-spawn.png")


def composite_wheel(wheel_path: Path):
    W, H = 1600, 1200
    im = Image.new("RGBA", (W, H), (0x10, 0x0E, 0x22, 255))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((40, 36, W - 40, H - 36), 18, fill=INK)
    d.rectangle((40, 36, W - 40, 84), fill=SURFACE)
    d.text((70, 48), "notes.md  —  hold Alt, tap `", font=font(SANS, 18), fill=MUTED)
    notes = [
        "Launch bits, copied one by one:",
        "",
        "  staging host",
        "  the greet() snippet",
        "  brand-guidelines.pdf",
        "  the Q3 chart",
    ]
    y = 120
    for line in notes:
        d.text((80, y), line, font=font(MONO, 22), fill=TEXT)
        y += 34
    wheel = Image.open(wheel_path).convert("RGBA")
    # un-premultiply if the raster stored premultiplied color
    wheel = straight_alpha(wheel)
    max_w = 920
    if wheel.width > max_w:
        scale = max_w / wheel.width
        wheel = wheel.resize((int(wheel.width * scale), int(wheel.height * scale)), Image.Resampling.LANCZOS)
    pos = ((W - wheel.width) // 2, 280)
    im.alpha_composite(wheel, pos)
    im.save(SHOTS / "25-wheel-at-cursor.png")
    print("ok  25-wheel-at-cursor.png")


def straight_alpha(im: Image.Image) -> Image.Image:
    im = im.convert("RGBA")
    px = im.load()
    w, h = im.size
    # Detect premultiplication: opaque pixels stay, translucent RGB is scaled by A.
    # Only fix if a translucent pixel looks darker than its neighbors would as straight alpha.
    for y in range(h):
        for x in range(w):
            r, g, b, a = px[x, y]
            if a == 0:
                px[x, y] = (0, 0, 0, 0)
            elif a < 255:
                px[x, y] = (min(255, r * 255 // a), min(255, g * 255 // a), min(255, b * 255 // a), a)
    return im


def composite_result():
    W, H = 1400, 900
    im = Image.new("RGB", (W, H), (0x10, 0x0E, 0x22))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((48, 40, W - 48, H - 40), 18, fill=INK)
    d.rectangle((48, 40, W - 48, 96), fill=SURFACE)
    d.text((76, 54), "notes.md", font=font(SANS_B, 20), fill=TEXT)
    d.text((200, 58), "pasted with delimiter  ---", font=font(SANS, 16), fill=TEAL)
    body = """SELECT name, plan
FROM northwind.customers
WHERE trial = true
LIMIT 12;
---
fn greet(name: &str) -> String {
    format!("Hello, {name} — welcome to Northwind.")
}
---
kubectl logs -f deploy/storefront --tail=100
---
https://docs.example.com/northwind/launch
---
export APP_ENV=staging
---
ssh deploy@staging.northwind.example -p 2222"""
    y = 130
    for line in body.splitlines():
        color = SPARK if line == "---" else TEXT
        d.text((84, y), line, font=font(MONO, 22), fill=color)
        y += 32
    d.text(
        (84, H - 110),
        "files attached with them:  brand-guidelines.pdf   launch-checklist.md   social-copy.txt   press-kit.zip",
        font=font(SANS, 16),
        fill=MUTED,
    )
    im.save(SHOTS / "26-paste-all-result.png", quality=95)
    print("ok  26-paste-all-result.png")


def main():
    SHOTS.mkdir(parents=True, exist_ok=True)
    PROMO.mkdir(parents=True, exist_ok=True)
    (PROMO / "no-watch").write_text("1")
    seed()
    proc = start_daemon()
    failed = []
    try:
        shots = [
            ("02-picker.png", {"CLIPPY_DEBUG_SEL": "1"}, None),
            ("03-picker-search.png", {"CLIPPY_QUERY": "northwind"}, None),
            ("04-picker-starred.png", {"CLIPPY_STARRED": "1"}, None),
            ("05-picker-code.png", {"CLIPPY_DEBUG_SEL": "8"}, None),
            ("06-picker-sql.png", {"CLIPPY_DEBUG_SEL": "9"}, None),
            ("07-picker-file.png", {"CLIPPY_DEBUG_SEL": "5"}, None),
            ("08-picker-files.png", {"CLIPPY_DEBUG_SEL": "6"}, None),
            ("09-picker-image.png", {"CLIPPY_DEBUG_SEL": "7"}, "500"),
            ("10-picker-missing-file.png", {"CLIPPY_DEBUG_SEL": "10"}, None),
            ("12-settings-hotkey.png", {"CLIPPY_OPEN": "settings"}, None),
            ("13-settings-paste-all.png", {"CLIPPY_OPEN": "settings", "CLIPPY_SCROLL_END": "1"}, "900"),
        ]
        for name, extra, after in shots:
            if not picker(name, extra, after):
                failed.append(name)
        write_config(", ", True)
        if not picker(
            "11-picker-pinned-copied.png",
            {"CLIPPY_DEBUG_SEL": "4", "CLIPPY_TOAST": "Copied – paste it anywhere"},
            "400",
        ):
            failed.append("11-picker-pinned-copied.png")

        write_config("\\n", False)
        wheels = [
            ("14-wheel.png", None),
            ("15-wheel-code-slice.png", {"CLIPPY_DEBUG_WHEEL_SEL": "7"}),
            ("16-wheel-file-slice.png", {"CLIPPY_DEBUG_WHEEL_SEL": "4"}),
            ("17-wheel-files-slice.png", {"CLIPPY_DEBUG_WHEEL_SEL": "5"}),
            ("18-wheel-image-slice.png", {"CLIPPY_DEBUG_WHEEL_SEL": "6"}),
            ("19-wheel-missing-slice.png", {"CLIPPY_DEBUG_WHEEL_SEL": "9"}),
            ("20-wheel-delete-slice.png", {"CLIPPY_DEBUG_TRASH": "3"}),
            ("21-wheel-clear-all.png", {"CLIPPY_DEBUG_TRASH": "hub"}),
            ("22-wheel-paste-all-newline.png", {"CLIPPY_DEBUG_BULK": "1"}),
        ]
        for name, extra in wheels:
            if not wheel(name, extra):
                failed.append(name)
        write_config(", ", False)
        if not wheel("23-wheel-paste-all-comma.png", {"CLIPPY_DEBUG_BULK": "1"}):
            failed.append("23-wheel-paste-all-comma.png")
        write_config("\\n---\\n", False)
        if not wheel("24-wheel-paste-all-custom.png", {"CLIPPY_DEBUG_BULK": "1"}):
            failed.append("24-wheel-paste-all-custom.png")
    finally:
        stop_daemon(proc)

    if (SHOTS / "02-picker.png").exists():
        composite_hotkey(SHOTS / "02-picker.png")
    if (SHOTS / "14-wheel.png").exists():
        composite_wheel(SHOTS / "14-wheel.png")
    composite_result()
    shutil.rmtree(NORTHWIND, ignore_errors=True)
    print("FAILED", failed)


if __name__ == "__main__":
    main()
