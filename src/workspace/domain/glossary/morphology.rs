//! Rendering-presence checks shared by the audit guard and the pipeline
//! stem guard: German morphology-aware token matching plus the
//! machine-checkable `context_rule` branch convention.
//!
//! Single home on purpose (like [`super::term_in_chunk`]): the guard layer
//! (`preferred_term_findings`) and the pipeline layer
//! (`missing_glossary_stems`) must judge the same inflected rendering the
//! same way — the former previously mirrored the latter by hand and the
//! copies drifted (ß-only stem substring, umlaut plurals missed).
//!
//! Matching is token-based, not substring-based: a haystack token must
//! equal a generated variant of the expected token, or — for stems of at
//! least four characters — carry a full variant as a compound prefix or
//! suffix (`Nachtfalkenmitglied`, `Zaubermagie`, Fugen-s `hilfsbereit`).
//! Bare stems and e-dropped prefixes without Fugen-s do not count
//! (`Lagune` is not `Lage`, `Nachtfalter` is not `Nachtfalke`), and short
//! stems never match by prefix (`auch` is not `Au`).

use std::collections::BTreeSet;

/// German noun/adjective endings the stem guard has always accepted.
const GERMAN_ENDINGS: &[&str] = &["e", "en", "em", "er", "es", "n", "s"];

/// Minimum expected-token length for compound prefix/suffix acceptance,
/// carried over from the pipeline stem guard: shorter stems collide with
/// common words.
const MIN_COMPOUND_STEM_CHARS: usize = 4;

/// True when `translated` contains `expected` under German morphology:
/// case/`ß` folding, inflection endings, umlaut singular↔plural alternation
/// (`Haus`↔`Häuser`, `Baum`↔`Bäume`, expected-plural `Häuser`↔`Haus`),
/// `ä`↔`ae`-style transliteration, Fugen-s compounds, and — for multi-word
/// renderings — consecutive tokens each matching its expected counterpart
/// (`Heiliges Schwert` in `Heiligen Schwertes`). Renderings that are not
/// plain alphabetic token sequences (digits, internal punctuation) keep
/// the case-insensitive, `ß`-normalized substring test.
pub fn german_rendering_present(translated: &str, expected: &str) -> bool {
    let expected = expected.trim();
    if expected.is_empty() {
        return false;
    }
    let expected_tokens = tokenize(expected);
    let plain_tokens = !expected_tokens.is_empty()
        && expected
            .chars()
            .all(|c| c.is_alphabetic() || c.is_whitespace());
    if plain_tokens {
        let hay_tokens = tokenize(translated);
        let forms: Vec<TokenForms> = expected_tokens.iter().map(|t| token_forms(t)).collect();
        let token_hit = hay_tokens.len() >= expected_tokens.len()
            && hay_tokens.windows(expected_tokens.len()).any(|window| {
                window
                    .iter()
                    .zip(&forms)
                    .all(|(token, form)| form.matches(token))
            });
        if token_hit {
            return true;
        }
    }
    // Fallback for non-tokenizable renderings (digits, punctuation,
    // unsegmented CJK retained terms) and as a compound-suffix net:
    // ß-normalized lowercase substring, but never for latin stems
    // shorter than four characters (`Au` must not match `auch`).
    let long_enough = expected.chars().count() >= MIN_COMPOUND_STEM_CHARS;
    let cjk = expected
        .chars()
        .any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'));
    (long_enough || cjk || !plain_tokens) && normalize(translated).contains(&normalize(expected))
}

/// Parse the machine-checkable subset of a free-text `context_rule`:
/// branches of the form `marker => rendering` (or `marker → rendering`)
/// separated by `;`, `|` or newlines. All-or-nothing by design — if any
/// segment does not parse, the rule is treated as prose and yields no
/// branches, so existing natural-language rules keep their advisory-only
/// behaviour unchanged. The persisted `context_rule` stays a plain
/// string; this convention needs no schema change.
pub fn parse_context_rule_branches(rule: &str) -> Vec<(String, String)> {
    let mut branches: Vec<(String, String)> = Vec::new();
    for segment in rule.split([';', '|', '\n', '；']) {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        let Some((marker, rendering)) =
            segment.split_once("=>").or_else(|| segment.split_once('→'))
        else {
            return Vec::new();
        };
        let (marker, rendering) = (marker.trim(), rendering.trim());
        if marker.is_empty()
            || rendering.is_empty()
            || rendering.contains("=>")
            || rendering.contains('→')
        {
            return Vec::new();
        }
        let branch = (marker.to_string(), rendering.to_string());
        if !branches.contains(&branch) {
            branches.push(branch);
        }
    }
    branches
}

/// Renderings of every branch in `rule` whose marker occurs in `source`,
/// in rule order without duplicates. Empty when the rule is absent,
/// prose-only, or no branch marker occurs in the source.
pub fn triggered_context_renderings(source: &str, rule: Option<&str>) -> Vec<String> {
    let Some(rule) = rule.map(str::trim).filter(|r| !r.is_empty()) else {
        return Vec::new();
    };
    let mut renderings: Vec<String> = Vec::new();
    for (marker, rendering) in parse_context_rule_branches(rule) {
        if source.contains(&marker) && !renderings.contains(&rendering) {
            renderings.push(rendering);
        }
    }
    renderings
}

fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == 'ß' {
            out.push_str("ss");
        } else {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphabetic() {
            if ch == 'ß' {
                current.push_str("ss");
            } else {
                current.extend(ch.to_lowercase());
            }
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

struct TokenForms {
    /// Forms a haystack token may equal outright (full forms, stripped
    /// singular/plural bases and their endings, alternations thereof).
    exact: BTreeSet<String>,
    /// Full forms a compound token may carry as prefix/suffix. Stripped
    /// bases are excluded: `Häuschen` must not satisfy `Häuser`, and the
    /// bare e-dropped base must not satisfy `Hilfe` (`hilflos`).
    compound: BTreeSet<String>,
    compound_ok: bool,
}

impl TokenForms {
    fn matches(&self, token: &str) -> bool {
        if self.exact.contains(token) {
            return true;
        }
        if !self.compound_ok {
            return false;
        }
        let token_chars = token.chars().count();
        self.compound.iter().any(|variant| {
            let variant_chars = variant.chars().count();
            token_chars > variant_chars
                && (token.starts_with(variant.as_str()) || token.ends_with(variant.as_str()))
        })
    }
}

fn token_forms(word: &str) -> TokenForms {
    let mut exact: BTreeSet<String> = BTreeSet::new();
    let mut compound: BTreeSet<String> = BTreeSet::new();
    let add_full = |base: &str, exact: &mut BTreeSet<String>, compound: &mut BTreeSet<String>| {
        exact.insert(base.to_string());
        compound.insert(base.to_string());
        for ending in GERMAN_ENDINGS {
            let form = format!("{base}{ending}");
            exact.insert(form.clone());
            compound.insert(form);
        }
    };

    // Full bases: the stored form plus its umlaut/transliteration
    // alternations, each with every inflection ending. This is what makes
    // `Haus` gain `häuser` (umlaut-a + er) and `Äther` gain `aether`.
    let mut bases: BTreeSet<String> = BTreeSet::from([word.to_string()]);
    for alt in alternates(word) {
        bases.insert(alt);
    }
    for base in bases.clone() {
        add_full(&base, &mut exact, &mut compound);
    }

    // Stripped bases: an inflected stored form sheds its ending so the
    // singular (or another case) matches — `Häuser` → `häus`/`haus`,
    // `Heiliges` → `heilig` (+ any ending, e.g. `heiligen`). Exact-token
    // only, never compound prefixes.
    let mut stripped: BTreeSet<String> = BTreeSet::new();
    for base in &bases {
        for ending in GERMAN_ENDINGS {
            if let Some(root) = base.strip_suffix(ending)
                && root.chars().count() >= 3
            {
                stripped.insert(root.to_string());
            }
        }
    }
    for root in stripped {
        exact.insert(root.clone());
        for ending in GERMAN_ENDINGS {
            exact.insert(format!("{root}{ending}"));
        }
        for alt in alternates(&root) {
            exact.insert(alt.clone());
            for ending in GERMAN_ENDINGS {
                exact.insert(format!("{alt}{ending}"));
            }
        }
    }

    // Fugen-s compounds of an e-stem: `Hilfe` → `hilfs-`/`hilfes-` as a
    // compound prefix (never as a bare token).
    if let Some(dropped) = word.strip_suffix('e')
        && !dropped.is_empty()
    {
        for base in std::iter::once(dropped.to_string()).chain(alternates(dropped)) {
            for glue in ["s", "es"] {
                compound.insert(format!("{base}{glue}"));
            }
        }
    }

    TokenForms {
        exact,
        compound,
        compound_ok: word.chars().count() >= MIN_COMPOUND_STEM_CHARS,
    }
}

/// Single-position umlaut toggles (`a`↔`ä`, `o`↔`ö`, `u`↔`ü`), digraph
/// toggles (`ae`↔`ä`, `oe`↔`ö`, `ue`↔`ü`), and the whole-word versions of
/// the digraph toggle. The input itself is not included.
fn alternates(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let mut out: BTreeSet<String> = BTreeSet::new();
    let toggle = |c: char| match c {
        'a' => Some('ä'),
        'o' => Some('ö'),
        'u' => Some('ü'),
        'ä' => Some('a'),
        'ö' => Some('o'),
        'ü' => Some('u'),
        _ => None,
    };
    for (i, &c) in chars.iter().enumerate() {
        if let Some(t) = toggle(c) {
            let mut variant = chars.clone();
            variant[i] = t;
            out.insert(variant.into_iter().collect());
        }
        if matches!(c, 'a' | 'o' | 'u') && chars.get(i + 1) == Some(&'e') {
            let vowel = match c {
                'a' => 'ä',
                'o' => 'ö',
                _ => 'ü',
            };
            let mut variant: Vec<char> = chars[..i].to_vec();
            variant.push(vowel);
            variant.extend_from_slice(&chars[i + 2..]);
            out.insert(variant.into_iter().collect());
        }
        if matches!(c, 'ä' | 'ö' | 'ü') {
            let digraph = match c {
                'ä' => "ae",
                'ö' => "oe",
                _ => "ue",
            };
            let mut variant: Vec<char> = chars[..i].to_vec();
            variant.extend(digraph.chars());
            variant.extend_from_slice(&chars[i + 1..]);
            out.insert(variant.into_iter().collect());
        }
    }
    // One whole-word transliteration pass for multi-umlaut words
    // (`Äther` → `aether` is covered above; `Gebäude` needs both).
    let whole: String = word
        .chars()
        .flat_map(|c| match c {
            'ä' => vec!['a', 'e'],
            'ö' => vec!['o', 'e'],
            'ü' => vec!['u', 'e'],
            other => vec![other],
        })
        .collect();
    if whole != word {
        out.insert(whole);
    }
    out.into_iter().filter(|v| v != word).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_presence_covers_umlaut_transliteration_and_fugen() {
        for (expected, translated) in [
            ("Haus", "Die Häuser standen da."),
            ("Häuser", "Das Haus stand da."),
            ("Baum", "Die Bäume brannten."),
            ("Stadt", "Die Städte lagen fern."),
            ("Äther", "Der Aether wirkte."),
            ("Aether", "Der Äther wirkte."),
            ("Hilfe", "Er war hilfsbereit."),
            ("Hilfe", "Die Hilfs-Bereitschaft war groß."),
            ("Heiliges Schwert", "Mit dem Heiligen Schwertes Glanz."),
            ("Straße", "Die Strasse war leer."),
            ("Magie", "Die Zaubermagie wirkte."),
            ("Nachtfalke", "Das Nachtfalkenmitglied erschien."),
        ] {
            assert!(
                german_rendering_present(translated, expected),
                "{expected:?} must be present in {translated:?}"
            );
        }
        for (expected, translated) in [
            ("Nachtfalke", "Der Nachtfalter flog vorbei."),
            ("Nachtfalke", "Der Falke kreiste."),
            ("Lage", "Die Lagune war still."),
            ("Au", "Er kam auch mit."),
            ("Haus", "Die Hütte stand da."),
            ("Häuser", "Das Häuschen stand da."),
        ] {
            assert!(
                !german_rendering_present(translated, expected),
                "{expected:?} must be absent from {translated:?}"
            );
        }
    }

    #[test]
    fn context_rule_branches_parse_all_or_nothing() {
        assert_eq!(
            parse_context_rule_branches("戦闘 => Angriffsfluch; 日常 => Segenswort"),
            vec![
                ("戦闘".to_string(), "Angriffsfluch".to_string()),
                ("日常".to_string(), "Segenswort".to_string()),
            ]
        );
        assert_eq!(
            parse_context_rule_branches("Kampf → Angriffsfluch\nAlltag → Segenswort"),
            vec![
                ("Kampf".to_string(), "Angriffsfluch".to_string()),
                ("Alltag".to_string(), "Segenswort".to_string()),
            ]
        );
        // Prose rules (any unparseable segment) yield no branches.
        assert!(
            parse_context_rule_branches("戦闘では攻撃魔法、日常では奇跡と訳し分ける").is_empty()
        );
        assert!(parse_context_rule_branches("when in combat use X; otherwise Y").is_empty());
        assert!(parse_context_rule_branches("").is_empty());

        let rule = Some("戦闘 => Angriffsfluch; 日常 => Segenswort");
        assert_eq!(
            triggered_context_renderings("戦闘で呪文を使った。", rule),
            vec!["Angriffsfluch".to_string()]
        );
        assert!(triggered_context_renderings("呪文を使った。", rule).is_empty());
    }
}
