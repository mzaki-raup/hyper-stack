#!/usr/bin/env bash
# The Email activity's sample set (docs/tools/email.md §8.4), sent over SMTP
# to each running catcher of the `mail` profile: a plain message, an HTML one
# with an inline image, one with an attachment, a subject outside ASCII, one
# with Cc and Bcc, and a password reset with a link. The catchers keep mail in
# memory, so a server that already holds mail is left alone (a re-run does not
# double it; a restart empties them and the next run fills them again).
# Addresses are in the reserved .test domain; the reset token is a placeholder.
SEED_NAME=mail
source "$(dirname "$0")/lib.sh"

targets=""
for svc in mailpit mailcatcher mailhog smtp4dev inbucket; do
  if running "$svc"; then targets="$targets $svc"; else log "$svc not running - skipped"; fi
done
[ -n "$targets" ] || exit 0

MAILPIT="${MAILPIT_PORT:-8025}:${MAILPIT_SMTP_PORT:-1025}" \
MAILCATCHER="${MAILCATCHER_PORT:-1080}:${MAILCATCHER_SMTP_PORT:-1026}" \
MAILHOG="${MAILHOG_PORT:-8026}:${MAILHOG_SMTP_PORT:-1027}" \
SMTP4DEV="${SMTP4DEV_PORT:-5080}:${SMTP4DEV_SMTP_PORT:-2525}" \
INBUCKET="${INBUCKET_PORT:-9002}:${INBUCKET_SMTP_PORT:-2500}" \
python3 - $targets <<'PY'
import base64, json, os, smtplib, sys, time, urllib.request
from email.message import EmailMessage
from email.utils import formatdate, make_msgid

HOST = "127.0.0.1"
# How each product says how much mail it holds (its web port).
HOLDS = {
    "mailpit": "/api/v1/messages?limit=1",
    "mailcatcher": "/messages",
    "mailhog": "/api/v2/messages?limit=1",
    "smtp4dev": "/api/messages",
    "inbucket": "/api/v1/mailbox/ada",
}
# A 1 x 1 PNG for the inline image.
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)


def held(port, path):
    try:
        with urllib.request.urlopen(f"http://{HOST}:{port}{path}", timeout=10) as r:
            d = json.loads(r.read() or b"null")
    except Exception:
        return 0
    if isinstance(d, list):
        return len(d)
    if isinstance(d, dict):
        for k in ("total", "rowCount", "messages_count"):
            if isinstance(d.get(k), int):
                return d[k]
        for k in ("results", "messages", "items"):
            if isinstance(d.get(k), list):
                return len(d[k])
    return 0


def base(subject, to="ada@bench.test"):
    m = EmailMessage()
    m["From"] = "HyperStack Bench <noreply@bench.test>"
    m["To"] = to
    m["Subject"] = subject
    m["Date"] = formatdate(localtime=False)
    m["Message-ID"] = make_msgid(domain="bench.test")
    return m


def samples():
    out = []
    m = base("Welcome to the bench")
    m.set_content("Hello Ada,\n\nThis is a plain text message from the HyperStack bench.\n\n- The Bench\n")
    out.append((m, ["ada@bench.test"]))

    m = base("Your weekly report (HTML)")
    cid = make_msgid(domain="bench.test")[1:-1]
    m.set_content("Your weekly report. View it in an HTML mail client.")
    m.add_alternative(
        f"<html><body><h1>Weekly report</h1><p>Orders: <b>42</b></p>"
        f"<p><img src=\"cid:{cid}\" alt=\"chart\"></p>"
        f"<p><a href=\"https://bench.test/reports/weekly\">Open the report</a></p></body></html>",
        subtype="html",
    )
    m.get_payload()[1].add_related(PNG, maintype="image", subtype="png", cid=f"<{cid}>", filename="chart.png")
    out.append((m, ["ada@bench.test"]))

    m = base("Invoice 2026-0042 attached")
    m.set_content("Please find the invoice attached.\n")
    m.add_attachment(
        b"item,qty,price\nMonitor Arm,1,49.90\nUSB Microphone,2,79.00\n",
        maintype="text", subtype="csv", filename="invoice-2026-0042.csv",
    )
    out.append((m, ["ada@bench.test"]))

    m = base("Ünïcödé subject – café ☕ 日本語")
    m.set_content("A subject outside ASCII, encoded by RFC 2047.\nGrüße aus München.\n")
    out.append((m, ["ada@bench.test"]))

    m = base("Team meeting on Friday")
    m["Cc"] = "barbara@bench.test, dennis@bench.test"
    m.set_content("Hi all,\n\nThe team meeting moves to Friday 10:00.\n")
    out.append((m, ["ada@bench.test", "barbara@bench.test", "dennis@bench.test", "linus@bench.test"]))

    m = base("Reset your password")
    m.set_content(
        "Someone asked to reset the password of ada@bench.test.\n\n"
        "Reset it here: https://bench.test/reset?token=demo-reset-token-0001\n\n"
        "If it was not you, ignore this message.\n"
    )
    m.add_alternative(
        "<p>Someone asked to reset the password of ada@bench.test.</p>"
        "<p><a href=\"https://bench.test/reset?token=demo-reset-token-0001\">Reset your password</a></p>",
        subtype="html",
    )
    out.append((m, ["ada@bench.test"]))
    return out


for name in sys.argv[1:]:
    web, smtp = os.environ[name.upper()].split(":")
    n = held(web, HOLDS[name])
    if n:
        print(f"{name}: holds {n} message(s) - left alone")
        continue
    for attempt in range(30):
        try:
            with smtplib.SMTP(HOST, int(smtp), timeout=10) as s:
                for msg, rcpt in samples():
                    s.send_message(msg, to_addrs=rcpt)
            break
        except OSError:
            time.sleep(2)
    else:
        print(f"{name}: SMTP on {smtp} did not answer", file=sys.stderr)
        sys.exit(1)
    time.sleep(1)
    print(f"{name}: sent 6, holds {held(web, HOLDS[name])}")
PY
log "done"
