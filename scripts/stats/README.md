# litecap.app statistics

What is collected, and what deliberately is not.

## Collected

nginx writes one line per request to `litecap.app`, with the client address
**truncated before it is written**: an IPv4 client is logged as its `/24`, an
IPv6 one as its `/32`. That is enough to look up a country and not enough to
identify a visitor. No cookies, no query strings, no fingerprinting.

`summarise.py` rolls a day of that into one small JSON file and the raw log
then expires with logrotate. Each day records:

- **downloads**, split by platform, version and kind — the file names carry all
  three, so nothing had to be added to the app to learn this
- **countries**, from the truncated address
- **update-feed checks**, and how many distinct `/24`s made them
- **versions seen checking for updates** — free on macOS, where `NSURLSession`
  sends `LiteCap/<version> CFNetwork/… Darwin/…` by default
- **page views by language**, and where visitors were referred from

## Not collected

Nothing is asked of the application. LiteCap still reaches the network only
when it checks for updates, and that request is one it was making anyway. No
identifier is generated, stored or sent, and nothing here can follow one
machine across two days: the distinct-prefix count is computed within a single
day's log and only the total survives.

## What the numbers do not mean

`feed_distinct_prefixes` is the closest thing here to "how many people use
LiteCap", and it is not that. It counts network prefixes that asked for the
manifest on one day — an office behind one router is 1, a laptop on two
networks is 2, and anyone who never opens the menu is 0. Read it as a floor
that moves in the right direction, not a user count.

## Install

    scp -r scripts/stats root@<server>:/tmp/litecap-stats
    ssh root@<server> 'bash /tmp/litecap-stats/install-on-server.sh'

It backs the vhost up, runs `nginx -t` before reloading, and puts the backup
back if the test fails. Other sites on that nginx are untouched.

## Read it

    ssh root@<server> 'python3 /opt/litecap-stats/summarise.py --report --out /opt/litecap-stats/summaries'

The summaries live outside the web root; nothing on litecap.app links to them.
