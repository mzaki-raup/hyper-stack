#!/usr/bin/env bash
# Apache Hop: copies Hop's own sample projects (pipelines .hpl, workflows .hwf,
# metadata) out of the image into .state/hop-samples, the files the ETL
# activity's phase 1 reads (docs/tools/etl.md §8.4; they carry the ASF licence
# headers, so vendor them with their provenance if they are committed), and
# runs one sample pipeline to show the runtime works. Re-running copies again.
# Hop Server (the hop-server service, FEAT-0142), when it runs: one sample
# pipeline is run on it with hop-run and a remote run configuration, so its
# status page lists a finished pipeline. The server keeps runs in memory; a
# re-run adds nothing while the pipeline is still listed.
SEED_NAME=hop
source "$(dirname "$0")/lib.sh"

# Hop Server: the server metadata `hs-bench` and the remote run configuration
# `hs-remote` are written into the container's own copy of the samples project
# (gone with the container, written again here). They name the user and the
# password as variables, which hop-run gets as system properties from the
# container's environment, so neither is written to a file or passed from here.
seed_server() {
  local sid meta=/opt/hop/config/projects/samples/metadata
  local url="http://$H:${HOP_SERVER_PORT:-8182}/hop/status/?xml=Y" name=add-constants
  local auth=(-u "${HOP_SERVER_USER:-hop}:$HOP_SERVER_PASSWORD")
  wait_http "$url" 36 "${auth[@]}" || return 1
  if curl -s "${auth[@]}" "$url" | grep -A2 "<pipeline_name>$name</pipeline_name>" | grep -q '<status_desc>Finished'; then
    log "Hop Server already lists $name as Finished - left alone"
    return 0
  fi
  sid=$(dc ps -q hop-server)
  docker exec -i "$sid" sh -c "cat > $meta/server/hs-bench.json" <<'JSON'
{
  "webAppName": "",
  "sslMode": false,
  "proxyPort": "",
  "hostname": "localhost",
  "nonProxyHosts": "",
  "password": "${HS_HOP_PASS}",
  "port": "8080",
  "name": "hs-bench",
  "proxyHostname": "",
  "username": "${HS_HOP_USER}"
}
JSON
  docker exec -i "$sid" sh -c "cat > $meta/pipeline-run-configuration/hs-remote.json" <<'JSON'
{
  "engineRunConfiguration": {
    "Remote": {
      "hop_server": "hs-bench",
      "run_config": "local",
      "export_resources": false,
      "named_resources_source_folder": "",
      "named_resources_target_folder": "",
      "server_poll_delay": "1000",
      "server_poll_interval": "2000"
    }
  },
  "name": "hs-remote",
  "configurationVariables": [],
  "description": "Runs on the bench Hop Server (seed/seed-hop.sh)",
  "defaultSelection": false
}
JSON
  if docker exec "$sid" sh -c "cd /opt/hop && HOP_OPTIONS=\"-Xmx256m -DHS_HOP_USER=\$HOP_SERVER_USER -DHS_HOP_PASS=\$HOP_SERVER_PASS\" ./hop-run.sh --file=config/projects/samples/transforms/$name.hpl --runconfig=hs-remote --project=samples --level=Basic" >"$STATE_DIR/hop-server-run.log" 2>&1; then
    log "Hop Server ran $name.hpl (run configuration hs-remote): ok"
  else
    warn "hop-run did not finish $name.hpl on Hop Server: $(tail -3 "$STATE_DIR/hop-server-run.log" | tr '\n' ' ')"
    return 1
  fi
}

rc=0
if running hop-server; then seed_server || rc=1; else log "hop-server not running - skipped"; fi
running hop || { log "hop not running - skipped"; exit $rc; }

dest="$STATE_DIR/hop-samples"
rm -rf "$dest"
mkdir -p "$dest"
id=$(dc ps -q hop)
src=""
for cand in /opt/hop/config/projects/samples /usr/local/tomcat/webapps/ROOT/config/projects/samples; do
  docker exec "$id" test -d "$cand" 2>/dev/null && { src=$cand; break; }
done
if [ -z "$src" ]; then
  src=$(docker exec "$id" sh -c 'find / -type d -path "*/projects/samples" 2>/dev/null | head -1')
fi
[ -n "$src" ] || { warn "no samples project found in the image"; exit 1; }
docker cp "$id:$src/." "$dest/" >/dev/null
hpl=$(find "$dest" -name '*.hpl' | wc -l)
hwf=$(find "$dest" -name '*.hwf' | wc -l)
log "copied $src to .state/hop-samples: $hpl pipelines, $hwf workflows"

# Run one: Hop's own "hello world" style pipeline, with the samples project.
sample=$(docker exec "$id" sh -c "find $src -name '*.hpl' -path '*transforms*' | head -1")
if [ -n "$sample" ]; then
  if docker exec "$id" sh -c "cd /opt/hop && ./hop-run.sh --file='$sample' --runconfig=local --project=samples --level=Basic" >"$STATE_DIR/hop-run.log" 2>&1; then
    log "ran $(basename "$sample"): ok"
  else
    warn "hop-run did not finish on $(basename "$sample") - the samples are copied all the same: $(tail -3 "$STATE_DIR/hop-run.log" | tr '\n' ' ')"
  fi
fi
exit $rc
