//! The tables a SQL text names, and whether it reads or writes each
//! (docs/tools/etl.md §4.6a). Not a parser: the words after which every
//! dialect puts a table (`FROM`, `JOIN`, `INTO`, `UPDATE` …) are looked for
//! outside comments, texts and function calls. Hop's `${NAME}` is a part of
//! a name.

use std::collections::HashSet;

#[derive(Debug, PartialEq)]
enum Token {
    /// A name or a keyword: the whole `a.b.c`, with its quotes taken off.
    Word(String),
    /// A name written in quotes is never a keyword.
    Quoted(String),
    Mark(char),
}

impl Token {
    fn is(&self, word: &str) -> bool {
        matches!(self, Token::Word(w) if w.eq_ignore_ascii_case(word))
    }
    fn any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }
}

/// The position after a comment or a quoted text that starts at `i`.
fn after(text: &str, i: usize, end: &str) -> usize {
    text[i..]
        .find(end)
        .map_or(text.len(), |n| i + n + end.len())
}

fn tokens(sql: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(c) = sql[i..].chars().next() {
        let rest = &sql[i..];
        if rest.starts_with("--") || c == '#' && rest[1..].starts_with([' ', '\n']) {
            i = after(sql, i, "\n");
        } else if rest.starts_with("/*") {
            i = after(sql, i + 2, "*/");
        } else if c == '\'' {
            i = after(sql, i + 1, "'");
        } else if c.is_whitespace() {
            i += c.len_utf8();
        } else if starts_name(rest) {
            let (name, quoted, len) = name(rest);
            i += len;
            out.push(if quoted {
                Token::Quoted(name)
            } else {
                Token::Word(name)
            });
        } else {
            out.push(Token::Mark(c));
            i += c.len_utf8();
        }
    }
    out
}

fn starts_name(rest: &str) -> bool {
    rest.starts_with("${")
        || rest
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '"' | '`' | '['))
}

/// One dotted name at the start of `text`: the name, whether any of it was
/// quoted, and how much text it took.
fn name(text: &str) -> (String, bool, usize) {
    let (mut out, mut quoted, mut i) = (String::new(), false, 0);
    while let Some(c) = text[i..].chars().next() {
        let close = match c {
            '"' | '`' => Some(c),
            '[' => Some(']'),
            _ => None,
        };
        if text[i..].starts_with("${") {
            let end = after(text, i, "}");
            out.push_str(&text[i..end]);
            i = end;
        } else if let Some(close) = close {
            // Only at the start of a part: `a[1]` is an element.
            if !(out.is_empty() || out.ends_with('.')) {
                break;
            }
            let from = i + 1;
            i = after(text, from, close.encode_utf8(&mut [0; 4]));
            out.push_str(text[from..i].trim_end_matches(close));
            quoted = true;
        } else if c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '#' | '@') {
            out.push(c);
            i += c.len_utf8();
        } else {
            break;
        }
    }
    (out, quoted, i)
}

/// A table named in a SQL text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub table: String,
    pub writes: bool,
}

/// Every table `sql` names, in its order, each once per way it is used.
pub fn tables(sql: &str) -> Vec<Named> {
    let all = tokens(sql);
    let mut out: Vec<Named> = Vec::new();
    let mut seen = HashSet::new();
    for statement in all.split(|t| *t == Token::Mark(';')) {
        for named in statement_tables(statement) {
            if seen.insert((named.table.clone(), named.writes)) {
                out.push(named);
            }
        }
    }
    out
}

fn statement_tables(t: &[Token]) -> Vec<Named> {
    // `WITH recent AS (…)` names a query, not a table.
    let with = t.first().is_some_and(|x| x.is("WITH")) || t.iter().any(|x| x.is("WITH"));
    let mut queries: HashSet<String> = HashSet::new();
    if with {
        for w in t.windows(3) {
            if let Token::Word(n) | Token::Quoted(n) = &w[0]
                && w[1].is("AS")
                && (w[2] == Token::Mark('(') || w[2].any(&["MATERIALIZED", "NOT"]))
            {
                queries.insert(n.to_lowercase());
            }
        }
        // `recent (id, total) AS (…)`.
        for (i, w) in t.windows(3).enumerate() {
            if w[0] == Token::Mark(')') && w[1].is("AS") && w[2] == Token::Mark('(') {
                let open = t[..i].iter().rposition(|x| *x == Token::Mark('('));
                if let Some(Token::Word(n) | Token::Quoted(n)) =
                    open.and_then(|o| o.checked_sub(1)).map(|o| &t[o])
                {
                    queries.insert(n.to_lowercase());
                }
            }
        }
    }
    let mut out = Vec::new();
    // Per open bracket: whether it holds a query, and whether a list of
    // tables is being read in it.
    let mut open: Vec<(bool, bool)> = vec![(true, false)];
    let mut i = 0;
    while i < t.len() {
        let before = i.checked_sub(1).map(|b| &t[b]);
        let here = &t[i];
        let after_word = |words: &[&str]| before.is_some_and(|b| b.any(words));
        i += 1;
        let writes = match here {
            Token::Mark('(') => {
                let query = t
                    .get(i)
                    .is_some_and(|x| x.any(&["SELECT", "WITH", "DELETE", "UPDATE", "INSERT"]));
                // `FROM (a JOIN b)`: brackets around tables.
                let (_, list) = open[open.len() - 1];
                let grouped = list
                    && !query
                    && after_word(&["FROM", "JOIN"])
                    && t.get(i) != Some(&Token::Mark('('));
                open.push((query || grouped, grouped));
                if !grouped {
                    continue;
                }
                false
            }
            Token::Mark(')') => {
                if open.len() > 1 {
                    open.pop();
                }
                continue;
            }
            Token::Mark(',') if open[open.len() - 1].1 => false,
            _ if here.any(&["FROM", "JOIN"]) => {
                let top = open.len() - 1;
                // `EXTRACT(YEAR FROM d)`, `IS DISTINCT FROM`.
                if !open[top].0 || after_word(&["DISTINCT"]) {
                    continue;
                }
                open[top].1 = true;
                after_word(&["DELETE"])
            }
            _ if here.any(&[
                "WHERE", "GROUP", "ORDER", "HAVING", "SELECT", "SET", "LIMIT",
            ]) =>
            {
                let top = open.len() - 1;
                open[top].1 = false;
                continue;
            }
            // `MERGE INTO t USING s`, `DELETE FROM t USING s`; in a join it
            // is followed by columns in brackets.
            _ if here.is("USING") => false,
            _ if here.is("INTO") => true,
            _ if here.is("MERGE") => true,
            // Not `FOR UPDATE`, `ON DUPLICATE KEY UPDATE`, `DO UPDATE`.
            _ if here.is("UPDATE") => {
                if after_word(&["FOR", "KEY", "DO", "THEN", "ON", "NO"]) {
                    continue;
                }
                true
            }
            _ if here.is("TRUNCATE") => true,
            _ if here.any(&["TABLE", "VIEW"])
                && before.is_some_and(|b| {
                    b.any(&[
                        "CREATE",
                        "ALTER",
                        "DROP",
                        "TEMP",
                        "TEMPORARY",
                        "UNLOGGED",
                        "EXTERNAL",
                        "MATERIALIZED",
                        "REPLACE",
                        "TRANSIENT",
                    ])
                }) =>
            {
                true
            }
            _ => continue,
        };
        while t
            .get(i)
            .is_some_and(|x| x.any(&["ONLY", "TABLE", "IF", "NOT", "EXISTS", "LATERAL", "IGNORE"]))
        {
            i += 1;
        }
        let Some(Token::Word(table) | Token::Quoted(table)) = t.get(i) else {
            continue;
        };
        // `FROM generate_series(…)` is a call; `INSERT INTO t (…)` is not.
        let call = !writes && t.get(i + 1) == Some(&Token::Mark('('));
        let keyword = matches!(t[i], Token::Word(_))
            && t[i].any(&["SELECT", "INTO", "OUTFILE", "DUMPFILE", "VALUES", "OF"]);
        let number = table.starts_with(|c: char| c.is_ascii_digit());
        if !call && !keyword && !number && !queries.contains(&table.to_lowercase()) {
            out.push(Named {
                table: table.clone(),
                writes,
            });
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `r:orders w:totals`.
    fn told(sql: &str) -> String {
        tables(sql)
            .iter()
            .map(|n| format!("{}:{}", if n.writes { "w" } else { "r" }, n.table))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_select_names_what_it_reads() {
        for (sql, want) in [
            ("SELECT * FROM orders", "r:orders"),
            (
                "select a from sales.orders o, customers c where 1=1",
                "r:sales.orders r:customers",
            ),
            (
                "SELECT * FROM a LEFT JOIN b ON a.id = b.id, c",
                "r:a r:b r:c",
            ),
            (
                "SELECT * FROM (SELECT id FROM inner_t) x JOIN y USING (id)",
                "r:inner_t r:y",
            ),
            ("SELECT * FROM (a JOIN b ON a.i = b.i)", "r:a r:b"),
            ("SELECT a, b FROM t ORDER BY a, b", "r:t"),
            ("SELECT * FROM t WHERE id IN (SELECT id FROM u)", "r:t r:u"),
            (
                r#"SELECT * FROM "My Schema"."Order Lines" l"#,
                "r:My Schema.Order Lines",
            ),
            (
                "SELECT * FROM [dbo].[orders] JOIN `x`.`y` ON 1=1",
                "r:dbo.orders r:x.y",
            ),
            ("SELECT * FROM a UNION ALL SELECT * FROM b", "r:a r:b"),
        ] {
            assert_eq!(told(sql), want, "{sql}");
        }
    }

    #[test]
    fn what_only_looks_like_a_table_is_left_out() {
        for (sql, want) in [
            ("SELECT EXTRACT(YEAR FROM made) FROM orders", "r:orders"),
            (
                "SELECT TRIM(both 'x' FROM name), 'FROM nowhere' FROM t",
                "r:t",
            ),
            ("SELECT 1 FROM t WHERE a IS DISTINCT FROM b", "r:t"),
            ("SELECT * FROM generate_series(1, 5) g, t", "r:t"),
            ("-- FROM no\nSELECT 1 /* FROM no */ FROM t", "r:t"),
            ("SELECT * FROM t FOR UPDATE", "r:t"),
            (
                "WITH a AS (SELECT * FROM t), b (x, y) AS (SELECT 1 FROM a) SELECT * FROM b JOIN u ON 1=1",
                "r:t r:u",
            ),
            ("", ""),
            ("SELECT 1; it's 'broken", ""),
        ] {
            assert_eq!(told(sql), want, "{sql}");
        }
    }

    #[test]
    fn a_statement_that_changes_a_table_writes_it() {
        for (sql, want) in [
            (
                "INSERT INTO totals (a) SELECT a FROM orders",
                "w:totals r:orders",
            ),
            (
                "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 1",
                "w:t",
            ),
            (
                "INSERT INTO t VALUES (1) ON DUPLICATE KEY UPDATE a = 1",
                "w:t",
            ),
            (
                "UPDATE t SET a = 1, b = 2 FROM u WHERE t.id = u.id",
                "w:t r:u",
            ),
            ("DELETE FROM t WHERE id IN (SELECT id FROM u)", "w:t r:u"),
            ("TRUNCATE TABLE a; DROP TABLE IF EXISTS b", "w:a w:b"),
            ("TRUNCATE a", "w:a"),
            ("CREATE TABLE IF NOT EXISTS x AS SELECT * FROM y", "w:x r:y"),
            (
                "MERGE INTO t USING s ON (t.id = s.id) WHEN MATCHED THEN UPDATE SET a = 1",
                "w:t r:s",
            ),
            ("SELECT * INTO archive FROM t", "w:archive r:t"),
        ] {
            assert_eq!(told(sql), want, "{sql}");
        }
    }

    #[test]
    fn a_variable_is_a_part_of_a_name() {
        assert_eq!(
            told("SELECT * FROM ${SCHEMA}.orders_${YEAR} JOIN ${T} ON 1=1"),
            "r:${SCHEMA}.orders_${YEAR} r:${T}"
        );
    }

    #[test]
    fn any_text_is_read_without_a_panic() {
        for text in [
            "'", "\"", "[", "${", "#", "é'é", "/*", "FROM", "FROM \"", "a[", ")))", "FROM é.",
        ] {
            tables(text);
        }
    }
}
