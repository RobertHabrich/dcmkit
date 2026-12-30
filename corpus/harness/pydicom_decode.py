"""Has pydicom decode one file to its native samples (`cargo xtask corpus test --interop`, #700).

Usage: python -I pydicom_decode.py <input> <output>

Reads <input> with pydicom, decodes the Pixel Data with the decoder pydicom has for its transfer
syntax, and writes the bytes of all frames, one after the other, to <output>. It asks for the raw
bytes (`Decoder.as_buffer`), which need no NumPy: the transfer syntaxes it decodes are those of
pydicom's own pure-Python decoders, RLE Lossless at the pinned set of corpus/interop-requirements.txt.
The JPEG decoders of pydicom are plugins (Pillow, pylibjpeg, GDCM) of which only GDCM is installed,
and that is the other peer, not an independent decoder: they are not run.

On success it exits 0, <output> written, and prints one line on stdout, `key=value`, space-separated:
`planar=` the Planar Configuration of the bytes (0 or 1) and `photometric=` their Photometric
Interpretation, as pydicom says them. It exits 1 with one line on stderr, why pydicom cannot, when it
refuses the file or its decoding, and 3 where it has no decoder for the transfer syntax in this
environment.

Standard library and pydicom only; Python 3.10 or later.
"""

import sys

import pydicom
from pydicom.pixels import get_decoder


def one_line(text):
    return " ".join(str(text).split())


class NoDecoder(Exception):
    """pydicom has no usable decoder for the transfer syntax."""


def decode(source, target):
    """Decodes `source` to the file `target`. Returns the line to print, or raises with why not."""
    dataset = pydicom.dcmread(source)
    syntax = dataset.file_meta.TransferSyntaxUID
    try:
        decoder = get_decoder(syntax)
    except NotImplementedError as error:
        raise NoDecoder(f"pydicom has no decoder for {syntax}: {error}")
    if not decoder.is_available:
        raise NoDecoder(
            f"pydicom cannot decode {syntax.name} here: {'; '.join(decoder.missing_dependencies)}"
        )
    buffer, meta = decoder.as_buffer(dataset)
    data = bytes(buffer)
    with open(target, "wb") as out:
        out.write(data)
    planar = meta.get("planar_configuration", dataset.get("PlanarConfiguration", 0))
    photometric = meta.get("photometric_interpretation", dataset.PhotometricInterpretation)
    return f"planar={planar} photometric={photometric}"


def main():
    if len(sys.argv) != 3:
        print("usage: pydicom_decode.py <input> <output>", file=sys.stderr)
        return 2
    try:
        line = decode(sys.argv[1], sys.argv[2])
    except NoDecoder as error:
        print(one_line(error), file=sys.stderr)
        return 3
    except Exception as error:  # pydicom raises ValueError, RuntimeError, AttributeError, ...
        print(one_line(f"{type(error).__name__}: {error}"), file=sys.stderr)
        return 1
    print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
