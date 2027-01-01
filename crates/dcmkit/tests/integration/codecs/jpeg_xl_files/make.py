"""Makes the JPEG XL files of this directory with the tools of libjxl, from images that it computes.

Usage: python make.py <directory with cjxl, djxl and jxl_from_tree>

`jpeg_xl.rs` of the tests computes the same images to compare with. README.md says what each file is for.
"""

import pathlib
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = pathlib.Path(__file__).resolve().parent
JPEGS = HERE.parents[5] / "fuzz" / "seeds-jpeg"
WIDTH, HEIGHT = 24, 18


def rough(x, y, c, bits):
    """A sample of the lossless images: every bit of it changes from pixel to pixel."""
    return (x * x * 2311 + y * y * 1409 + x * y * 977 + c * 12289 + 77) % (1 << bits)


def smooth(x, y, c, bits):
    """A sample of the lossy images, which JPEG XL changes little."""
    return (40 + x * 5 + y * 3 + c * 20) * ((1 << bits) - 1) // 255


def broad(x, y, c, bits):
    """A sample of the images that are decoded in several groups."""
    return (20 + (x + 2 * y) // 9 + c * 10) * ((1 << bits) - 1) // 255


def disc(size, inside, outside):
    """A disc of one number on another."""
    center = (size - 1) / 2
    within = lambda x, y: (x - center) ** 2 + (y - center) ** 2 < (size / 3) ** 2
    return [[inside if within(x, y) else outside for x in range(size)] for y in range(size)]


def slope(size):
    """Signed samples of 12 bits from -150 on, in even steps. XYB holds none below about -198 of them."""
    return [[-150 + 20 * x + 12 * y for x in range(size)] for y in range(size)]


def dark(x, y, c, bits):
    """A sample of a dark image: noise, and bright lines, beside which a loss goes below 0."""
    noise = (x * 73856093 ^ y * 19349663) % 1009 % 40
    return noise + 1200 if (x + y) % 16 < 2 else noise


def even(x, y, c, bits):
    """A sample of an image of the same size that stays above 0."""
    return 300 + 5 * x


def text(x, y, c, bits):
    """A sample of an image like gray text on black."""
    return 90 if (x // 2 * 5 + y // 3 * 3) % 7 < 2 else 0


def saturated(x, y, c, bits):
    """A sample of an image of squares in the eight colors at the corners of RGB."""
    return 255 * ((x // 8 + y // 8 * 3) >> c & 1)


def white(x, y, c, bits):
    return 255


def pnm(sample, colors, bits, width=WIDTH, height=HEIGHT):
    """The image as a PNM file."""
    size = 1 if bits <= 8 else 2
    data = b"".join(
        sample(x, y, c, bits).to_bytes(size, "big")
        for y in range(height)
        for x in range(width)
        for c in range(colors)
    )
    kind = {1: "P5", 3: "P6"}[colors]
    return f"{kind}\n{width} {height}\n{(1 << bits) - 1}\n".encode() + data


def s15f16(number):
    return round(number * 65536).to_bytes(4, "big", signed=True)


def icc_profile():
    """A display profile with the primaries of sRGB for D50 and a curve of three points."""
    xyz = lambda x, y, z: b"XYZ \0\0\0\0" + s15f16(x) + s15f16(y) + s15f16(z)
    text = b"desc\0\0\0\0" + (9).to_bytes(4, "big") + b"a curve.\0" + bytes(78)
    curve = b"curv\0\0\0\0" + (3).to_bytes(4, "big")
    curve += b"\0\0\x30\0\xFF\xFF"
    tags = [
        (b"desc", text),
        (b"cprt", b"text\0\0\0\0none\0"),
        (b"wtpt", xyz(0.9642, 1.0, 0.8249)),
        (b"rXYZ", xyz(0.4361, 0.2225, 0.0139)),
        (b"gXYZ", xyz(0.3851, 0.7169, 0.0971)),
        (b"bXYZ", xyz(0.1431, 0.0606, 0.7141)),
        (b"rTRC", curve),
        (b"gTRC", curve),
        (b"bTRC", curve),
    ]
    table, data = len(tags).to_bytes(4, "big"), b""
    start = 128 + 4 + 12 * len(tags)
    for name, content in tags:
        content += bytes(-len(content) % 4)
        table += name + (start + len(data)).to_bytes(4, "big") + len(content).to_bytes(4, "big")
        data += content
    size = (start + len(data)).to_bytes(4, "big")
    header = size + bytes(4) + b"\x02\x10\0\0mntrRGB XYZ " + bytes(12) + b"acsp"
    header += bytes(28) + s15f16(0.9642) + s15f16(1.0) + s15f16(0.8249)
    return header.ljust(128, b"\0") + table + data


def apng(grays):
    """An animated PNG file of 3 by 2 pixels, of one gray each time."""

    def chunk(kind, content):
        check = zlib.crc32(kind + content).to_bytes(4, "big")
        return len(content).to_bytes(4, "big") + kind + content + check

    number = lambda value: value.to_bytes(4, "big")
    size = number(3) + number(2)
    file = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", size + b"\x08\0\0\0\0")
    file += chunk(b"acTL", number(len(grays)) + number(0))
    sequence = 0
    for gray in grays:
        control = size + bytes(8) + b"\0\x01\0\x0a\0\0"
        file += chunk(b"fcTL", number(sequence) + control)
        sequence += 1
        data = zlib.compress(2 * (b"\0" + 3 * bytes([gray])))
        if sequence == 1:
            file += chunk(b"IDAT", data)
        else:
            file += chunk(b"fdAT", number(sequence) + data)
            sequence += 1
    return file + chunk(b"IEND", b"")


def pfm(rows, bits):
    """The gray image as a PFM file, whose numbers are relative to the greatest sample of `bits` bits.
    Unlike those of a PNM file, they can be negative. The last row is the first."""
    data = b"".join(
        struct.pack(f"<{len(row)}f", *(sample / ((1 << bits) - 1) for sample in row))
        for row in reversed(rows)
    )
    return f"Pf\n{len(rows[0])} {len(rows)}\n-1.0\n".encode() + data


def ramp(bits, least):
    """Every number of `bits` bits from `least`, in rows of 256 or fewer."""
    width = 1 << min(bits, 8)
    numbers = range(least, least + (1 << bits))
    return pfm([numbers[at : at + width] for at in range(0, 1 << bits, width)], bits)


def main():
    tools = pathlib.Path(sys.argv[1])
    for old in HERE.glob("*.jxl"):
        old.unlink()
    with tempfile.TemporaryDirectory() as scratch:
        scratch = pathlib.Path(scratch)

        def run(tool, name, content, extension, *options):
            source = scratch / f"source.{extension}"
            source.write_bytes(content)
            made = HERE / f"{name}.jxl"
            command = [tools / tool, source, made, *options]
            subprocess.run(command, check=True, capture_output=True)

        def encoded(name, content, *options, extension="pnm"):
            run("cjxl", name, content, extension, *options)

        def drawn(name, tree):
            run("jxl_from_tree", name, tree.encode(), "txt")

        for bits in (1, 2, 5, 8, 10, 12, 16):
            encoded(f"gray-{bits}", pnm(rough, 1, bits), "-d", "0")
        for bits in (8, 12, 16):
            encoded(f"rgb-{bits}", pnm(rough, 3, bits), "-d", "0")
        encoded("gray-8-in-container", pnm(rough, 1, 8), "-d", "0", "--container=1")
        encoded("gray-16-responsive", pnm(rough, 1, 16), "-d", "0", "-R", "1")

        for bits in (8, 12):
            encoded(f"gray-{bits}-xyb", pnm(smooth, 1, bits), "-d", "0.5")
        for bits in (8, 16):
            encoded(f"rgb-{bits}-xyb", pnm(smooth, 3, bits), "-d", "0.5")
        encoded("rgb-8-xyb-hidden-frames", pnm(smooth, 3, 8), "-d", "0.5", "--progressive_dc=2")
        (scratch / "profile.icc").write_bytes(icc_profile())
        profile = f"icc_pathname={scratch / 'profile.icc'}"
        encoded("rgb-8-xyb-profile", pnm(smooth, 3, 8), "-d", "0.5", "-x", profile)

        encoded("rgb-8-profile", pnm(rough, 3, 8), "-d", "0", "-x", profile)

        large = pnm(broad, 3, 8, 600, 600)
        encoded("rgb-8-600", large, "-d", "0")
        encoded("rgb-8-600-xyb-progressive", large, "-d", "1", "-p", "--progressive_dc=1")

        signed = ("--override_bitdepth=12",)
        for distance in ("0.1", "0.5", "1", "2"):
            at = ("-d", distance, *signed)
            encoded(f"signed-disc-{distance}", pfm(disc(64, 2047, 0), 12), *at, extension="pfm")
            by_bits = [[sample % 4096 for sample in row] for row in disc(64, -900, 700)]
            encoded(f"signed-by-bits-{distance}", pfm(by_bits, 12), *at, extension="pfm")
            encoded(f"signed-slope-{distance}", pfm(slope(64), 12), *at, extension="pfm")

        without = ("--lossless_jpeg=1", "--allow_jpeg_reconstruction=0")
        for distance in ("1", "2", "3"):
            encoded(f"dark-12-{distance}", pnm(dark, 1, 12, 64, 64), "-d", distance)
        encoded("dark-12-even", pnm(even, 1, 12, 64, 64), "-d", "1")
        encoded("saturated", pnm(saturated, 3, 8, 64, 64), "-d", "1")

        for name, sample, quality in (("text", text, "75"), ("white", white, "50")):
            source = HERE / f"jpeg-{name}.jxl"
            encoded(source.stem, pnm(sample, 1, 8, 64, 64), "-d", "0")
            made = scratch / "made.jpg"
            command = [tools / "djxl", source, made, "-q", quality]
            subprocess.run(command, check=True, capture_output=True)
            jpeg = made.read_bytes()
            encoded(source.stem, jpeg, "--lossless_jpeg=1", extension="jpg")
            encoded(f"{source.stem}-no-way-back", jpeg, *without, extension="jpg")

        for name in ("gray-8", "color-4-2-0-restarts", "color-4-2-2", "color-4-4-4-adobe"):
            jpeg = (JPEGS / f"dct-{name}.jpg").read_bytes()
            encoded(f"jpeg-{name}", jpeg, "--lossless_jpeg=1", extension="jpg")
        jpeg = (JPEGS / "dct-gray-8.jpg").read_bytes()
        encoded("jpeg-gray-8-no-way-back", jpeg, *without, extension="jpg")

        floats = f"Pf\n{WIDTH} {HEIGHT}\n-1.0\n".encode() + bytes(4 * WIDTH * HEIGHT)
        encoded("floating-point", floats, "-d", "0", extension="pfm")
        alpha = b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n"
        encoded("alpha", alpha + bytes(range(8)), "-d", "0", extension="pam")

        for bits in range(1, 17):
            whole = ("-d", "0", f"--override_bitdepth={bits}")
            least = -(1 << (bits - 1))
            encoded(f"all-unsigned-{bits}", ramp(bits, 0), *whole, extension="pfm")
            encoded(f"all-signed-{bits}", ramp(bits, least), *whole, extension="pfm")

        small = "Width 3\nHeight 2\nBitdepth 8\nRCT 0\n"
        numbered = "if x > 0\n- W 1\nif y > 0\n- N 3\n- Set 1\n"
        for orientation in range(2, 9):
            drawn(f"orientation-{orientation}", f"{small}Orientation {orientation}\n{numbered}")
        drawn("negative-rgb", f"{small}- Set -5\n")
        whole = ("-d", "0", "--override_bitdepth=8")
        for name, row in (("below", [0, -129]), ("above", [0, 256]), ("both", [-1, 128])):
            encoded(f"range-{name}", pfm([row], 8), *whole, extension="pfm")
        drawn("bits-17", "Width 3\nHeight 2\nBitdepth 17\nRCT 0\n- Set 70000\n")
        encoded("two-images", apng([1, 2]), "-d", "0", extension="apng")
        hidden = "NotLast\n- Set 7\n"
        drawn("hidden-frames-7", small + 7 * hidden + numbered)
        drawn("hidden-frames-8", small + 8 * hidden + numbered)

        blank = "Bitdepth 8\nRCT 0\n"
        drawn("pixels-29000000", f"Width 5000\nHeight 5800\n{blank}- Set 0\n")
        drawn("pixels-29005000", f"Width 5000\nHeight 5801\n{blank}- Set 0\n")
        other = "NotLast\n- Set 0\nWidth {}\nHeight {}\n- Set 0\n"
        drawn("frame-larger-than-image", small + other.format(1100, 1100))
        larger = other.format(5000, 5801)
        drawn("frame-over-29000000", f"Width 5000\nHeight 5800\n{blank}{larger}")


if __name__ == "__main__":
    main()
