//! The free text of a list search, read as a boolean query: words, quoted
//! phrases, `AND` / `OR` / `NOT` (uppercase), `-word` and parentheses. `NOT`
//! binds tighter than `AND`, `AND` tighter than `OR`, and words side by side
//! are ANDed. Pure: it only builds the FTS5 query, or the condition, and any
//! relevance tiers to run.

use unicode_normalization::UnicodeNormalization;

/// A parsed text query.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TextExpr {
    /// A word; it matches as a prefix (except single-character words inside a
    /// multi-word query, which match as exact tokens).
    Term(String),
    /// A quoted phrase; it matches exactly.
    Phrase(String),
    And(Vec<TextExpr>),
    Or(Vec<TextExpr>),
    Not(Box<TextExpr>),
}

/// How the list applies a text query.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TextFilter {
    /// One FTS5 MATCH expression that finds every matching email.
    Match(String),
    /// A query FTS5 cannot run as one MATCH: a negation with nothing to take it
    /// away from (`-draft`, `a OR -b`). [`TextExpr::sql`] turns it into a
    /// condition with one MATCH per part.
    Condition(TextExpr),
}

/// One relevance boost tier for a text search, paired with its FTS5 MATCH
/// expression. Higher `rank` sorts first; ties break by conversation date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RankTier {
    pub rank: i32,
    pub fts_match: String,
}

/// Everything the list SQL needs for a free-text query: the base filter plus
/// optional match-quality tiers (ordered highest-rank first).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextQueryPlan {
    pub filter: TextFilter,
    pub rank_tiers: Vec<RankTier>,
}

/// Common short articles and prepositions across the app's Latin-script
/// languages. Kept intact in exact-phrase tiers (`"viaje" + "a" + "toledo"*`)
/// and omitted from the broad AND / proximity filter when substantive terms
/// remain, so connectors neither explode FTS5 prefix scans (`"a"*`) nor hide
/// close phrasing (`"Toledo - plan de viaje"`).
///
/// Boolean keywords (`and`, `or`, `not`) are deliberately excluded so
/// lowercase `"cats or dogs"` keeps requiring every typed word.
fn is_connector(word: &str) -> bool {
    let folded: String = word
        .nfd()
        .filter(|c| !matches!(c, '\u{0300}'..='\u{036f}'))
        .collect::<String>()
        .to_lowercase();
    matches!(
        folded.as_str(),
        // Spanish
        "a" | "al" | "de" | "del" | "el" | "la" | "las" | "los" | "en" | "un" | "una" | "unos" | "unas"
            | "por" | "para" | "con" | "sin" | "y" | "e" | "o" | "u"
            // English
            | "an" | "the" | "of" | "to" | "in" | "on" | "at" | "for" | "with" | "by" | "from"
            // French
            | "au" | "aux" | "du" | "des" | "le" | "les" | "une" | "et" | "ou" | "pour" | "par" | "avec"
            | "sur" | "dans"
            // German
            | "der" | "die" | "das" | "ein" | "eine" | "im" | "am" | "auf" | "fur" | "mit" | "von" | "vom"
            | "zu" | "zum" | "zur" | "bei" | "und" | "oder"
    )
}

/// Format one FTS5 term. Single-character words inside a multi-word query
/// match as exact tokens (`"b"`, not `"b"*`) so `"plan b"` does not match
/// `"plan budget"`.
fn term_fts(word: &str, allow_single_char_prefix: bool) -> String {
    if !allow_single_char_prefix && word.chars().count() == 1 {
        format!("\"{word}\"")
    } else {
        format!("\"{word}\"*")
    }
}

/// Contiguous FTS5 phrase built from typed words: `"w1" + "w2" + "wn"*`.
/// Only the last word carries a prefix wildcard (when >= 2 chars), so
/// live typing and Spanish plurals on the final word still match exact phrases.
fn phrase_fts(words: &[&str]) -> String {
    let last_idx = words.len().saturating_sub(1);
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if i == last_idx && w.chars().count() >= 2 {
                format!("\"{w}\"*")
            } else {
                format!("\"{w}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Deduplicated substantive terms (connectors dropped unless every word is a
/// connector), preserving first-seen order.
fn substantive_terms<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let mut seen = std::collections::HashSet::new();
    let filtered: Vec<&'a str> = words
        .iter()
        .copied()
        .filter(|w| !is_connector(w))
        .filter(|w| seen.insert(w.to_lowercase()))
        .collect();
    if !filtered.is_empty() {
        return filtered;
    }
    let mut seen_all = std::collections::HashSet::new();
    words
        .iter()
        .copied()
        .filter(|w| seen_all.insert(w.to_lowercase()))
        .collect()
}

/// Drop connector `Term`s from a top-level conjunction when at least one
/// substantive `Term` or `Phrase` remains, so the base filter matches the
/// meaningful words while the exact-phrase tier still rewards the connectors.
fn relax_connectors(expr: &TextExpr) -> TextExpr {
    let TextExpr::And(items) = expr else {
        return expr.clone();
    };
    let has_complex_positive = items
        .iter()
        .any(|item| matches!(item, TextExpr::Or(_) | TextExpr::And(_)));
    if has_complex_positive {
        return expr.clone();
    }
    let has_substantive = items.iter().any(|item| match item {
        TextExpr::Term(w) => !is_connector(w),
        TextExpr::Phrase(_) => true,
        _ => false,
    });
    if !has_substantive {
        return expr.clone();
    }
    let kept: Vec<TextExpr> = items
        .iter()
        .filter(|item| !matches!(item, TextExpr::Term(w) if is_connector(w)))
        .cloned()
        .collect();
    group(kept, true).unwrap_or_else(|| expr.clone())
}

/// Build match-quality tiers (highest rank first) for a parsed text query.
/// Single words, explicit `OR`, and standalone negations stay chronological
/// (empty tiers).
fn build_rank_tiers(expr: &TextExpr) -> Vec<RankTier> {
    match expr {
        TextExpr::Phrase(phrase) => vec![RankTier {
            rank: 1,
            fts_match: format!("{{subject sender}} : \"{phrase}\""),
        }],
        TextExpr::And(items) => {
            let positive: Vec<&TextExpr> = items.iter().filter(|item| !matches!(item, TextExpr::Not(_))).collect();
            if positive.is_empty()
                || positive
                    .iter()
                    .any(|item| matches!(item, TextExpr::Or(_) | TextExpr::And(_)))
            {
                return Vec::new();
            }

            if positive.len() >= 2 && positive.iter().all(|item| matches!(item, TextExpr::Term(_))) {
                let words: Vec<&str> = positive
                    .iter()
                    .filter_map(|item| match item {
                        TextExpr::Term(w) => Some(w.as_str()),
                        _ => None,
                    })
                    .collect();
                let phrase = phrase_fts(&words);
                let sub = substantive_terms(&words);
                let mut tiers = vec![
                    RankTier {
                        rank: 4,
                        fts_match: format!("{{subject sender}} : ({phrase})"),
                    },
                    RankTier {
                        rank: 3,
                        fts_match: phrase,
                    },
                ];
                if sub.len() >= 2 {
                    let sub_fts: Vec<String> = sub.iter().map(|w| term_fts(w, false)).collect();
                    tiers.push(RankTier {
                        rank: 2,
                        fts_match: format!("{{subject sender}} : ({})", sub_fts.join(" AND ")),
                    });
                    let near_dist = 6 + sub.len();
                    tiers.push(RankTier {
                        rank: 1,
                        fts_match: format!("NEAR({}, {near_dist})", sub_fts.join(" ")),
                    });
                }
                return tiers;
            }

            // Single phrase plus negation (`"quarterly report" -draft`), or
            // mixed phrases and terms (`"quarterly report" budget`).
            if positive.len() == 1 {
                if let TextExpr::Phrase(phrase) = positive[0] {
                    return vec![RankTier {
                        rank: 1,
                        fts_match: format!("{{subject sender}} : \"{phrase}\""),
                    }];
                }
                return Vec::new();
            }

            let parts: Vec<String> = positive
                .iter()
                .filter_map(|item| match item {
                    TextExpr::Term(w) if !is_connector(w) => Some(term_fts(w, false)),
                    TextExpr::Phrase(p) => Some(format!("\"{p}\"")),
                    _ => None,
                })
                .collect();
            if parts.len() >= 2 {
                let near_dist = 6 + parts.len();
                return vec![
                    RankTier {
                        rank: 2,
                        fts_match: format!("{{subject sender}} : ({})", parts.join(" AND ")),
                    },
                    RankTier {
                        rank: 1,
                        fts_match: format!("NEAR({}, {near_dist})", parts.join(" ")),
                    },
                ];
            }
            Vec::new()
        }
        TextExpr::Term(_) | TextExpr::Or(_) | TextExpr::Not(_) => Vec::new(),
    }
}

/// The filter and ranking tiers for `text`, or `None` when it holds nothing
/// that can match (only symbols, or only operators).
pub(crate) fn text_query_plan(text: &str) -> Option<TextQueryPlan> {
    let tokens = lex(text);
    let mut parser = Parser { tokens, pos: 0 };
    // A stray `)` ends a group early; what follows it still counts.
    let mut parts = Vec::new();
    loop {
        parts.extend(parser.or());
        if parser.pos >= parser.tokens.len() {
            break;
        }
        parser.pos += 1;
    }
    let expr = group(parts, true)?;
    let rank_tiers = build_rank_tiers(&expr);
    let filter_expr = relax_connectors(&expr);
    let is_single_term = matches!(filter_expr, TextExpr::Term(_));
    let filter = match filter_expr.fts(is_single_term) {
        Some(query) => TextFilter::Match(query),
        None => TextFilter::Condition(filter_expr),
    };
    Some(TextQueryPlan { filter, rank_tiers })
}

/// The filter for `text`, or `None` when it holds nothing that can match (only
/// symbols, or only operators).
#[cfg(test)]
pub(crate) fn text_filter(text: &str) -> Option<TextFilter> {
    text_query_plan(text).map(|plan| plan.filter)
}

impl TextExpr {
    /// The FTS5 query for this expression, when FTS5 can run it as one MATCH:
    /// its `NOT` is binary, so a negation needs something to take mail from.
    fn fts(&self, allow_single_char_prefix: bool) -> Option<String> {
        match self {
            TextExpr::Term(word) => Some(term_fts(word, allow_single_char_prefix)),
            TextExpr::Phrase(phrase) => Some(format!("\"{phrase}\"")),
            TextExpr::Or(items) => {
                let parts = items.iter().map(|item| item.fts(false)).collect::<Option<Vec<_>>>()?;
                Some(format!("({})", parts.join(" OR ")))
            }
            TextExpr::And(items) => {
                let (negated, kept): (Vec<&TextExpr>, Vec<&TextExpr>) =
                    items.iter().partition(|item| matches!(item, TextExpr::Not(_)));
                let kept = kept
                    .into_iter()
                    .map(|item| item.fts(false))
                    .collect::<Option<Vec<_>>>()?;
                let mut query = match kept.len() {
                    0 => return None,
                    1 => kept.join(""),
                    _ => format!("({})", kept.join(" AND ")),
                };
                for item in negated {
                    let TextExpr::Not(inner) = item else { continue };
                    query = format!("({query} NOT {})", inner.fts(false)?);
                }
                Some(query)
            }
            TextExpr::Not(_) => None,
        }
    }

    /// A condition on `{alias}.id`. Each MATCH value is pushed to `binds` and
    /// numbered from `idx`.
    pub(crate) fn sql(&self, alias: &str, idx: &mut usize, binds: &mut Vec<String>) -> String {
        let single = matches!(self, TextExpr::Term(_));
        if let Some(query) = self.fts(single) {
            let sql = format!("{alias}.id IN (SELECT email_id FROM emails_fts WHERE emails_fts MATCH ?{idx})");
            binds.push(query);
            *idx += 1;
            return sql;
        }
        let (items, joiner) = match self {
            TextExpr::Not(inner) => return format!("NOT ({})", inner.sql(alias, idx, binds)),
            TextExpr::And(items) => (items, " AND "),
            TextExpr::Or(items) => (items, " OR "),
            // Words and phrases always have an FTS form, handled above.
            TextExpr::Term(_) | TextExpr::Phrase(_) => return String::new(),
        };
        let parts: Vec<String> = items.iter().map(|item| item.sql(alias, idx, binds)).collect();
        format!("({})", parts.join(joiner))
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Open,
    Close,
    And,
    Or,
    Not,
    Word(String),
    Phrase(String),
}

/// Split the text into tokens. A `-` starts a negation only at the start of a
/// token; inside a word (`e-mail`) it is part of the word.
fn lex(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '(' | ')' => {
                chars.next();
                tokens.push(if c == '(' { Token::Open } else { Token::Close });
            }
            '"' => {
                chars.next();
                let phrase: String = chars.by_ref().take_while(|&c| c != '"').collect();
                let phrase = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
                if phrase.chars().any(char::is_alphanumeric) {
                    tokens.push(Token::Phrase(phrase));
                }
            }
            '-' => {
                chars.next();
                if chars.peek().is_some_and(|&next| !next.is_whitespace() && next != ')') {
                    tokens.push(Token::Not);
                }
            }
            _ => {
                let mut word = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, '(' | ')' | '"') {
                        break;
                    }
                    word.push(c);
                    chars.next();
                }
                match word.as_str() {
                    "AND" => tokens.push(Token::And),
                    "OR" => tokens.push(Token::Or),
                    "NOT" => tokens.push(Token::Not),
                    _ => {
                        // The characters the search has always kept in a word.
                        let word: String = word
                            .chars()
                            .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '@' | '.'))
                            .collect();
                        if word.chars().any(char::is_alphanumeric) {
                            tokens.push(Token::Word(word));
                        }
                    }
                }
            }
        }
    }
    tokens
}

/// `items` ANDed (`all`) or ORed, with nested groups of the same kind
/// flattened; `None` when nothing is left.
fn group(items: Vec<TextExpr>, all: bool) -> Option<TextExpr> {
    let mut flat = Vec::new();
    for item in items {
        match item {
            TextExpr::And(inner) if all => flat.extend(inner),
            TextExpr::Or(inner) if !all => flat.extend(inner),
            item => flat.push(item),
        }
    }
    match flat.len() {
        0 => None,
        1 => flat.pop(),
        _ if all => Some(TextExpr::And(flat)),
        _ => Some(TextExpr::Or(flat)),
    }
}

/// Recursive descent, lenient: an operator with nothing to apply to is
/// dropped, and an open bracket closes at the end of the text.
struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn or(&mut self) -> Option<TextExpr> {
        let mut items: Vec<TextExpr> = self.and().into_iter().collect();
        while self.peek() == Some(&Token::Or) {
            self.pos += 1;
            items.extend(self.and());
        }
        group(items, false)
    }

    fn and(&mut self) -> Option<TextExpr> {
        let mut items = Vec::new();
        loop {
            match self.peek() {
                None | Some(Token::Close) | Some(Token::Or) => break,
                Some(Token::And) => self.pos += 1,
                Some(_) => items.extend(self.unary()),
            }
        }
        group(items, true)
    }

    fn unary(&mut self) -> Option<TextExpr> {
        if self.peek() == Some(&Token::Not) {
            self.pos += 1;
            return self.unary().map(|inner| TextExpr::Not(Box::new(inner)));
        }
        let token = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        match token? {
            Token::Word(word) => Some(TextExpr::Term(word)),
            Token::Phrase(phrase) => Some(TextExpr::Phrase(phrase)),
            Token::Open => {
                let inner = self.or();
                if self.peek() == Some(&Token::Close) {
                    self.pos += 1;
                }
                inner
            }
            // `NOT` before `)`, `OR` or the end: nothing to negate.
            Token::Close | Token::Or | Token::And | Token::Not => {
                self.pos -= 1;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fts(text: &str) -> String {
        match text_filter(text) {
            Some(TextFilter::Match(query)) => query,
            other => panic!("{text:?} should be one MATCH, got {other:?}"),
        }
    }

    fn condition(text: &str) -> (String, Vec<String>) {
        let Some(TextFilter::Condition(expr)) = text_filter(text) else {
            panic!("{text:?} should be a condition");
        };
        let (mut idx, mut binds) = (3, Vec::new());
        let sql = expr.sql("e2", &mut idx, &mut binds);
        assert_eq!(idx, 3 + binds.len(), "one placeholder per MATCH value");
        (sql, binds)
    }

    #[test]
    fn words_side_by_side_must_all_match_as_prefixes() {
        assert_eq!(fts("invoice march"), r#"("invoice"* AND "march"*)"#);
        assert_eq!(fts("invoice"), r#""invoice"*"#);
    }

    #[test]
    fn a_quoted_phrase_matches_exactly() {
        assert_eq!(
            fts(r#""quarterly report" budget"#),
            r#"("quarterly report" AND "budget"*)"#
        );
    }

    #[test]
    fn or_binds_looser_than_and() {
        assert_eq!(
            fts("invoice OR receipt march"),
            r#"("invoice"* OR ("receipt"* AND "march"*))"#
        );
        assert_eq!(
            fts("(invoice OR receipt) march"),
            r#"(("invoice"* OR "receipt"*) AND "march"*)"#
        );
    }

    #[test]
    fn explicit_and_is_the_same_as_words_side_by_side() {
        assert_eq!(fts("invoice AND march"), fts("invoice march"));
    }

    #[test]
    fn not_and_a_leading_minus_take_mail_away() {
        assert_eq!(fts("invoice -draft"), r#"("invoice"* NOT "draft"*)"#);
        assert_eq!(fts("invoice NOT draft"), fts("invoice -draft"));
        assert_eq!(
            fts(r#"invoice -"old quote" -(draft OR test)"#),
            r#"(("invoice"* NOT "old quote") NOT ("draft"* OR "test"*))"#
        );
    }

    /// Lowercase `or` / `and` / `not` are ordinary words: "terms and
    /// conditions" is a search for three words.
    #[test]
    fn only_uppercase_operators_are_operators() {
        assert_eq!(fts("cats or dogs"), r#"("cats"* AND "or"* AND "dogs"*)"#);
    }

    #[test]
    fn a_hyphen_inside_a_word_is_part_of_it() {
        assert_eq!(fts("e-mail"), r#""e-mail"*"#);
    }

    #[test]
    fn a_negation_with_nothing_to_take_away_from_is_a_condition() {
        let (sql, binds) = condition("-draft");
        assert_eq!(
            sql,
            "NOT (e2.id IN (SELECT email_id FROM emails_fts WHERE emails_fts MATCH ?3))"
        );
        assert_eq!(binds, vec![r#""draft"*"#]);

        let (sql, binds) = condition("invoice OR -draft");
        assert_eq!(
            sql,
            "(e2.id IN (SELECT email_id FROM emails_fts WHERE emails_fts MATCH ?3) \
             OR NOT (e2.id IN (SELECT email_id FROM emails_fts WHERE emails_fts MATCH ?4)))"
        );
        assert_eq!(binds, vec![r#""invoice"*"#, r#""draft"*"#]);
    }

    /// Whatever is typed, the query runs: a stray operator or bracket is
    /// dropped, an open bracket closes at the end.
    #[test]
    fn malformed_queries_are_read_leniently() {
        assert_eq!(fts("OR invoice"), r#""invoice"*"#);
        assert_eq!(fts("invoice OR"), r#""invoice"*"#);
        assert_eq!(fts("invoice OR OR receipt"), r#"("invoice"* OR "receipt"*)"#);
        assert_eq!(fts("(invoice OR receipt"), r#"("invoice"* OR "receipt"*)"#);
        assert_eq!(fts("invoice) march"), r#"("invoice"* AND "march"*)"#);
        assert_eq!(fts(r#""quarterly report"#), r#""quarterly report""#);
        assert_eq!(fts("invoice NOT"), r#""invoice"*"#);
    }

    /// Symbols cannot match; the rest of the query still applies, as before.
    #[test]
    fn symbols_are_dropped_from_words() {
        assert_eq!(fts("invoice!! #42"), r#"("invoice"* AND "42"*)"#);
        assert_eq!(fts(r#"say "hi" there"#), r#"("say"* AND "hi" AND "there"*)"#);
    }

    #[test]
    fn a_query_of_only_symbols_or_operators_matches_nothing() {
        for text in ["!!!", "OR", "( )", r#""" "#, "NOT", "- -"] {
            assert_eq!(text_filter(text), None, "{text:?}");
        }
    }

    #[test]
    fn multi_word_query_with_connector_builds_phrase_and_proximity_tiers() {
        let plan = text_query_plan("viaje a toledo").unwrap();
        assert_eq!(plan.filter, TextFilter::Match(r#"("viaje"* AND "toledo"*)"#.into()));
        assert_eq!(
            plan.rank_tiers,
            vec![
                RankTier {
                    rank: 4,
                    fts_match: r#"{subject sender} : ("viaje" + "a" + "toledo"*)"#.into(),
                },
                RankTier {
                    rank: 3,
                    fts_match: r#""viaje" + "a" + "toledo"*"#.into(),
                },
                RankTier {
                    rank: 2,
                    fts_match: r#"{subject sender} : ("viaje"* AND "toledo"*)"#.into(),
                },
                RankTier {
                    rank: 1,
                    fts_match: r#"NEAR("viaje"* "toledo"*, 8)"#.into(),
                },
            ]
        );
    }

    #[test]
    fn single_char_non_connector_in_multi_word_query_stays_exact() {
        let plan = text_query_plan("plan b").unwrap();
        assert_eq!(plan.filter, TextFilter::Match(r#"("plan"* AND "b")"#.into()));
        assert_eq!(plan.rank_tiers[0].fts_match, r#"{subject sender} : ("plan" + "b")"#);
        assert_eq!(plan.rank_tiers[1].fts_match, r#""plan" + "b""#);
        assert_eq!(plan.rank_tiers[2].fts_match, r#"{subject sender} : ("plan"* AND "b")"#);
        assert_eq!(plan.rank_tiers[3].fts_match, r#"NEAR("plan"* "b", 8)"#);
    }

    #[test]
    fn connector_plus_single_substantive_word_keeps_phrase_tiers() {
        let plan = text_query_plan("la factura").unwrap();
        assert_eq!(plan.filter, TextFilter::Match(r#""factura"*"#.into()));
        assert_eq!(
            plan.rank_tiers,
            vec![
                RankTier {
                    rank: 4,
                    fts_match: r#"{subject sender} : ("la" + "factura"*)"#.into(),
                },
                RankTier {
                    rank: 3,
                    fts_match: r#""la" + "factura"*"#.into(),
                },
            ]
        );
    }

    #[test]
    fn all_connector_query_keeps_every_word() {
        let plan = text_query_plan("de la").unwrap();
        assert_eq!(plan.filter, TextFilter::Match(r#"("de"* AND "la"*)"#.into()));
        assert_eq!(plan.rank_tiers.len(), 4);
    }

    #[test]
    fn single_word_and_boolean_or_stay_unranked() {
        for text in [
            "factura",
            "invoice OR receipt",
            "-draft",
            "invoice OR -draft",
            "(a OR b) c",
        ] {
            let plan = text_query_plan(text).unwrap();
            assert!(plan.rank_tiers.is_empty(), "{text:?} should stay chronological");
        }
    }

    #[test]
    fn explicit_quoted_phrase_boosts_subject_and_sender() {
        let plan = text_query_plan(r#""viaje a toledo""#).unwrap();
        assert_eq!(plan.filter, TextFilter::Match(r#""viaje a toledo""#.into()));
        assert_eq!(
            plan.rank_tiers,
            vec![RankTier {
                rank: 1,
                fts_match: r#"{subject sender} : "viaje a toledo""#.into(),
            }]
        );
    }

    #[test]
    fn multi_word_with_negation_keeps_negation_and_ranks_positive_words() {
        let plan = text_query_plan("viaje a toledo -cancelado").unwrap();
        assert_eq!(
            plan.filter,
            TextFilter::Match(r#"(("viaje"* AND "toledo"*) NOT "cancelado"*)"#.into())
        );
        assert_eq!(plan.rank_tiers.len(), 4);
        assert_eq!(plan.rank_tiers[1].fts_match, r#""viaje" + "a" + "toledo"*"#);
    }
}
