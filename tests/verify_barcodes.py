"""Read synthetic texture rows from the Rust tests using ReportLab's reference table."""

import sys
from itertools import groupby

from reportlab.graphics.barcode.code128 import _patterns

# ReportLab describes widths using A-D (bars) and a-d (spaces).
REFERENCE = {
    tuple(ord(letter.lower()) - 96 for letter in widths): symbol
    for symbol, widths in _patterns.items()
}


def decode(row):
    """Measure black and white runs, validate checksum, then decode sets C and B."""
    assert set(row) == {"0", "1"} and row[0] == row[-1] == "0"
    runs = [len(list(run)) for _, run in groupby(row)]
    unit = min(runs[1:-1])
    assert unit >= 2 and min(runs[0], runs[-1]) >= 10 * unit
    assert all(n % unit == 0 for n in runs[1:-1])
    widths = tuple(n // unit for n in runs[1:-1])
    assert REFERENCE[widths[-7:]] == 106 and (len(widths) - 7) % 6 == 0
    codes = [REFERENCE[widths[i:i + 6]] for i in range(0, len(widths) - 7, 6)]
    start, *data, check = codes
    assert start in (104, 105)
    assert (start + sum(i * v for i, v in enumerate(data, 1))) % 103 == check
    double = start == 105
    result = ""
    for value in data:
        if double and value == 100:
            double = False
        elif double:
            assert value < 100
            result += f"{value:02}"
        else:
            assert 16 <= value <= 25
            result += chr(value + 32)
    return result, check


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization so assertions are enabled")
    checks = set()
    count = 0
    for line in sys.stdin:
        if "WBC " in line:
            expected, pixels = line.split("WBC ", 1)[1].split()
            result, checksum = decode(pixels)
            assert result == expected, (expected, result)
            checks.add(checksum)
            count += 1
    assert count == 151 and checks == set(range(103)), (count, len(checks))
    print("Verified 151 barcodes and all 103 checksums.")
