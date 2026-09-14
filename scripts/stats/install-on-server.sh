#!/usr/bin/env bash
# Turn on litecap.app statistics. Run as root on the web server.
#
# Three things, all reversible and none of them touching what is served:
#   1. nginx logs litecap.app to its own file, with the client address
#      truncated to a /24 before it is written (see the map in the snippet).
#   2. /opt/litecap-stats holds the summariser and a country table built from
#      the regional registries' own published delegations.
#   3. cron rolls yesterday's log into a small JSON summary and refreshes the
#      country table weekly. The raw log then expires with logrotate.
#
# Other sites share this nginx. Nothing here touches their configuration, and
# the vhost is backed up and restored if `nginx -t` does not pass.

set -euo pipefail

VHOST=/usr/local/nginx/conf/vhost/litecap.app.conf
NGINX=/usr/local/nginx/sbin/nginx
DEST=/opt/litecap-stats
LOG=/home/wwwlogs/litecap.access.log
HERE="$(cd "$(dirname "$0")" && pwd)"

[[ $EUID -eq 0 ]] || { echo "run as root" >&2; exit 1; }
[[ -f "$VHOST" ]] || { echo "no vhost at $VHOST" >&2; exit 1; }

echo "==> installing the summariser into $DEST"
mkdir -p "$DEST/summaries"
cp "$HERE/build_geo_table.py" "$HERE/summarise.py" "$DEST/"
chmod +x "$DEST"/*.py

if [[ ! -s "$DEST/geo-table.tsv" ]]; then
    echo "==> building the country table (a few MB from the five registries)"
    python3 "$DEST/build_geo_table.py" "$DEST/geo-table.tsv"
fi

if grep -q "log_format litecap" "$VHOST"; then
    echo "==> nginx already logging litecap.app; leaving it alone"
else
    BACKUP="$VHOST.bak-$(date +%Y%m%d-%H%M%S)"
    cp -p "$VHOST" "$BACKUP"
    echo "==> patching nginx (backup: $BACKUP)"
    python3 - "$VHOST" "$HERE/nginx-litecap-logging.conf" <<'PY'
import sys
vhost, snippet = sys.argv[1], sys.argv[2]
text = open(vhost).read()
# Everything after the comment header of the snippet: the map and log_format.
directives = "".join(
    line for line in open(snippet) if not line.lstrip().startswith("#")
).strip() + "\n\n"
# The TLS server is the second of the two, so the second `access_log off;` is
# the one to replace. Splitting rather than regex: there are exactly two and
# the order in the file is the order they are listened on.
parts = text.split("access_log off;")
if len(parts) != 3:
    raise SystemExit(f"expected two `access_log off;`, found {len(parts) - 1}; not touching it")
text = directives + parts[0] + "access_log off;" + parts[1] \
     + "access_log /home/wwwlogs/litecap.access.log litecap;" + parts[2]
open(vhost, "w").write(text)
PY
    if ! "$NGINX" -t; then
        echo "!! nginx rejected the config; restoring $BACKUP" >&2
        cp -p "$BACKUP" "$VHOST"
        "$NGINX" -t
        exit 1
    fi
    "$NGINX" -s reload
    echo "==> nginx reloaded"
fi

touch "$LOG" && chown www:root "$LOG"

echo "==> installing the cron jobs"
cat > /etc/cron.d/litecap-stats <<CRON
# Roll yesterday's log into a summary, then let logrotate expire the log.
30 0 * * * root /usr/bin/python3 $DEST/summarise.py $LOG.1 --out $DEST/summaries --geo $DEST/geo-table.tsv >/dev/null 2>&1
# The registries publish daily; weekly is plenty for country lookups.
15 4 * * 1 root /usr/bin/python3 $DEST/build_geo_table.py $DEST/geo-table.tsv >/dev/null 2>&1
CRON
chmod 644 /etc/cron.d/litecap-stats

cat <<DONE

Statistics are on.

  log      $LOG          (addresses truncated to /24, expires with logrotate)
  data     $DEST/summaries/summary-YYYY-MM-DD.json
  report   python3 $DEST/summarise.py --report --out $DEST/summaries

Nothing is published: the summaries live outside the web root and no page on
litecap.app links to them.
DONE
