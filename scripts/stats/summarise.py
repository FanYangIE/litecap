#!/usr/bin/env python3
"""Turn a day of litecap.app access log into counts, and throw the log away.

What is kept is the summary: how many downloads of which version on which
platform, which countries they came from, where the visitors were referred
from, and how many distinct machines asked the update feed what the current
version is. What is not kept is anything about a particular visitor -- the
addresses arrive already truncated to a /24 (see the nginx snippet beside
this file) and are used only to look up a country and to count distinct
prefixes for that one day.

    summarise.py <logfile> [--out DIR]     write DIR/summary-YYYY-MM-DD.json
    summarise.py --report [--out DIR]      print everything collected so far
"""

import argparse
import collections
import datetime as dt
import glob
import gzip
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from build_geo_table import Countries  # noqa: E402

LINE = re.compile(
    r'^"(?P<time>[^"]*)" (?P<ip>\S+) "(?P<request>[^"]*)" (?P<status>\d+) '
    r'(?P<bytes>\d+) "(?P<referer>[^"]*)" "(?P<agent>[^"]*)"$'
)
DOWNLOAD = re.compile(
    r"^/updates/(?P<platform>macos|windows)/LiteCap-(?P<version>[0-9][^/-]*?)"
    r"(?P<kind>|-setup|-x64)\.(?:dmg|exe)$"
)
FEED = re.compile(r"^/updates/(?P<platform>macos|windows)/release\.txt$")
PAGE = re.compile(r"^/(?:(?P<lang>[a-zA-Z-]{2,7})/)?(?:index\.html)?$")
# The updater inherits the platform's default agent; on macOS that carries the
# version, which is the only place a version ever appears for a feed request.
AGENT_VERSION = re.compile(r"LiteCap/(?P<version>[0-9][0-9.]*)")
BOT = re.compile(r"bot|crawler|spider|slurp|bingpreview|headless|curl|wget|python-", re.I)


def parse(path):
    opener = gzip.open if path.endswith(".gz") else open
    with opener(path, "rt", errors="replace") as handle:
        for line in handle:
            match = LINE.match(line.rstrip("\n"))
            if match:
                yield match.groupdict()


def summarise(paths, countries):
    days = collections.defaultdict(lambda: {
        "downloads": collections.Counter(),      # "platform version kind"
        "download_countries": collections.Counter(),
        "feed_checks": collections.Counter(),    # platform
        "feed_versions": collections.Counter(),  # version seen in the agent
        "feed_machines": collections.defaultdict(set),   # platform -> prefixes
        "pages": collections.Counter(),          # language
        "page_countries": collections.Counter(),
        "referers": collections.Counter(),
        "bots": 0,
    })

    for path in paths:
        for row in parse(path):
            day = row["time"][:10]
            bucket = days[day]
            if BOT.search(row["agent"]):
                bucket["bots"] += 1
                continue
            path_only = row["request"].split(" ")[1] if " " in row["request"] else ""
            path_only = path_only.split("?")[0]
            status = int(row["status"])
            country = countries.of(row["ip"]) or "??"

            hit = DOWNLOAD.match(path_only)
            if hit and status in (200, 206):
                kind = {"": "dmg", "-setup": "installer", "-x64": "updater"}[hit["kind"]]
                bucket["downloads"][f'{hit["platform"]} {hit["version"]} {kind}'] += 1
                bucket["download_countries"][country] += 1
                continue

            hit = FEED.match(path_only)
            if hit and status == 200:
                bucket["feed_checks"][hit["platform"]] += 1
                bucket["feed_machines"][hit["platform"]].add(row["ip"])
                seen = AGENT_VERSION.search(row["agent"])
                bucket["feed_versions"][seen["version"] if seen else "unknown"] += 1
                continue

            hit = PAGE.match(path_only)
            if hit and status == 200:
                bucket["pages"][hit["lang"] or "en"] += 1
                bucket["page_countries"][country] += 1
                if row["referer"] not in ("-", ""):
                    host = row["referer"].split("/")[2] if "//" in row["referer"] else row["referer"]
                    if not host.endswith("litecap.app"):
                        bucket["referers"][host] += 1
    return days


def to_json(day, bucket):
    return {
        "date": day,
        "downloads": dict(bucket["downloads"]),
        "downloads_total": sum(bucket["downloads"].values()),
        "download_countries": dict(bucket["download_countries"]),
        "feed_checks": dict(bucket["feed_checks"]),
        "feed_versions": dict(bucket["feed_versions"]),
        # The honest name for this: distinct /24s, not distinct people. Two
        # machines behind one office router are one number here.
        "feed_distinct_prefixes": {p: len(v) for p, v in bucket["feed_machines"].items()},
        "pages": dict(bucket["pages"]),
        "page_countries": dict(bucket["page_countries"]),
        "referers": dict(bucket["referers"].most_common(25)),
        "bot_requests": bucket["bots"],
    }


def volume(summary):
    """How many requests a summary was built from, to tell a stub from a full day."""
    return (summary["downloads_total"] + sum(summary["feed_checks"].values())
            + sum(summary["pages"].values()) + summary["bot_requests"])


def report(out_dir):
    files = sorted(glob.glob(os.path.join(out_dir, "summary-*.json")))
    if not files:
        print("no summaries yet")
        return
    totals = collections.Counter()
    countries = collections.Counter()
    versions = collections.Counter()
    pages = collections.Counter()
    referers = collections.Counter()
    print(f"{'date':12} {'downloads':>10} {'feed checks':>12} {'distinct':>9} {'pages':>7}")
    for path in files:
        day = json.load(open(path))
        checks = sum(day["feed_checks"].values())
        distinct = sum(day["feed_distinct_prefixes"].values())
        print(f'{day["date"]:12} {day["downloads_total"]:>10} {checks:>12} '
              f'{distinct:>9} {sum(day["pages"].values()):>7}')
        totals.update(day["downloads"])
        countries.update(day["download_countries"])
        versions.update(day["feed_versions"])
        pages.update(day["pages"])
        referers.update(day["referers"])

    def show(title, counter, limit=12):
        if not counter:
            return
        print(f"\n{title}")
        for name, count in counter.most_common(limit):
            print(f"  {name:28} {count:>7}")

    show("downloads by build", totals)
    show("downloads by country", countries)
    show("versions seen checking for updates", versions)
    show("page views by language", pages)
    show("referred from", referers)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("logs", nargs="*")
    parser.add_argument("--out", default=os.path.join(HERE, "summaries"))
    parser.add_argument("--geo", default=os.path.join(HERE, "geo-table.tsv"))
    parser.add_argument("--report", action="store_true")
    args = parser.parse_args()

    os.makedirs(args.out, exist_ok=True)
    if args.report:
        report(args.out)
        return
    if not args.logs:
        parser.error("give a log file, or --report")

    countries = Countries(args.geo)
    days = summarise(args.logs, countries)
    today = dt.date.today().isoformat()
    for day, bucket in sorted(days.items()):
        payload = to_json(day, bucket)
        path = os.path.join(args.out, f"summary-{day}.json")
        # Today's file is rewritten as the day fills in. A past day is settled,
        # except that log rotation leaks a few minutes past midnight into the
        # previous day's file: that writes a stub for the new day, and the real
        # log for it must still win the next night. So a past day is only kept
        # when what is on disk saw at least as many requests as this log does.
        if day != today and os.path.exists(path):
            with open(path) as handle:
                if volume(json.load(handle)) >= volume(payload):
                    continue
        with open(path, "w") as handle:
            json.dump(payload, handle, indent=2, sort_keys=True)
        print(f'{path}: {payload["downloads_total"]} downloads, '
              f'{sum(payload["feed_checks"].values())} feed checks')


if __name__ == "__main__":
    main()
