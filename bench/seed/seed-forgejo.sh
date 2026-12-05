#!/usr/bin/env bash
# Forgejo: the admin user, an access token for HyperStack, repository
# <admin>/demo (README, a workflow_dispatch workflow with inputs, branch dev,
# an issue), and the forgejo-runner registered with the `docker:host` label.
# Also, for the Git activity's forge views: labels `bug` and `enhancement`, an
# issue wearing `bug`, branches `coupon-codes` and `search-filters` with one
# commit each, an open pull request from the first and a draft (WIP) one from
# the second, and two commit statuses on the head of main (`ci/build` success,
# `ci/lint` failure), each with a target URL on this Forgejo. Everything is
# looked up before it is created, so a re-run adds nothing.
SEED_NAME=forgejo
source "$(dirname "$0")/lib.sh"
running forgejo || { log "not running - skipped"; exit 0; }
wait_healthy forgejo

U=$FORGEJO_ADMIN_USER
fj() { dc exec -T -u git forgejo forgejo "$@"; }

if fj admin user list | awk 'NR > 1 { print $2 }' | grep -qx "$U"; then
  fj admin user change-password --username "$U" --password "$FORGEJO_ADMIN_PASSWORD" --must-change-password=false >/dev/null
else
  fj admin user create --admin --username "$U" --password "$FORGEJO_ADMIN_PASSWORD" \
    --email "$FORGEJO_ADMIN_EMAIL" --must-change-password=false >/dev/null
fi

API="http://$H:${FORGEJO_PORT:-3000}/api/v1"
A=(-s -u "$U:$FORGEJO_ADMIN_PASSWORD" -H 'Content-Type: application/json')

if [ ! -s "$STATE_DIR/forgejo-token" ]; then
  token=$(fj admin user generate-access-token --username "$U" --token-name "hyperstack-$(date +%s)" --scopes all --raw | tr -d '\r\n')
  save_state forgejo-token "$token"
fi

if [ "$(curl "${A[@]}" -o /dev/null -w '%{http_code}' "$API/repos/$U/demo")" != 200 ]; then
  curl "${A[@]}" -f -o /dev/null -X POST "$API/user/repos" \
    -d '{"name":"demo","auto_init":true,"default_branch":"main","readme":"Default"}'
fi
if [ "$(curl "${A[@]}" -o /dev/null -w '%{http_code}' "$API/repos/$U/demo/contents/.forgejo/workflows/build.yml")" != 200 ]; then
  content=$(base64 < "$DATA_DIR/forgejo/build.yml" | tr -d '\n')
  curl "${A[@]}" -f -o /dev/null -X POST "$API/repos/$U/demo/contents/.forgejo/workflows/build.yml" \
    -d "{\"content\":\"$content\",\"message\":\"ci: a build workflow with inputs\",\"branch\":\"main\"}"
fi
if [ "$(curl "${A[@]}" -o /dev/null -w '%{http_code}' "$API/repos/$U/demo/branches/dev")" != 200 ]; then
  curl "${A[@]}" -f -o /dev/null -X POST "$API/repos/$U/demo/branches" -d '{"new_branch_name":"dev","old_branch_name":"main"}'
fi
if ! curl "${A[@]}" "$API/repos/$U/demo/issues?state=all&type=issues" | grep -q '"title":"Flaky test'; then
  curl "${A[@]}" -f -o /dev/null -X POST "$API/repos/$U/demo/issues" \
    -d '{"title":"Flaky test in the cart suite","body":"`cart::add` fails about one run in ten."}'
fi

R="$API/repos/$U/demo"
post() { curl "${A[@]}" -f -o /dev/null -X POST "$@"; }

# Labels, and an issue wearing one.
label_id() { curl "${A[@]}" "$R/labels" | grep -o "\"id\":[0-9]*,\"name\":\"$1\"" | grep -o '[0-9]*' | head -1; }
[ -n "$(label_id bug)" ] || post "$R/labels" -d '{"name":"bug","color":"#ee0701","description":"Something is not working"}'
[ -n "$(label_id enhancement)" ] || post "$R/labels" -d '{"name":"enhancement","color":"#84b6eb","description":"A new feature or a request"}'
if ! curl "${A[@]}" "$R/issues?state=all&type=issues" | grep -q '"title":"Cart total is wrong after a coupon"'; then
  post "$R/issues" -d "{\"title\":\"Cart total is wrong after a coupon\",\"body\":\"A 10 % coupon takes 10 off the total, whatever the currency.\",\"labels\":[$(label_id bug)]}"
fi

# A branch with one commit (the file is created on a new branch off main), and
# a pull request from it into main. A title starting "WIP:" makes it a draft.
pull() { # branch, file, commit message, title, body, label
  local branch=$1 file=$2 message=$3 title=$4 body=$5 label=$6 content
  if [ "$(curl "${A[@]}" -o /dev/null -w '%{http_code}' "$R/branches/$branch")" != 200 ]; then
    content=$(printf '# %s\n\n%s\n' "$title" "$body" | base64 | tr -d '\n')
    post "$R/contents/$file" \
      -d "{\"content\":\"$content\",\"message\":\"$message\",\"branch\":\"main\",\"new_branch\":\"$branch\"}"
  fi
  if ! curl "${A[@]}" "$R/pulls?state=all" | grep -q "\"title\":\"$title\""; then
    post "$R/pulls" \
      -d "{\"head\":\"$branch\",\"base\":\"main\",\"title\":\"$title\",\"body\":\"$body\",\"labels\":[$(label_id "$label")]}"
  fi
}
pull coupon-codes docs/coupons.md 'docs: describe coupon codes' 'Add coupon codes' \
  'A percentage or a fixed amount, one coupon per order.' enhancement
pull search-filters docs/search.md 'docs: sketch the search filters' 'WIP: Search filters' \
  'Not ready: the price range is still missing.' enhancement

# Commit statuses on the head of the default branch, as a CI system posts them.
sha=$(curl "${A[@]}" "$R/branches/main" | grep -o '"commit":{"id":"[0-9a-f]*' | grep -o '[0-9a-f]*$')
if [ -n "$sha" ]; then
  web="http://$BENCH_HOST:${FORGEJO_PORT:-3000}/$U/demo"
  have=$(curl "${A[@]}" "$R/commits/$sha/statuses")
  status() { # context, state, description, target URL
    case "$have" in *"\"context\":\"$1\""*) return 0 ;; esac
    post "$R/statuses/$sha" -d "{\"context\":\"$1\",\"state\":\"$2\",\"description\":\"$3\",\"target_url\":\"$4\"}"
  }
  status ci/build success 'The build passed' "$web/actions"
  status ci/lint failure 'Two warnings are treated as errors' "$web/src/commit/$sha"
else
  warn "no head commit found on main - commit statuses skipped"
fi

if running forgejo-runner && ! dc exec -T forgejo-runner test -f /data/.runner; then
  reg=$(fj actions generate-runner-token | tr -d '\r\n')
  dc exec -T forgejo-runner forgejo-runner register --no-interactive --instance http://forgejo:3000 \
    --token "$reg" --name hs-runner --labels docker:host >/dev/null
  log "runner registered (it starts within 15 s)"
fi

log "repo $U/demo ready (labels, 2 pull requests, 2 commit statuses on main); token in .state/forgejo-token"
