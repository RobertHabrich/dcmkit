"""Has GDCM decode one file to its native samples (`cargo xtask corpus test --interop`, #687).

Usage: python -I gdcm_decode.py <input> <output>

What `gdcmconv --raw` does, with the `python-gdcm` wheel (corpus/interop-requirements.txt): reads
<input> as an image, changes its transfer syntax to Explicit VR Little Endian, which decodes its
frames, and writes the bytes of the Pixel Data, all frames one after the other, to <output>. The
harness compares them with the frames of the library (`pixel_parity`).

On success it exits 0, <output> written, and prints one line on stdout, which says how the
samples are laid out, space-separated `key=value`: `planar=` the Planar Configuration of the
bytes (0 or 1) and `photometric=` their Photometric Interpretation. It exits 1 with one line on
stderr, why GDCM cannot, when it refuses the file or its decoding. GDCM may also crash on a file,
which the harness sees as an exit status and counts as a refusal.

Standard library and python-gdcm only; Python 3.10 or later.
"""

import sys

import gdcm


def one_line(text):
    return " ".join(str(text).split())


def to_bytes(buffer):
    """The bytes of what `GetBuffer` returns: a `str`, in which each byte from 0x80 up is a lone
    surrogate (U+DC80 to U+DCFF), as `os.fsdecode` makes of bytes that are no UTF-8; or bytes."""
    if isinstance(buffer, str):
        return buffer.encode("utf-8", "surrogateescape")
    return bytes(buffer)


def decode(source, target):
    """Decodes `source` to the file `target`. Returns the line to print, or raises with why not."""
    reader = gdcm.ImageReader()
    reader.SetFileName(source)
    if not reader.Read():
        raise ValueError("GDCM cannot read the file as an image")
    change = gdcm.ImageChangeTransferSyntax()
    change.SetTransferSyntax(gdcm.TransferSyntax(gdcm.TransferSyntax.ExplicitVRLittleEndian))
    change.SetInput(reader.GetImage())
    if not change.Change():
        raise ValueError("GDCM cannot change the transfer syntax to Explicit VR Little Endian")
    image = change.GetOutput()
    data = to_bytes(image.GetBuffer())
    if len(data) != image.GetBufferLength():
        raise ValueError(
            f"GDCM's buffer has {len(data)} bytes, not the {image.GetBufferLength()} it states"
        )
    with open(target, "wb") as out:
        out.write(data)
    photometric = image.GetPhotometricInterpretation().GetString()
    return f"planar={image.GetPlanarConfiguration()} photometric={photometric}"


def main():
    if len(sys.argv) != 3:
        print("usage: gdcm_decode.py <input> <output>", file=sys.stderr)
        return 2
    try:
        line = decode(sys.argv[1], sys.argv[2])
    except Exception as error:  # GDCM's exceptions are not one type
        print(one_line(f"{type(error).__name__}: {error}"), file=sys.stderr)
        return 1
    print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
