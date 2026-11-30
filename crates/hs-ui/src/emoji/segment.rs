//! Finding the emoji in a run of characters (ADR-037).
//!
//! egui keeps one glyph per `char`, so this works on a row's characters and
//! answers with index ranges. It decides only what *may* be one emoji; whether
//! the chosen font has a picture for it is the rasteriser's answer.

use std::ops::Range;

const ZWJ: char = '\u{200D}';
const VS16: char = '\u{FE0F}';
/// Asks for the text form: the opposite of U+FE0F.
const VS15: char = '\u{FE0E}';
const KEYCAP: char = '\u{20E3}';
const TAG_END: char = '\u{E007F}';

fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

fn is_skin_tone(c: char) -> bool {
    ('\u{1F3FB}'..='\u{1F3FF}').contains(&c)
}

fn is_tag(c: char) -> bool {
    ('\u{E0020}'..='\u{E007E}').contains(&c)
}

/// Drawn as an emoji with nothing after it (Unicode's `Emoji_Presentation`).
///
/// The pictographs' own blocks are taken whole: a codepoint there that no
/// emoji font draws simply has no picture and keeps its outline. The older
/// symbols below U+1F000 are listed, because most of them are text first
/// (a check mark, an arrow, a heart) and become an emoji only with U+FE0F:
/// colouring those unasked would repaint a terminal's own ticks and arrows.
fn is_emoji_by_default(c: char) -> bool {
    matches!(c,
        '\u{1F000}'..='\u{1FAFF}'
        | '\u{231A}'..='\u{231B}'
        | '\u{23E9}'..='\u{23EC}'
        | '\u{23F0}'
        | '\u{23F3}'
        | '\u{25FD}'..='\u{25FE}'
        | '\u{2614}'..='\u{2615}'
        | '\u{2648}'..='\u{2653}'
        | '\u{267F}'
        | '\u{2693}'
        | '\u{26A1}'
        | '\u{26AA}'..='\u{26AB}'
        | '\u{26BD}'..='\u{26BE}'
        | '\u{26C4}'..='\u{26C5}'
        | '\u{26CE}'
        | '\u{26D4}'
        | '\u{26EA}'
        | '\u{26F2}'..='\u{26F3}'
        | '\u{26F5}'
        | '\u{26FA}'
        | '\u{26FD}'
        | '\u{2705}'
        | '\u{270A}'..='\u{270B}'
        | '\u{2728}'
        | '\u{274C}'
        | '\u{274E}'
        | '\u{2753}'..='\u{2755}'
        | '\u{2757}'
        | '\u{2795}'..='\u{2797}'
        | '\u{27B0}'
        | '\u{27BF}'
        | '\u{2B1B}'..='\u{2B1C}'
        | '\u{2B50}'
        | '\u{2B55}'
    )
}

/// A symbol that is text unless U+FE0F follows it. Anything past Latin-1's
/// start of symbols qualifies; the font decides whether it has the picture.
fn may_take_vs16(c: char) -> bool {
    c >= '\u{00A9}' && c != ZWJ && c != VS16 && c != KEYCAP
}

/// Where the emoji element starting at `i` ends, if one starts there: a base
/// with its optional U+FE0F, skin tone and tag sequence. `joined` is true
/// for the element after a zero-width joiner, where a text symbol (the
/// female sign in "woman running") counts without its U+FE0F.
fn element_end(chars: &[char], i: usize, joined: bool) -> Option<usize> {
    let c = *chars.get(i)?;
    let mut end = i + 1;
    // U+FE0E asks for the text form outright.
    if chars.get(end) == Some(&VS15) {
        return None;
    }
    let vs16 = chars.get(end) == Some(&VS16);
    if is_emoji_by_default(c) || (joined && may_take_vs16(c)) {
        if vs16 {
            end += 1;
        }
    } else if may_take_vs16(c) && vs16 {
        end += 1;
    } else {
        return None;
    }
    if chars.get(end).copied().is_some_and(is_skin_tone) && !is_skin_tone(c) {
        end += 1;
    }
    // A subdivision flag: the black flag, its tag letters, the end tag.
    if c == '\u{1F3F4}' {
        let mut tags = end;
        while chars.get(tags).copied().is_some_and(is_tag) {
            tags += 1;
        }
        if tags > end && chars.get(tags) == Some(&TAG_END) {
            end = tags + 1;
        }
    }
    Some(end)
}

/// Each emoji in `chars`, as a range of indices, in order and never
/// overlapping. A flag is its two regional indicators, a keycap its digit
/// with U+20E3, and elements joined by U+200D are one emoji.
pub fn spans(chars: &[char]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Plain text is the common case by far: leave it at once.
        if c < '\u{00A9}' && !matches!(c, '0'..='9' | '#' | '*') {
            i += 1;
            continue;
        }
        if matches!(c, '0'..='9' | '#' | '*') {
            let mut j = i + 1;
            if chars.get(j) == Some(&VS16) {
                j += 1;
            }
            if chars.get(j) == Some(&KEYCAP) {
                out.push(i..j + 1);
                i = j + 1;
            } else {
                i += 1;
            }
            continue;
        }
        if is_regional_indicator(c) && chars.get(i + 1).copied().is_some_and(is_regional_indicator)
        {
            out.push(i..i + 2);
            i += 2;
            continue;
        }
        let Some(mut end) = element_end(chars, i, false) else {
            i += 1;
            continue;
        };
        while chars.get(end) == Some(&ZWJ) {
            match element_end(chars, end + 1, true) {
                Some(next) => end = next,
                None => break,
            }
        }
        out.push(i..end);
        i = end;
    }
    out
}

/// The parts of one emoji between its zero-width joiners, for a font that
/// has no picture for the whole: each part is tried by itself.
pub fn parts(chars: &[char], span: Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = span.start;
    for i in span.clone() {
        if chars[i] == ZWJ {
            if i > start {
                out.push(start..i);
            }
            start = i + 1;
        }
    }
    if span.end > start {
        out.push(start..span.end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        spans(&chars)
            .into_iter()
            .map(|r| chars[r].iter().collect())
            .collect()
    }

    #[test]
    fn plain_text_has_no_emoji() {
        assert!(found("let x = a[0] * 2; // 100% #1 -> ok").is_empty());
        assert!(found("naïve café – “quoted” … ±1 ©2026").is_empty());
        // Text symbols stay text without U+FE0F: a terminal's own ticks,
        // arrows and box drawing are not repainted.
        assert!(found("✔ done ✖ failed ↔ ❤ ⚠ ▶ ─┼─").is_empty());
    }

    #[test]
    fn an_emoji_is_found_with_what_belongs_to_it() {
        assert_eq!(found("a😀b"), ["😀"]);
        assert_eq!(found("🔥🔥"), ["🔥", "🔥"]);
        // Default-emoji symbols below the pictograph blocks.
        assert_eq!(found("⚡ ✅ ⭐"), ["⚡", "✅", "⭐"]);
        // A text symbol becomes one with U+FE0F, and keeps it.
        assert_eq!(
            found("❤\u{FE0F} ⚠\u{FE0F} ✔\u{FE0F}"),
            ["❤\u{FE0F}", "⚠\u{FE0F}", "✔\u{FE0F}"]
        );
        // U+FE0E asks for the text form, even of a default emoji.
        assert!(found("\u{2614}\u{FE0E} \u{1F600}\u{FE0E}").is_empty());
        // A skin tone belongs to its base.
        assert_eq!(found("👍\u{1F3FD}!"), ["👍\u{1F3FD}"]);
    }

    #[test]
    fn flags_keycaps_and_joined_sequences_are_one_emoji() {
        assert_eq!(found("🇲🇾🇯🇵"), ["🇲🇾", "🇯🇵"]);
        assert_eq!(
            found("1\u{FE0F}\u{20E3} #\u{20E3} 12"),
            ["1\u{FE0F}\u{20E3}", "#\u{20E3}"]
        );
        let family = "👨\u{200D}👩\u{200D}👧";
        assert_eq!(found(family), [family]);
        // The sign after the joiner counts without its U+FE0F.
        let runner = "🏃\u{1F3FB}\u{200D}♀";
        assert_eq!(found(runner), [runner]);
        // A subdivision flag: black flag, tag letters, end tag.
        let scotland = "🏴\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}";
        assert_eq!(found(scotland), [scotland]);
        // A joiner with nothing after it joins nothing.
        assert_eq!(found("😀\u{200D}"), ["😀"]);
    }

    #[test]
    fn a_sequence_splits_at_its_joiners() {
        let chars: Vec<char> = "👨\u{200D}👩\u{200D}👧".chars().collect();
        let whole = spans(&chars).remove(0);
        let pieces: Vec<String> = parts(&chars, whole)
            .into_iter()
            .map(|r| chars[r].iter().collect())
            .collect();
        assert_eq!(pieces, ["👨", "👩", "👧"]);
    }
}
