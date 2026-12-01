# Fixtures

`samples/` is a small part of **Apache Hop's own samples project**, the one
Hop ships for its users to open. The files are Hop's, unchanged, with their
ASF licence headers intact; Apache Hop is licensed under the Apache License,
Version 2.0 (<https://www.apache.org/licenses/LICENSE-2.0>).

| | |
|---|---|
| Product | Apache Hop 2.20.0 |
| Taken from | `/opt/hop/config/projects/samples` in the `apache/hop:2.20.0` image, through the bench's `seed/seed-hop.sh` |
| Upstream | <https://github.com/apache/hop>, `assemblies/static/src/main/resources/config/projects/samples` |
| Taken on | 2026-12-01 |

What is here, by its path in the samples project:

| File | Why |
|---|---|
| `project-config.json` | `metadataBaseFolder` with `${PROJECT_HOME}` |
| `transforms/abort-basic.hpl` | a pipeline: three transforms, two hops, fields with a `<name>` and `<type>` of their own |
| `actions/abort.hwf` | a workflow: four actions, three hops with their flags |
| `workflows/parallel/parallel-workflow.hwf` | a workflow two folders down |
| `workflows/parallel/sample-pipeline.hpl` | a pipeline beside a workflow, in a folder named for the other kind |
| `metadata/pipeline-run-configuration/local.json` | a metadata kind with one entry |
| `metadata/workflow-run-configuration/local.json` | a second kind |

No connection (`metadata/rdbms`) is here: Hop's sample connection carries an
encoded password, and the fixture for that belongs to the test of the secret
rules (`docs/tools/etl.md` §6, §8.5), not to these.

Add a file by copying it from the same place, and add its row above.
