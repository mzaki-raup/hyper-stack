# Hop Server answers

Answers recorded on 2026-12-08 from the bench's Hop Server (Apache Hop
2.20.0, profile `etl`, project `samples`), as the server sent them. The
model's tests read them (`src/server/model.rs`), so the parser is held to
what a real server says, not to what the manual says.

| File | The call |
|---|---|
| `status.json` | `GET /hop/status/?json=Y` |
| `pipeline-status.json` | `GET /hop/pipelineStatus/?name=&id=&from=0&json=Y` |
| `pipeline-status-from.json` | the same with `from` set to the last line: an empty log |
| `workflow-status.json` | `GET /hop/workflowStatus/?name=&id=&from=0&json=Y` |
| `exec-pipeline.json`, `exec-workflow.json` | `execPipeline` and `execWorkflow` after a run that ended well |
| `exec-missing.json` | `execPipeline` for a file the server does not have (HTTP 500, a stack trace in `message`) |
| `stop-pipeline.json`, `stop-workflow.json`, `stop-missing.json` | `stopPipeline`, `stopWorkflow`, and a stop of a name the server does not know |
| `not-found.html` | a status asked for a name the server does not know (HTTP 200, HTML) |
| `unauthorised.html` | any call without a credential (HTTP 401) |
| `api-v1.json` | `GET /hop/api/v1/metadata/types` |

Nothing in them names the bench: the host's kernel version in
`status.json` was replaced with `6.8.0-generic`, and no answer holds a
credential or an address. Record a new one the same way, and read it
through before committing it.
