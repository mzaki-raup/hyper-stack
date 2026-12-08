//! Hop's `${NAME}` references (docs/tools/etl.md §4.4, §4.6): which
//! variables a value names, and the value with the known ones put in.

use crate::project::Variable;

/// The names inside every `${...}` of `text`, in its order, each once.
pub fn references(text: &str) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
        rest = &after[end + 1..];
    }
    names
}

/// The value of the variable `name`, when the project sets it and it was
/// not withheld.
pub fn lookup<'a>(vars: &'a [Variable], name: &str) -> Option<&'a str> {
    vars.iter()
        .find(|v| v.name == name && !v.withheld)
        .map(|v| v.value.as_str())
}

/// `text` with every reference to a variable the project sets replaced by
/// its value; one the project does not set is left as written.
pub fn resolve(text: &str, vars: &[Variable]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            break;
        };
        out.push_str(&rest[..start]);
        match lookup(vars, after[..end].trim()) {
            Some(value) => out.push_str(value),
            None => out.push_str(&rest[start..start + 2 + end + 1]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> Vec<Variable> {
        vec![
            Variable {
                name: "DB_HOST".into(),
                value: "db.example.com".into(),
                ..Variable::default()
            },
            Variable {
                name: "DB_PORT".into(),
                value: "5432".into(),
                ..Variable::default()
            },
        ]
    }

    #[test]
    fn references_are_the_names_between_the_braces() {
        assert_eq!(
            references("jdbc://${DB_HOST}:${DB_PORT}/x?h=${DB_HOST}"),
            ["DB_HOST", "DB_PORT"]
        );
        assert!(references("no reference, $HOME and ${unclosed").is_empty());
        assert!(references("${}").is_empty());
    }

    #[test]
    fn a_known_variable_is_put_in_and_an_unknown_one_left() {
        let v = vars();
        assert_eq!(resolve("${DB_HOST}", &v), "db.example.com");
        assert_eq!(
            resolve("${DB_HOST}:${DB_PORT}/${DB_NAME}", &v),
            "db.example.com:5432/${DB_NAME}"
        );
        assert_eq!(resolve("plain", &v), "plain");
        assert_eq!(lookup(&v, "DB_NAME"), None);
    }

    #[test]
    fn a_spaced_name_is_put_in_and_a_withheld_variable_is_not() {
        let mut v = vars();
        assert_eq!(
            resolve("${ DB_HOST }:${DB_PORT}", &v),
            "db.example.com:5432"
        );
        assert_eq!(
            resolve("a ${DB_HOST} b ${unclosed", &v),
            "a db.example.com b ${unclosed"
        );
        v.push(Variable {
            name: "HOP_DB_PW".into(),
            withheld: true,
            ..Variable::default()
        });
        assert_eq!(lookup(&v, "HOP_DB_PW"), None);
        assert_eq!(resolve("${HOP_DB_PW}", &v), "${HOP_DB_PW}");
    }
}
