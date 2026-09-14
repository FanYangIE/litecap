#!/usr/bin/env python3
"""Build an IP -> country table from the regional registries' own files.

No account, no licence key, no third-party service: the five RIRs publish the
delegations they made, daily, and that is exactly the question being asked.
The output is a plain sorted table so `summarise.py` needs nothing but the
standard library.

    build_geo_table.py [out.tsv]     default: ./geo-table.tsv
"""

import bisect
import ipaddress
import subprocess
import sys
import urllib.request

SOURCES = [
    "https://ftp.apnic.net/stats/apnic/delegated-apnic-extended-latest",
    "https://ftp.ripe.net/pub/stats/ripencc/delegated-ripencc-extended-latest",
    "https://ftp.arin.net/pub/stats/arin/delegated-arin-extended-latest",
    "https://ftp.afrinic.net/stats/afrinic/delegated-afrinic-extended-latest",
    "https://ftp.lacnic.net/pub/stats/lacnic/delegated-lacnic-extended-latest",
]


def fetch(url):
    """The registry file, however this machine is able to get it.

    urllib first, then curl: a Python that was installed without a CA bundle
    cannot verify TLS, and that is a property of the machine the script is run
    on rather than anything worth failing over.
    """
    try:
        with urllib.request.urlopen(url, timeout=120) as response:
            return response.read().decode("utf-8", "replace")
    except Exception as first:
        try:
            out = subprocess.run(
                ["curl", "-sSfL", "--max-time", "180", url],
                capture_output=True, check=True,
            )
        except Exception:
            raise first
        return out.stdout.decode("utf-8", "replace")


def rows(text):
    """(first address, last address, country) for every allocated range."""
    for line in text.splitlines():
        if not line or line.startswith("#"):
            continue
        parts = line.split("|")
        # registry|cc|type|start|value|date|status|...
        if len(parts) < 7 or parts[6] not in ("allocated", "assigned"):
            continue
        cc, kind, start, value = parts[1], parts[2], parts[3], parts[4]
        if len(cc) != 2:
            continue
        try:
            if kind == "ipv4":
                first = int(ipaddress.IPv4Address(start))
                yield 4, first, first + int(value) - 1, cc
            elif kind == "ipv6":
                net = ipaddress.IPv6Network(f"{start}/{value}", strict=False)
                yield 6, int(net.network_address), int(net.broadcast_address), cc
        except (ipaddress.AddressValueError, ValueError):
            continue


def build():
    table = []
    for url in SOURCES:
        text = fetch(url)
        before = len(table)
        table.extend(rows(text))
        print(f"  {url.rsplit('/', 1)[-1]}: {len(table) - before} ranges", file=sys.stderr)
    table.sort(key=lambda r: (r[0], r[1]))
    return table


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "geo-table.tsv"
    table = build()
    with open(out, "w") as handle:
        for family, first, last, cc in table:
            handle.write(f"{family}\t{first}\t{last}\t{cc}\n")
    print(f"{len(table)} ranges -> {out}", file=sys.stderr)


# --- the lookup side, imported by summarise.py ------------------------------

class Countries:
    """Loaded once, queried per log line."""

    def __init__(self, path):
        self.starts = {4: [], 6: []}
        self.ranges = {4: [], 6: []}
        with open(path) as handle:
            for line in handle:
                family, first, last, cc = line.rstrip("\n").split("\t")
                family = int(family)
                self.starts[family].append(int(first))
                self.ranges[family].append((int(last), cc))

    def of(self, address):
        """The two-letter country for an address, or None."""
        try:
            parsed = ipaddress.ip_address(address)
        except ValueError:
            return None
        family = parsed.version
        value = int(parsed)
        index = bisect.bisect_right(self.starts[family], value) - 1
        if index < 0:
            return None
        last, cc = self.ranges[family][index]
        return cc if value <= last else None


if __name__ == "__main__":
    main()
