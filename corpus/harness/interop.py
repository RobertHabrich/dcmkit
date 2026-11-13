"""Reads every file the corpus harness wrote with pydicom (`cargo xtask corpus test --interop`).

Usage: python -I interop.py <listfile>

<listfile> holds one path per line. Each file is read with `pydicom.dcmread` at its default
settings, and every element of its File Meta Information and of its data set, at every depth, is
converted to its value; Pixel Data stays bytes, decoding pixels needs numpy and is not done.

Prints one line per file, tab-separated, after the warnings that reading it raised:
    warning <TAB> <path> <TAB> <message>
    ok <TAB> <path>
    error <TAB> <path> <TAB> <exception type>: <message>
then `done <TAB> <count>`. Messages are on one line. Exits 0 when it ran over the list.

Standard library and pydicom only; Python 3.10 or later.
"""

import logging
import sys
import warnings

import pydicom


class Collect(logging.Handler):
    """Collects what pydicom logs at WARNING and above, as it warns through `logging` as well."""

    def __init__(self):
        super().__init__(logging.WARNING)
        self.messages = []

    def emit(self, record):
        self.messages.append(record.getMessage())


def one_line(text):
    return " ".join(str(text).split())


def touch(dataset):
    """Converts every element of `dataset`, items of sequences included, to its value."""
    for element in dataset.iterall():
        element.value


def read(path):
    dataset = pydicom.dcmread(path)
    touch(dataset.file_meta)
    touch(dataset)


def main():
    if len(sys.argv) != 2:
        print("usage: python -I interop.py <listfile>", file=sys.stderr)
        return 2
    with open(sys.argv[1], encoding="utf-8") as listfile:
        paths = [line.rstrip("\r\n") for line in listfile if line.strip()]

    collect = Collect()
    logger = logging.getLogger("pydicom")
    logger.addHandler(collect)
    logger.propagate = False
    # UTF-8 whatever the locale: -I ignores PYTHONIOENCODING.
    sys.stdout.reconfigure(encoding="utf-8", errors="backslashreplace")
    out = sys.stdout
    for path in paths:
        collect.messages.clear()
        error = None
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            try:
                read(path)
            except Exception as e:  # noqa: BLE001 -- every failure is a finding
                error = f"{type(e).__name__}: {e}"
        messages = [str(w.message) for w in caught] + collect.messages
        for message in messages:
            out.write(f"warning\t{path}\t{one_line(message)}\n")
        if error is None:
            out.write(f"ok\t{path}\n")
        else:
            out.write(f"error\t{path}\t{one_line(error)}\n")
    out.write(f"done\t{len(paths)}\n")
    out.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
