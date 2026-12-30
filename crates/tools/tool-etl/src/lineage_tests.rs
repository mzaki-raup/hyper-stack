use super::*;
use crate::hopfile;

fn vars() -> Vec<Variable> {
    let v = |name: &str, value: &str| Variable {
        name: name.into(),
        value: value.into(),
        ..Variable::default()
    };
    vec![
        v("SCHEMA", "sales"),
        v("DB_PASSWORD", "hunter2"),
        v("CONN", "warehouse"),
    ]
}

fn uses(kind: Kind, body: &str) -> Uses {
    let text = match kind {
        Kind::Pipeline => {
            format!("<pipeline><transform><name>N</name>{body}</transform></pipeline>")
        }
        Kind::Workflow => {
            format!("<workflow><actions><action><name>N</name>{body}</action></actions></workflow>")
        }
    };
    hopfile::outline_and_uses(kind, &text, &open(&vars()))
        .expect("parses")
        .1
}

/// `rw sales.orders@warehouse`, or the reason.
fn told(kind: Kind, body: &str) -> String {
    let u = uses(kind, body);
    let known = u.known.iter().map(|u| {
        format!(
            "{}{} {}@{}",
            if u.how.reads { "r" } else { "" },
            if u.how.writes { "w" } else { "" },
            u.table,
            u.connection
        )
    });
    known
        .chain(u.unread.iter().map(|(_, w)| format!("{w:?}")))
        .collect::<Vec<_>>()
        .join(", ")
}

#[test]
fn a_transforms_table_is_read_from_the_tags_hop_writes() {
    for (body, want) in [
        (
            "<type>TableInput</type><connection>c</connection><sql>SELECT * FROM a JOIN b ON 1=1</sql>",
            "r a@c, r b@c",
        ),
        (
            "<type>TableOutput</type><connection>c</connection><schema>s</schema><table>t</table>",
            "w s.t@c",
        ),
        (
            "<type>TableOutput</type><connection>c</connection><schema/><table>t</table>",
            "w t@c",
        ),
        (
            "<type>InsertUpdate</type><connection>c</connection><lookup><schema>s</schema><table>t</table></lookup>",
            "w s.t@c",
        ),
        (
            "<type>DBLookup</type><connection>c</connection><lookup><table>t</table></lookup>",
            "r t@c",
        ),
        (
            "<type>DimensionLookup</type><connection>c</connection><table>d</table><update>Y</update>",
            "rw d@c",
        ),
        (
            "<type>DimensionLookup</type><connection>c</connection><table>d</table><update>N</update>",
            "r d@c",
        ),
        (
            "<type>OraBulkLoader</type><connection>c</connection><shema>s</shema><table>t</table>",
            "w s.t@c",
        ),
        (
            "<type>SnowflakeBulkLoader</type><connection>c</connection><target_schema>s</target_schema><target_table>t</target_table>",
            "w s.t@c",
        ),
        (
            "<type>ExecSql</type><connection>c</connection><sql>DELETE FROM a; INSERT INTO b SELECT * FROM x</sql>",
            "w a@c, w b@c, r x@c",
        ),
        ("<type>FilterRows</type>", ""),
    ] {
        assert_eq!(told(Kind::Pipeline, body), want, "{body}");
    }
}

#[test]
fn an_actions_tables_too() {
    for (body, want) in [
        (
            "<type>SQL</type><connection>c</connection><sql>TRUNCATE TABLE t</sql><sqlfromfile>N</sqlfromfile>",
            "w t@c",
        ),
        (
            "<type>TRUNCATE_TABLES</type><connection>c</connection><fields><field><name>a</name><schemaname>s</schemaname></field><field><name>b</name></field></fields>",
            "w s.a@c, w b@c",
        ),
        (
            "<type>WAIT_FOR_SQL</type><connection>c</connection><schemaname>s</schemaname><tablename>t</tablename><is_custom_sql>N</is_custom_sql>",
            "r s.t@c",
        ),
        (
            "<type>WAIT_FOR_SQL</type><connection>c</connection><tablename>t</tablename><is_custom_sql>Y</is_custom_sql><custom_sql>SELECT 1 FROM z</custom_sql>",
            "r z@c",
        ),
        ("<type>SPECIAL</type>", ""),
    ] {
        assert_eq!(told(Kind::Workflow, body), want, "{body}");
    }
}

#[test]
fn what_cannot_be_read_says_why() {
    for (kind, body, want) in [
        (
            Kind::Pipeline,
            "<type>TableOutput</type><connection>c</connection><table>t</table><tablename_in_field>Y</tablename_in_field>",
            "FromField",
        ),
        (
            Kind::Pipeline,
            "<type>TableInput</type><connection>c</connection><sql>SELECT 1 FROM t</sql><sql_from_file>Y</sql_from_file>",
            "FromFile",
        ),
        (
            Kind::Pipeline,
            "<type>TableInput</type><connection>c</connection><sql/>",
            "Empty",
        ),
        (
            Kind::Pipeline,
            "<type>TableInput</type><sql>SELECT 1</sql>",
            "NoTable",
        ),
        (Kind::Pipeline, "<type>TableOutput</type><table/>", "Empty"),
        (Kind::Pipeline, "<type>ExecSqlRow</type>", "FromField"),
        (
            Kind::Pipeline,
            "<type>BrandNew</type><connection>c</connection>",
            "Type",
        ),
        (
            Kind::Workflow,
            "<type>TRUNCATE_TABLES</type><arg_from_previous>Y</arg_from_previous>",
            "FromResult",
        ),
    ] {
        assert_eq!(told(kind, body), want, "{body}");
    }
}

#[test]
fn a_projects_variable_is_put_into_a_name_and_a_secret_one_never() {
    assert_eq!(
        told(
            Kind::Pipeline,
            "<type>TableOutput</type><connection>${CONN}</connection><schema>${SCHEMA}</schema><table>orders_${YEAR}</table>"
        ),
        "w sales.orders_${YEAR}@warehouse",
        "a variable the project does not set stays as written"
    );
    let u = uses(
        Kind::Pipeline,
        "<type>TableInput</type><connection>c</connection><sql>SELECT * FROM ${DB_PASSWORD}</sql>",
    );
    assert!(!format!("{u:?}").contains("hunter2"));
}

#[test]
fn a_projects_uses_are_put_together_by_table_and_connection() {
    let one = |node: &str, table: &str, connection: &str, how| Use {
        node: node.into(),
        connection: connection.into(),
        table: table.into(),
        how,
    };
    let l = Lineage::of(
        [
            (
                "a.hpl".to_string(),
                Some(Uses {
                    known: vec![
                        one("In", "Orders", "c", READS),
                        one("Sql", "orders", "c", READS),
                        one("Sql", "orders", "c", WRITES),
                        one("Out", "orders", "other", WRITES),
                    ],
                    unread: vec![("Row".into(), Why::FromField)],
                }),
            ),
            ("b.hpl".to_string(), None),
        ]
        .into_iter(),
    );
    let told: Vec<_> = l
        .tables
        .iter()
        .map(|t| (t.name.as_str(), t.connection.as_str(), t.places.len()))
        .collect();
    assert_eq!(told, [("Orders", "c", 2), ("orders", "other", 1)]);
    assert_eq!(l.tables[0].places[1].how, BOTH);
    assert_eq!(
        l.unread,
        [
            ("a.hpl".to_string(), "Row".to_string(), Why::FromField),
            ("b.hpl".to_string(), String::new(), Why::File)
        ]
    );
}
