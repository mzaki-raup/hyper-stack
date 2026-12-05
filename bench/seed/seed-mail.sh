#!/usr/bin/env bash
# The Email activity's sample set (docs/tools/email.md §8.4), sent over SMTP
# to each running catcher of the `mail` profile: a plain message, an HTML one
# with an inline image, one with an attachment, a subject outside ASCII, one
# with Cc and Bcc, a password reset with a link, and a Korean subject and
# body. A catcher is sent only the samples it does not hold yet, told by
# subject, so a re-run doubles nothing, mail sent to a catcher by hand stays,
# and a sample added here later reaches a catcher that already holds the rest.
# The catchers keep mail in memory: a restart empties them and the next run
# fills them again.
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
from email.header import decode_header, make_header
from email.message import EmailMessage
from email.utils import formatdate, make_msgid

HOST = "127.0.0.1"
# How each product lists the mail it holds (its web port).
HOLDS = {
    "mailpit": "/api/v1/messages?limit=1000",
    "mailcatcher": "/messages",
    "mailhog": "/api/v2/messages?limit=250",
    "smtp4dev": "/api/messages?pageSize=1000",
    "inbucket": "/api/v1/mailbox/ada",
}
# A 1 x 1 PNG for the inline image.
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)


def listing(port, path):
    try:
        with urllib.request.urlopen(f"http://{HOST}:{port}{path}", timeout=10) as r:
            return json.loads(r.read() or b"null")
    except Exception:
        return None


def held(port, path):
    d = listing(port, path)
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


def key(subject):
    # One product folds a long subject, another does not: compare without spaces.
    return "".join(str(subject).split())


def subjects(port, path):
    """The subjects a catcher holds, whatever shape its list has."""
    d = listing(port, path)
    rows = d if isinstance(d, list) else []
    if isinstance(d, dict):
        for k in ("results", "messages", "items"):
            if isinstance(d.get(k), list):
                rows = d[k]
    out = set()
    for row in rows:
        s = row.get("subject", row.get("Subject"))
        if s is None:  # MailHog: the raw header, still RFC 2047
            raw = (((row.get("Content") or {}).get("Headers") or {}).get("Subject") or [""])[0]
            try:
                s = str(make_header(decode_header(raw)))
            except Exception:
                s = raw
        out.add(key(s))
    return out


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

    m = base("한국어 제목 테스트")
    m.set_content("안녕하세요, Ada 님.\n\n한글 제목과 본문이 깨지지 않는지 확인하는 메일입니다.\n\n- 벤치 드림\n")
    out.append((m, ["ada@bench.test"]))
    return out


for name in sys.argv[1:]:
    web, smtp = os.environ[name.upper()].split(":")
    have = subjects(web, HOLDS[name])
    todo = [(msg, rcpt) for msg, rcpt in samples() if key(msg["Subject"]) not in have]
    if not todo:
        print(f"{name}: holds {held(web, HOLDS[name])} message(s), every sample among them - left alone")
        continue
    for attempt in range(30):
        try:
            with smtplib.SMTP(HOST, int(smtp), timeout=10) as s:
                for msg, rcpt in todo:
                    s.send_message(msg, to_addrs=rcpt)
            break
        except OSError:
            time.sleep(2)
    else:
        print(f"{name}: SMTP on {smtp} did not answer", file=sys.stderr)
        sys.exit(1)
    time.sleep(1)
    print(f"{name}: sent {len(todo)}, holds {held(web, HOLDS[name])}")
PY
log "done"
