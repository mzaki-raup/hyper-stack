//! A pipeline file (`.hpl`, docs/tools/etl.md §4.3.1): its transforms with
//! the places `<GUI>` gives them, the hops of `<order>`, the error handling
//! of `<transform_error_handling>`, and its notepads. Read tolerantly
//! (§8.3): an unknown element is ignored and an unknown type kept.

use super::{Kind, Note, Placed, child, child_text, hop_elements, is_on, notes, placed_nodes};

/// One hop of `<order>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub from: String,
    pub to: String,
    pub enabled: bool,
    /// The hop carries its source's error rows: an enabled entry of
    /// `<transform_error_handling>` names the same two transforms.
    pub error: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pipeline {
    pub transforms: Vec<Placed>,
    pub hops: Vec<Hop>,
    pub notes: Vec<Note>,
}

pub fn parse(text: &str) -> Result<Pipeline, String> {
    super::with_root(text, "pipeline", |root| {
        let mut hops: Vec<Hop> = hop_elements(root, "order")
            .map(|h| Hop {
                from: child_text(h, "from"),
                to: child_text(h, "to"),
                enabled: is_on(h, "enabled"),
                error: false,
            })
            .collect();
        // Error handling is not a hop of its own: it marks the hop that
        // already joins the source to the transform taking its error rows.
        let handlers = child(root, "transform_error_handling")
            .into_iter()
            .flat_map(|h| h.children())
            .filter(|c| c.has_tag_name("error") && is_on(*c, "is_enabled"));
        for handler in handlers {
            let source = child_text(handler, "source_transform");
            let target = child_text(handler, "target_transform");
            if target.is_empty() {
                continue;
            }
            for hop in &mut hops {
                hop.error |= hop.from == source && hop.to == target;
            }
        }
        Pipeline {
            transforms: placed_nodes(Kind::Pipeline, root),
            hops,
            notes: notes(root),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<pipeline>
  <info><name>load</name></info>
  <notepads>
    <notepad>
      <note>Reads the customers
and keeps the paying ones</note>
      <xloc>144</xloc><yloc>32</yloc><width>388</width><heigth>27</heigth>
    </notepad>
    <notepad><note>   </note><xloc>0</xloc><yloc>0</yloc></notepad>
    <notepad><note>Placed by hand</note></notepad>
  </notepads>
  <order>
    <hop><from>Read</from><to>Filter</to><enabled>Y</enabled></hop>
    <hop><from>Filter</from><to>Write</to></hop>
    <hop><from>Filter</from><to>Log</to><enabled>N</enabled></hop>
    <hop><from>Write</from><to>Rejects</to><enabled>Y</enabled></hop>
  </order>
  <transform>
    <name>Read</name><type>TableInput</type>
    <fields><field><name>id</name><type>Integer</type></field></fields>
    <GUI><xloc>160</xloc><yloc>176</yloc></GUI>
  </transform>
  <transform><name>Filter</name><type>FilterRows</type><GUI><xloc>304</xloc><yloc>176</yloc></GUI></transform>
  <transform><name>Write</name><type>TableOutput</type><GUI><xloc>448</xloc><yloc>176</yloc></GUI></transform>
  <transform><name>Log</name><type>WriteToLog</type><GUI><xloc>448</xloc></GUI></transform>
  <transform><name>Rejects</name><type>SomethingNew</type></transform>
  <transform><type>Dummy</type></transform>
  <transform_error_handling>
    <error><source_transform>Write</source_transform><target_transform>Rejects</target_transform><is_enabled>Y</is_enabled></error>
    <error><source_transform>Read</source_transform><target_transform>Filter</target_transform><is_enabled>N</is_enabled></error>
    <error><source_transform>Filter</source_transform><target_transform/><is_enabled>Y</is_enabled></error>
  </transform_error_handling>
  <something_newer_hop_versions_add/>
</pipeline>"#;

    #[test]
    fn a_pipeline_is_its_transforms_with_their_places() {
        let p = parse(TEXT).expect("parses");
        let names: Vec<&str> = p.transforms.iter().map(|t| t.name.as_str()).collect();
        // The nameless transform is left out; a field's <name> is no transform.
        assert_eq!(names, ["Read", "Filter", "Write", "Log", "Rejects"]);
        assert_eq!(p.transforms[0].kind, "TableInput");
        assert_eq!(p.transforms[0].at, Some((160.0, 176.0)));
        // Half a place is no place, and neither is no <GUI> at all.
        assert_eq!(p.transforms[3].at, None);
        assert_eq!(p.transforms[4].at, None);
        // A type this reader has never heard of is kept as written.
        assert_eq!(p.transforms[4].kind, "SomethingNew");
    }

    #[test]
    fn hops_carry_whether_they_are_on_and_whether_they_take_errors() {
        let p = parse(TEXT).expect("parses");
        let hop = |from: &str, to: &str| {
            p.hops
                .iter()
                .find(|h| h.from == from && h.to == to)
                .expect("the hop")
        };
        assert!(hop("Read", "Filter").enabled);
        assert!(
            hop("Filter", "Write").enabled,
            "no flag is Hop's default: on"
        );
        assert!(!hop("Filter", "Log").enabled);
        assert!(hop("Write", "Rejects").error);
        // A handler that is off, or names no target, marks nothing.
        assert!(!hop("Read", "Filter").error);
        assert!(!hop("Filter", "Write").error);
    }

    #[test]
    fn notepads_keep_their_lines_and_the_old_spelling_of_height() {
        let p = parse(TEXT).expect("parses");
        // The blank notepad is left out; one with no place is read at the
        // origin.
        assert_eq!(p.notes.len(), 2);
        assert_eq!((p.notes[1].x, p.notes[1].y), (0.0, 0.0));
        let note = &p.notes[0];
        assert_eq!(note.text, "Reads the customers\nand keeps the paying ones");
        assert_eq!((note.x, note.y, note.w, note.h), (144.0, 32.0, 388.0, 27.0));
    }

    #[test]
    fn a_workflow_or_a_broken_file_is_an_error() {
        let e = parse("<workflow/>").expect_err("not a pipeline");
        assert!(e.contains("<workflow>"), "{e}");
        assert!(parse("<pipeline><order>").is_err());
        // An empty pipeline is a pipeline.
        assert_eq!(parse("<pipeline/>"), Ok(Pipeline::default()));
    }
}
