//! A workflow file (`.hwf`, docs/tools/etl.md §4.3.2): its actions, whose
//! places sit on the action itself, the hops of `<hops>` with their two
//! flags exactly as written, and its notepads. Read tolerantly (§8.3).

use super::{Kind, Note, Placed, child_raw, child_text, hop_elements, is_on, notes, placed_nodes};

/// One hop of `<hops>`. The flags are kept as the file has them - what
/// they draw as is the graph's reading (`graph::hop_style`), so it can be
/// corrected without reading the file again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub from: String,
    pub to: String,
    pub enabled: bool,
    pub evaluation: Option<String>,
    pub unconditional: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Workflow {
    pub actions: Vec<Placed>,
    pub hops: Vec<Hop>,
    pub notes: Vec<Note>,
}

pub fn parse(text: &str) -> Result<Workflow, String> {
    super::with_root(text, "workflow", |root| Workflow {
        actions: placed_nodes(Kind::Workflow, root),
        hops: hop_elements(root, "hops")
            .map(|h| Hop {
                from: child_text(h, "from"),
                to: child_text(h, "to"),
                enabled: is_on(h, "enabled"),
                evaluation: child_raw(h, "evaluation"),
                unconditional: child_raw(h, "unconditional"),
            })
            .collect(),
        notes: notes(root),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"<workflow>
  <name>nightly</name>
  <actions>
    <action><name>Start</name><type>SPECIAL</type><xloc>80</xloc><yloc>256</yloc><parallel>N</parallel></action>
    <action><filename>${PROJECT_HOME}/x.json</filename><name>Exists?</name><type>FILE_EXISTS</type><xloc>272</xloc><yloc>256</yloc></action>
    <action><name>Abort</name><type>ABORT</type></action>
    <action><type>DUMMY</type><xloc>1</xloc><yloc>1</yloc></action>
  </actions>
  <hops>
    <hop><from>Start</from><to>Exists?</to><evaluation>Y</evaluation><unconditional>Y</unconditional><enabled>Y</enabled></hop>
    <hop><from>Exists?</from><to>Abort</to><enabled>N</enabled><evaluation>N</evaluation><unconditional>N</unconditional></hop>
    <hop><from>Start</from><to>Abort</to></hop>
  </hops>
  <notepads>
    <notepad><note>Stops when the file is missing.</note><xloc>80</xloc><yloc>32</yloc><width>640</width><height>174</height></notepad>
  </notepads>
</workflow>"#;

    #[test]
    fn a_workflow_is_its_actions_with_the_places_on_them() {
        let w = parse(TEXT).expect("parses");
        let names: Vec<&str> = w.actions.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Start", "Exists?", "Abort"]);
        assert_eq!(w.actions[1].kind, "FILE_EXISTS");
        assert_eq!(w.actions[1].at, Some((272.0, 256.0)));
        assert_eq!(w.actions[2].at, None);
        assert_eq!(w.notes.len(), 1);
        assert_eq!((w.notes[0].w, w.notes[0].h), (640.0, 174.0));
    }

    #[test]
    fn a_hop_keeps_its_flags_as_written() {
        let w = parse(TEXT).expect("parses");
        assert_eq!(w.hops.len(), 3);
        assert!(w.hops[0].enabled);
        assert_eq!(w.hops[0].evaluation.as_deref(), Some("Y"));
        assert_eq!(w.hops[0].unconditional.as_deref(), Some("Y"));
        assert!(!w.hops[1].enabled);
        assert_eq!(w.hops[1].evaluation.as_deref(), Some("N"));
        // A hop with no flags at all: on, and both flags absent.
        assert!(w.hops[2].enabled);
        assert_eq!(w.hops[2].evaluation, None);
        assert_eq!(w.hops[2].unconditional, None);
    }

    #[test]
    fn a_pipeline_or_a_broken_file_is_an_error() {
        let e = parse("<pipeline/>").expect_err("not a workflow");
        assert!(e.contains("<pipeline>"), "{e}");
        assert!(parse("<workflow><actions>").is_err());
        assert_eq!(parse("<workflow/>"), Ok(Workflow::default()));
    }
}
