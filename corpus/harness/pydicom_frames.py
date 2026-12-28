"""Has pydicom tell the frames of one file's Pixel Data apart (`cargo xtask corpus test --interop`).

Usage: python -I pydicom_frames.py <file>

Reads <file> and goes through its encapsulated Pixel Data with `pydicom.encaps.generate_frames`,
given the Number of Frames, which joins the fragments of each frame. Nothing is decoded. Prints one
line per frame, its length in bytes and the SHA-256 of its bytes, separated by a space. The harness
compares them with the frames of the library (`refragment`). Exits 1 with one line on stderr, why
pydicom cannot, where it refuses the file or its fragments.

Standard library and pydicom only; Python 3.10 or later.
"""

import hashlib
import sys

import pydicom
from pydicom.encaps import generate_frames


def main():
    if len(sys.argv) != 2:
        print("usage: python -I pydicom_frames.py <file>", file=sys.stderr)
        return 2
    try:
        dataset = pydicom.dcmread(sys.argv[1])
        number_of_frames = int(dataset.NumberOfFrames)
        for frame in generate_frames(dataset.PixelData, number_of_frames=number_of_frames):
            print(len(frame), hashlib.sha256(frame).hexdigest())
    except Exception as error:  # pydicom's exceptions are not one type
        print(" ".join(f"{type(error).__name__}: {error}".split()), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
