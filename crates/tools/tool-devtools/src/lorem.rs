//! Lorem Ipsum (docs/tools/devtools.md, addendum 2026-12-01): filler text
//! of an exact length, in whichever measure is wanted - paragraphs,
//! sentences, words or characters. The words are the classic passage's
//! own; nothing is fetched. The generator is pure: the same settings and
//! the same random source give the same text.

use rand::Rng;

/// How the classic passage opens, and how a text opens when asked to.
const OPENING: [&str; 8] = [
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
];

/// The words of the classic passage, each once.
const WORDS: [&str; 63] = [
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
    "sed",
    "do",
    "eiusmod",
    "tempor",
    "incididunt",
    "ut",
    "labore",
    "et",
    "dolore",
    "magna",
    "aliqua",
    "enim",
    "ad",
    "minim",
    "veniam",
    "quis",
    "nostrud",
    "exercitation",
    "ullamco",
    "laboris",
    "nisi",
    "aliquip",
    "ex",
    "ea",
    "commodo",
    "consequat",
    "duis",
    "aute",
    "irure",
    "in",
    "reprehenderit",
    "voluptate",
    "velit",
    "esse",
    "cillum",
    "eu",
    "fugiat",
    "nulla",
    "pariatur",
    "excepteur",
    "sint",
    "occaecat",
    "cupidatat",
    "non",
    "proident",
    "sunt",
    "culpa",
    "qui",
    "officia",
    "deserunt",
    "mollit",
    "anim",
    "id",
    "est",
    "laborum",
];

/// What a length is counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Unit {
    #[default]
    Paragraphs,
    Sentences,
    Words,
    Characters,
}

impl Unit {
    pub const ALL: [Unit; 4] = [
        Unit::Paragraphs,
        Unit::Sentences,
        Unit::Words,
        Unit::Characters,
    ];

    /// The most of this unit one text may have: enough for any page, and
    /// short of a text that would stall the tab.
    pub fn most(self) -> usize {
        match self {
            Unit::Paragraphs => 200,
            Unit::Sentences => 2_000,
            Unit::Words => 20_000,
            Unit::Characters => 200_000,
        }
    }

    /// Its place in `ALL`: each unit keeps a count of its own.
    pub fn index(self) -> usize {
        Unit::ALL.iter().position(|u| *u == self).unwrap_or(0)
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Unit::Paragraphs => "dt-lorem-paragraphs",
            Unit::Sentences => "dt-lorem-sentences",
            Unit::Words => "dt-lorem-words",
            Unit::Characters => "dt-lorem-characters",
        }
    }
}

/// `words` as one sentence: a capital first, a full stop last.
fn sentence_of<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for (i, word) in words.into_iter().enumerate() {
        if i == 0 {
            let mut letters = word.chars();
            if let Some(first) = letters.next() {
                out.extend(first.to_uppercase());
                out.push_str(letters.as_str());
            }
        } else {
            out.push(' ');
            out.push_str(word);
        }
    }
    out.push('.');
    out
}

fn word(rng: &mut impl Rng) -> &'static str {
    WORDS[rng.random_range(0..WORDS.len())]
}

/// A sentence of six to fourteen words; the classic opening when asked.
fn sentence(rng: &mut impl Rng, opening: bool) -> String {
    if opening {
        // "Lorem ipsum dolor sit amet, consectetur adipiscing elit."
        let mut text = sentence_of(OPENING);
        text.insert(text.find(" consectetur").unwrap_or(text.len()), ',');
        return text;
    }
    let n = rng.random_range(6..=14);
    sentence_of((0..n).map(|_| word(rng)).collect::<Vec<_>>())
}

/// A paragraph of three to six sentences.
fn paragraph(rng: &mut impl Rng, opening: bool) -> String {
    let n = rng.random_range(3..=6);
    (0..n)
        .map(|i| sentence(rng, opening && i == 0))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Exactly `count` words, as sentences. No comma: every word is a word.
fn words(count: usize, opening: bool, rng: &mut impl Rng) -> String {
    let mut all: Vec<&str> = Vec::with_capacity(count);
    if opening {
        all.extend(OPENING.iter().take(count));
    }
    while all.len() < count {
        all.push(word(rng));
    }
    let mut out = String::new();
    let mut rest = all.as_slice();
    // The opening is one sentence of its own, as it is in the passage.
    let mut take = if opening { OPENING.len() } else { 0 };
    while !rest.is_empty() {
        if take == 0 {
            take = rng.random_range(6..=14);
        }
        // A last word or two would be a stub of a sentence: they join this one.
        let mut n = take.min(rest.len());
        if rest.len() - n < 3 {
            n = rest.len();
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&sentence_of(rest[..n].iter().copied()));
        rest = &rest[n..];
        take = 0;
    }
    out
}

/// Exactly `count` characters: sentences cut to length, ending on a full
/// stop after a letter.
fn characters(count: usize, opening: bool, rng: &mut impl Rng) -> String {
    let mut text = String::with_capacity(count + 120);
    let mut first = opening;
    while text.len() < count {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&sentence(rng, first));
        first = false;
    }
    // The passage is ASCII, so a byte is a character.
    text.truncate(count);
    let mut bytes = text.into_bytes();
    if let Some(last) = bytes.last_mut() {
        *last = b'.';
    }
    // A full stop after a space, a comma or another full stop reads as a
    // slip: what lies between the last letter and the end becomes letters.
    let mut filler = b"lorem".iter().cycle();
    let mut i = bytes.len().saturating_sub(1);
    while i > 0 && !bytes[i - 1].is_ascii_alphabetic() {
        i -= 1;
        bytes[i] = filler.next().copied().unwrap_or(b'a');
    }
    String::from_utf8(bytes).unwrap_or_default()
}

/// `count` of `unit`, opening with the classic words when `opening` is on.
/// `count` is held to the unit's most; nothing is an empty text.
pub fn generate(unit: Unit, count: usize, opening: bool, rng: &mut impl Rng) -> String {
    let count = count.min(unit.most());
    if count == 0 {
        return String::new();
    }
    match unit {
        Unit::Paragraphs => (0..count)
            .map(|i| paragraph(rng, opening && i == 0))
            .collect::<Vec<_>>()
            .join("\n\n"),
        Unit::Sentences => (0..count)
            .map(|i| sentence(rng, opening && i == 0))
            .collect::<Vec<_>>()
            .join(" "),
        Unit::Words => words(count, opening, rng),
        Unit::Characters => characters(count, opening, rng),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    fn text(unit: Unit, count: usize, opening: bool, seed: u64) -> String {
        generate(unit, count, opening, &mut StdRng::seed_from_u64(seed))
    }

    #[test]
    fn each_unit_gives_exactly_its_count() {
        for count in [1, 2, 7, 40] {
            let p = text(Unit::Paragraphs, count, true, 1);
            assert_eq!(p.split("\n\n").count(), count, "{count} paragraphs");
            let s = text(Unit::Sentences, count, true, 1);
            assert_eq!(s.matches('.').count(), count, "{count} sentences");
        }
        for count in [1, 2, 3, 8, 9, 10, 57, 1000] {
            let w = text(Unit::Words, count, true, 2);
            assert_eq!(w.split_whitespace().count(), count, "{count} words: {w}");
            let w = text(Unit::Words, count, false, 2);
            assert_eq!(w.split_whitespace().count(), count, "{count} words: {w}");
        }
        for count in [1, 2, 5, 28, 280, 5000] {
            for opening in [true, false] {
                let c = text(Unit::Characters, count, opening, 3);
                assert_eq!(c.chars().count(), count, "{count} characters: {c:?}");
            }
        }
    }

    #[test]
    fn a_text_opens_with_the_classic_words_when_asked() {
        let opening = "Lorem ipsum dolor sit amet, consectetur adipiscing elit.";
        assert!(text(Unit::Paragraphs, 2, true, 5).starts_with(opening));
        assert!(text(Unit::Sentences, 3, true, 5).starts_with(opening));
        assert!(text(Unit::Characters, 300, true, 5).starts_with(opening));
        // Words has no comma, so that every word counts as one.
        assert!(
            text(Unit::Words, 20, true, 5)
                .starts_with("Lorem ipsum dolor sit amet consectetur adipiscing elit.")
        );
        // Fewer words than the opening has are the opening's first ones.
        assert_eq!(text(Unit::Words, 3, true, 5), "Lorem ipsum dolor.");
        // And not when it is off: the first sentence is drawn like any other.
        let plain = text(Unit::Paragraphs, 2, false, 5);
        assert!(!plain.starts_with("Lorem ipsum dolor sit amet,"), "{plain}");
    }

    #[test]
    fn the_same_seed_gives_the_same_text_and_another_seed_another() {
        for unit in Unit::ALL {
            assert_eq!(text(unit, 12, true, 9), text(unit, 12, true, 9), "{unit:?}");
            assert_ne!(
                text(unit, 12, false, 9),
                text(unit, 12, false, 10),
                "{unit:?}"
            );
        }
    }

    #[test]
    fn sentences_start_with_a_capital_and_end_with_a_full_stop() {
        let p = text(Unit::Paragraphs, 5, false, 4);
        for paragraph in p.split("\n\n") {
            assert!(paragraph.ends_with('.'), "{paragraph}");
            for sentence in paragraph.split(". ") {
                let first = sentence.chars().next().expect("a sentence");
                assert!(first.is_ascii_uppercase(), "{sentence}");
            }
        }
        // A cut text still ends on a full stop after a letter.
        for count in [2, 9, 57, 58, 59, 60, 300] {
            let c = text(Unit::Characters, count, true, 4);
            let b = c.as_bytes();
            assert_eq!(b[b.len() - 1], b'.', "{c:?}");
            assert!(b[b.len() - 2].is_ascii_alphabetic(), "{c:?}");
        }
    }

    #[test]
    fn nothing_and_too_much_are_both_held() {
        assert_eq!(text(Unit::Words, 0, true, 1), "");
        let most = text(Unit::Paragraphs, 100_000, true, 1);
        assert_eq!(most.split("\n\n").count(), Unit::Paragraphs.most());
    }

    #[test]
    fn every_word_is_lower_case_letters_and_listed_once() {
        let mut seen = std::collections::HashSet::new();
        for w in WORDS {
            assert!(w.chars().all(|c| c.is_ascii_lowercase()), "{w}");
            assert!(seen.insert(w), "{w} is listed twice");
        }
        assert!(OPENING.iter().all(|w| WORDS.contains(w)));
    }
}
