//! The tests of a file, found in its syntax tree (editor.md §18.10). Only
//! what can hold a test is walked - modules, classes - never the bodies of
//! functions, so a call costs what the file's items do.

use ropey::Rope;
use tree_sitter::Node;

/// A test, or a module or class with tests in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestMark {
    /// The 0-based line its name is on.
    pub line: usize,
    /// What a runner calls it, without what only the file's place says:
    /// `tests::adds` in Rust, `com.shop.CartTest#adds` in Java, where the
    /// class alone is the group.
    pub name: String,
    pub group: bool,
}

pub(crate) fn find(token: &str, root: Node, text: &Rope) -> Vec<TestMark> {
    let mut out = Vec::new();
    match token {
        "rs" => rust(root, text, "", &mut out),
        "java" => {
            let package = children(root)
                .into_iter()
                .find(|n| n.kind() == "package_declaration")
                .and_then(|n| n.named_child(n.named_child_count().saturating_sub(1) as _))
                .map(|n| format!("{}.", of(n, text)))
                .unwrap_or_default();
            java(root, text, &package, &mut out);
        }
        _ => {}
    }
    out
}

fn children<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}

fn of(n: Node, text: &Rope) -> String {
    let end = n.end_byte().min(text.len_bytes());
    text.byte_slice(n.start_byte().min(end)..end).to_string()
}

fn name(n: Node, text: &Rope) -> Option<(usize, String)> {
    let n = n.child_by_field_name("name")?;
    Some((n.start_position().row, of(n, text)))
}

/// Add a group, and after it what `inside` finds in it, when that is
/// anything.
fn group(
    line: usize,
    name: String,
    out: &mut Vec<TestMark>,
    inside: impl FnOnce(&mut Vec<TestMark>),
) {
    let at = out.len();
    out.push(TestMark {
        line,
        name,
        group: true,
    });
    inside(out);
    if out.len() == at + 1 {
        out.pop();
    }
}

fn rust(parent: Node, text: &Rope, path: &str, out: &mut Vec<TestMark>) {
    let mut test = false;
    for n in children(parent) {
        match n.kind() {
            // `#[test]`, `#[tokio::test]`, with arguments or without.
            "attribute_item" => {
                let attribute = n.named_child(0).and_then(|a| a.named_child(0));
                test |= attribute.is_some_and(|a| of(a, text).rsplit("::").next() == Some("test"));
            }
            "line_comment" | "block_comment" => {}
            "function_item" => {
                if std::mem::take(&mut test)
                    && let Some((line, name)) = name(n, text)
                {
                    out.push(TestMark {
                        line,
                        name: format!("{path}{name}"),
                        group: false,
                    });
                }
            }
            "mod_item" => {
                test = false;
                if let Some((line, name)) = name(n, text)
                    && let Some(body) = n.child_by_field_name("body")
                {
                    let name = format!("{path}{name}");
                    let inner = format!("{name}::");
                    group(line, name, out, |out| rust(body, text, &inner, out));
                }
            }
            _ => test = false,
        }
    }
}

const JAVA_TESTS: [&str; 5] = [
    "Test",
    "ParameterizedTest",
    "RepeatedTest",
    "TestFactory",
    "TestTemplate",
];

fn java(parent: Node, text: &Rope, prefix: &str, out: &mut Vec<TestMark>) {
    for n in children(parent) {
        match n.kind() {
            "class_declaration" | "record_declaration" => {
                if let Some((line, name)) = name(n, text)
                    && let Some(body) = n.child_by_field_name("body")
                {
                    let class = format!("{prefix}{name}");
                    let inner = format!("{class}$");
                    group(line, class, out, |out| java(body, text, &inner, out));
                }
            }
            "method_declaration" if java_test(n, text) => {
                if let Some((line, name)) = name(n, text) {
                    let class = prefix.trim_end_matches('$');
                    out.push(TestMark {
                        line,
                        name: format!("{class}#{name}"),
                        group: false,
                    });
                }
            }
            _ => {}
        }
    }
}

fn java_test(method: Node, text: &Rope) -> bool {
    children(method)
        .into_iter()
        .filter(|n| n.kind() == "modifiers")
        .flat_map(children)
        .filter(|n| matches!(n.kind(), "marker_annotation" | "annotation"))
        .filter_map(|n| name(n, text))
        .any(|(_, n)| JAVA_TESTS.contains(&n.rsplit('.').next().unwrap_or(&n)))
}
