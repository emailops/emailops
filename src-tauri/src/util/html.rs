/// Strip HTML tags, style/script blocks, and entities for FTS indexing.
/// Produces clean text content from email HTML bodies so that HTML tag names
/// (e.g. "table", "div", "style") don't pollute search results.
pub fn strip_html_for_fts(html: &str) -> String {
    if !html.contains('<') {
        return decode_html_entities(html);
    }

    // Byte-level scan: tag names are ASCII, so `eq_ignore_ascii_case` on a
    // byte slice avoids allocating a lowercased String per tag.  Content chars
    // are re-emitted via str slicing at UTF-8 boundaries.
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len() / 2);
    let mut i = 0;
    let mut in_tag = false;
    let mut skip_until: Option<&'static [u8]> = None;

    while i < bytes.len() {
        if let Some(close_tag) = skip_until {
            if i + close_tag.len() <= bytes.len() && bytes[i..i + close_tag.len()].eq_ignore_ascii_case(close_tag) {
                skip_until = None;
                in_tag = false;
                i += close_tag.len();
                continue;
            }
            i += 1;
            continue;
        }
        let b = bytes[i];
        if b == b'<' {
            // `Name <addr@host>` in plain-text mail is not a tag: keep the
            // address. Real tags carry spaces or `=` before any `@`.
            if let Some(addr) = angle_bracket_address(&html[i + 1..]) {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push_str(addr);
                out.push(' ');
                i += addr.len() + 2;
                continue;
            }
            if bytes.len() - i >= 6 && bytes[i..i + 6].eq_ignore_ascii_case(b"<style") {
                skip_until = Some(b"</style>");
            } else if bytes.len() - i >= 7 && bytes[i..i + 7].eq_ignore_ascii_case(b"<script") {
                skip_until = Some(b"</script>");
            }
            in_tag = true;
            i += 1;
            continue;
        }
        if b == b'>' {
            in_tag = false;
            if !out.ends_with(' ') {
                out.push(' ');
            }
            i += 1;
            continue;
        }
        if !in_tag {
            // Copy one UTF-8 char via str slicing (safe at char boundaries).
            // UTF-8 leading byte encodes length: 0xxxxxxx=1, 110xxxxx=2,
            // 1110xxxx=3, 11110xxx=4. `b < 0xC0` covers ASCII and stray
            // continuation bytes (shouldn't land here on valid str input).
            let ch_len = if b < 0xC0 {
                1
            } else if b < 0xE0 {
                2
            } else if b < 0xF0 {
                3
            } else {
                4
            };
            let end = (i + ch_len).min(bytes.len());
            out.push_str(&html[i..end]);
            i = end;
            continue;
        }
        i += 1;
    }

    decode_html_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `rest` starts right after a `<`: the address it wraps when it reads
/// `addr@host>`, e.g. the `<ana@site.example>` of `Ana <ana@site.example>`.
fn angle_bracket_address(rest: &str) -> Option<&str> {
    let end = rest.find('>')?;
    let inner = &rest[..end];
    let looks_like_address = inner.contains('@')
        && !inner.starts_with('/')
        && !inner
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | '<'));
    looks_like_address.then_some(inner)
}

/// Named references decoded besides the numeric ones: the five of HTML
/// escaping, the non-breaking space (as a plain space), the zero-width
/// non-joiner newsletters pad previews with, and the accented letters and
/// marks of Spanish text.
const NAMED_ENTITIES: &[(&str, char)] = &[
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", ' '),
    ("zwnj", '\u{200C}'),
    ("aacute", 'á'),
    ("eacute", 'é'),
    ("iacute", 'í'),
    ("oacute", 'ó'),
    ("uacute", 'ú'),
    ("Aacute", 'Á'),
    ("Eacute", 'É'),
    ("Iacute", 'Í'),
    ("Oacute", 'Ó'),
    ("Uacute", 'Ú'),
    ("ntilde", 'ñ'),
    ("Ntilde", 'Ñ'),
    ("uuml", 'ü'),
    ("Uuml", 'Ü'),
    ("iexcl", '¡'),
    ("iquest", '¿'),
];

/// The longest reference between `&` and `;`: `#x` and eight hex digits.
/// Bounds the look-ahead, so a stray `&` never scans the rest of the text.
const MAX_ENTITY_LEN: usize = 10;

/// Decode HTML character references: decimal (`&#NNN;`) and hex (`&#xHH;`)
/// ones — newsletters encode emoji and invisible spacers that way — and the
/// named ones in `NAMED_ENTITIES`. One pass, so text escaped twice (Gmail
/// sends a typed `&lt;` as `&amp;lt;`) comes out escaped once. Unknown or
/// malformed references are left as they are.
pub fn decode_html_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let decoded = after
            .bytes()
            .take(MAX_ENTITY_LEN + 1)
            .position(|b| b == b';')
            .and_then(|end| entity_char(&after[..end]).map(|ch| (ch, end)));
        match decoded {
            Some((ch, end)) => {
                out.push(ch);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The character a reference names (`amp`, `#39`, `#x1F468`), if any.
fn entity_char(name: &str) -> Option<char> {
    let Some(number) = name.strip_prefix('#') else {
        return NAMED_ENTITIES.iter().find(|(n, _)| *n == name).map(|&(_, ch)| ch);
    };
    let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => number.parse::<u32>().ok(),
    };
    code.and_then(char::from_u32)
}

/// Strip HTML tags only — no style/script block handling, no entity decoding.
/// Cheap single-pass scan suited for embedding-chunk preparation where the
/// downstream model handles entities and odd whitespace anyway.
pub fn strip_html_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// Split a provider's draft body into `(plain_text, body_html)`.
///
/// Provider `list_drafts` responses hand us the message body as HTML (Outlook
/// always, Gmail after `parse_message` reassembles it). The drafts table and
/// the composer expect the split shape: `body` = plain text (previews, search)
/// and `body_html` = the rich source the editor renders. Storing HTML in `body`
/// with `body_html = None` makes the composer fall back to escaping the HTML as
/// literal text — the raw `<html><head>…` bug.
///
/// A body with no `<` is already plain text: return it as-is with `None` so the
/// composer wraps it itself (preserving newlines via its own text→HTML path).
pub fn split_draft_body(body: &str) -> (String, Option<String>) {
    if body.contains('<') {
        (strip_html_for_fts(body), Some(body.to_string()))
    } else {
        (body.to_string(), None)
    }
}

/// Largest body that inlining `cid:` images may produce.
pub const MAX_INLINED_BODY_BYTES: usize = 32 * 1024 * 1024;

/// The id in a `Content-ID` header, or in Graph's `contentId`: without the
/// whitespace and angle brackets around it.
pub fn trim_content_id(raw: &str) -> &str {
    raw.trim().trim_matches(|c| c == '<' || c == '>').trim()
}

/// The raster format of an image, from its first 12 bytes.
fn sniff_image_type(start: &[u8]) -> Option<&'static str> {
    match start {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// An inline image as a `data:` URI. One sent as `application/octet-stream`
/// gets the type its bytes show: the editor and the CSS sanitizer only take
/// `data:image/…`.
pub fn image_data_uri(mime_type: &str, base64_data: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};

    let sniffed = if mime_type.eq_ignore_ascii_case("application/octet-stream") {
        // 16 characters of base64 are 12 bytes.
        base64_data
            .get(..16)
            .and_then(|start| STANDARD.decode(start).ok())
            .and_then(|start| sniff_image_type(&start))
    } else {
        None
    };
    let mime_type = sniffed.unwrap_or(mime_type);
    format!("data:{mime_type};base64,{base64_data}")
}

/// Where the id starts in every `cid:` URL of `html`. The scheme has no case,
/// and a longer word that ends like it (`acid:`) is not one.
fn cid_url_ids(html: &str) -> impl Iterator<Item = usize> + '_ {
    html.match_indices(':').filter_map(|(colon, _)| {
        let scheme = html.get(colon.checked_sub(3)?..colon)?;
        let before = html[..colon - 3].chars().next_back();
        let in_word = before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'));
        (scheme.eq_ignore_ascii_case("cid") && !in_word).then_some(colon + 1)
    })
}

/// How a quote is written inside an attribute that uses the same quote.
const QUOTE_ENTITIES: [&str; 6] = ["&quot;", "&#34;", "&#x22;", "&apos;", "&#39;", "&#x27;"];

/// Whether a `cid:` URL ends where `rest` starts.
fn ends_cid_reference(rest: &str) -> bool {
    rest.is_empty()
        || rest.starts_with(|c: char| matches!(c, '"' | '\'' | ')' | '>') || c.is_whitespace())
        || QUOTE_ENTITIES.iter().any(|quote| {
            rest.get(..quote.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(quote))
        })
}

/// Longest `Content-ID` looked for: a header line cannot be longer (RFC 5322).
/// Bounds the work a message made of `cid:` URLs can ask for.
const MAX_CONTENT_ID_BYTES: usize = 998;

/// Length of the id at the start of `rest` when it is `content_id`, written as
/// is or percent-encoded (RFC 2392).
fn content_id_len(rest: &str, content_id: &str) -> Option<usize> {
    if content_id.len() > MAX_CONTENT_ID_BYTES {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut len = 0;
    for expected in content_id.bytes() {
        let escaped = || {
            let hex = rest.get(len + 1..len + 3)?;
            // `from_str_radix` also takes a sign.
            let digits = hex.bytes().all(|b| b.is_ascii_hexdigit());
            digits.then(|| u8::from_str_radix(hex, 16).ok())?
        };
        if *bytes.get(len)? == b'%' && escaped() == Some(expected) {
            len += 3;
        } else if bytes[len] == expected {
            len += 1;
        } else {
            return None;
        }
    }
    ends_cid_reference(rest.get(len..)?).then_some(len)
}

/// Whether `html` holds any `cid:` URL.
pub fn has_cid_url(html: &str) -> bool {
    cid_url_ids(html).next().is_some()
}

/// Whether `html` points at the part carrying `content_id`.
pub fn references_content_id(html: &str, content_id: &str) -> bool {
    cid_url_ids(html).any(|start| content_id_len(&html[start..], content_id).is_some())
}

/// How many attributes and `url(…)` values of `html` hold a `cid:` URL. Text
/// that only mentions the scheme does not count.
pub fn count_cid_references(html: &str) -> usize {
    cid_url_ids(html)
        .filter(|start| {
            let before = html[..start - "cid:".len()].trim_end();
            let opened = before.ends_with(['"', '\'', '=', '('])
                || QUOTE_ENTITIES.iter().any(|quote| {
                    let last = before.len().checked_sub(quote.len()).and_then(|at| before.get(at..));
                    last.is_some_and(|last| last.eq_ignore_ascii_case(quote))
                });
            opened && !ends_cid_reference(&html[*start..])
        })
        .count()
}

/// Replace every `cid:` URL of `html` that points at `content_id` with
/// `replacement`.
///
/// A reference only matches when the id ends there — at a quote, paren, `>`,
/// whitespace or the end of the text. A plain substring replace let `cid:img1`
/// also rewrite the front of `cid:img10`, corrupting that image.
///
/// Each reference gets a full copy of the image, so a sender can repeat one
/// reference until the body is gigabytes. Once inlining would take the body
/// past [`MAX_INLINED_BODY_BYTES`], the remaining references stay links.
pub fn replace_cid_reference(html: &str, content_id: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut copied = 0usize;
    // Length of the result if every reference left from here stays a link.
    let mut projected = html.len();
    let mut skipped = 0usize;
    for id_start in cid_url_ids(html) {
        let Some(id_len) = content_id_len(&html[id_start..], content_id) else {
            continue;
        };
        let (start, end) = (id_start - "cid:".len(), id_start + id_len);
        // An id can itself hold `cid:`: this one was replaced with the last.
        if start < copied {
            continue;
        }
        let inlined = projected - (end - start) + replacement.len();
        if inlined > MAX_INLINED_BODY_BYTES {
            skipped += 1;
            continue;
        }
        out.push_str(&html[copied..start]);
        out.push_str(replacement);
        copied = end;
        projected = inlined;
    }
    out.push_str(&html[copied..]);
    if skipped > 0 {
        crate::services::logger::log(
            "debug",
            "sync",
            format!(
                "{skipped} inline image reference(s) left as links: the body would pass {MAX_INLINED_BODY_BYTES} bytes"
            ),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn cid_replacement_does_not_touch_a_longer_cid_sharing_the_prefix() {
        let html = r#"<img src="cid:img1"><img src="cid:img10">"#;
        let out = super::replace_cid_reference(html, "img1", "data:image/png;base64,AAA");
        assert_eq!(out, r#"<img src="data:image/png;base64,AAA"><img src="cid:img10">"#);
    }

    #[test]
    fn cid_replacement_matches_every_terminator() {
        let html = "<img src='cid:a'> url(cid:a) cid:a\n<img src=cid:a>cid:a";
        let out = super::replace_cid_reference(html, "a", "X");
        assert_eq!(out, "<img src='X'> url(X) X\n<img src=X>X");
    }

    #[test]
    fn cid_replacement_reads_the_reference_as_a_url() {
        let cases = [
            // The scheme has no case (RFC 3986).
            (r#"<IMG SRC="CID:logo">"#, "logo", r#"<IMG SRC="X">"#),
            // The id is percent-encoded (RFC 2392).
            (r#"<img src="cid:logo%40host">"#, "logo@host", r#"<img src="X">"#),
            // An id may hold a character that also ends a reference.
            (r#"<img src="cid:logo (1)">"#, "logo (1)", r#"<img src="X">"#),
            (r#"<img src="cid:logo%20(1)">"#, "logo (1)", r#"<img src="X">"#),
            (r#"<img src="cid:logo%4">"#, "logo@", r#"<img src="cid:logo%4">"#),
            // A match inside one already replaced.
            ("cid:a cid:a cid:a", "a cid:a", "X cid:a"),
            ("é:cid:ñ cid:é", "é", "é:cid:ñ X"),
            ("cid:%C3%A9", "é", "X"),
            // Quotes inside an attribute are written as entities.
            (
                "url(&quot;cid:a&quot;) url(&#39;cid:a&#39;)",
                "a",
                "url(&quot;X&quot;) url(&#39;X&#39;)",
            ),
            ("url(&#x27;cid:a&#X27;)", "a", "url(&#x27;X&#X27;)"),
            ("cid:a&b", "a", "cid:a&b"),
            // An escape is two hex digits, with no sign.
            ("cid:a%+1", "a\u{1}", "cid:a%+1"),
            // A word that ends like the scheme.
            (
                "<p>lucid:a, ácid:a, x-cid:a</p>",
                "a",
                "<p>lucid:a, ácid:a, x-cid:a</p>",
            ),
        ];
        for (html, content_id, expected) in cases {
            assert_eq!(super::replace_cid_reference(html, content_id, "X"), expected);
        }
    }

    #[test]
    fn a_word_ending_in_cid_is_not_a_cid_url() {
        assert!(!super::has_cid_url("<p>The acid: test</p>"));
        assert!(super::has_cid_url("url(cid:a)"));
    }

    /// The editor and the CSS sanitizer only take `data:image/…`.
    #[test]
    fn an_image_sent_with_a_generic_type_gets_its_own() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let generic = "application/octet-stream";
        let cases: [(&str, &[u8], &str); 7] = [
            (generic, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", "image/png"),
            (
                "Application/Octet-Stream",
                b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01",
                "image/jpeg",
            ),
            (generic, b"GIF89a\x01\0\x01\0\0\0", "image/gif"),
            (generic, b"RIFF\x24\0\0\0WEBPVP8 ", "image/webp"),
            (generic, b"RIFF\x24\0\0\0WAVEfmt ", generic),
            (generic, b"hi", generic),
            ("image/bmp", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", "image/bmp"),
        ];
        for (sent_as, bytes, shown_as) in cases {
            let data = STANDARD.encode(bytes);
            assert_eq!(
                super::image_data_uri(sent_as, &data),
                format!("data:{shown_as};base64,{data}")
            );
        }
    }

    /// Comparing each reference with everything after it took time that grew
    /// with the square of the body, so one crafted message stopped the sync.
    #[test]
    fn a_body_made_of_references_is_read_quickly() {
        let html = "cid:".repeat(500_000);
        let long_id = "cid:".repeat(100_000) + "x";
        let started = std::time::Instant::now();
        for id in ["logo", long_id.as_str()] {
            assert!(!super::references_content_id(&html, id));
            assert_eq!(super::replace_cid_reference(&html, id, "X"), html);
        }
        assert_eq!(super::count_cid_references(&html), 0);
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }

    fn data_uri_of(bytes: usize) -> String {
        format!("data:image/png;base64,{}", "A".repeat(bytes))
    }

    /// A few KB of HTML repeating one `cid:` reference used to inline the
    /// image once per occurrence: a body of gigabytes that SQLite refuses.
    #[test]
    fn many_references_to_one_image_stay_under_the_inlining_cap() {
        // Past the cap the skip is logged through the global logger.
        let _g = crate::services::events::seam_test_lock();
        let html = r#"<img src="cid:a">"#.repeat(10_000);
        let out = super::replace_cid_reference(&html, "a", &data_uri_of(1024 * 1024));
        assert!(out.len() <= super::MAX_INLINED_BODY_BYTES, "{} bytes", out.len());
    }

    #[test]
    fn references_left_as_links_are_logged_at_debug_without_content() {
        let _g = crate::services::events::seam_test_lock();
        let logger = crate::services::logger::install_for_testing();
        let html = r#"<img src="cid:logo-x1">"#.repeat(40);
        super::replace_cid_reference(&html, "logo-x1", &data_uri_of(1024 * 1024));
        let events = logger.events();
        crate::services::logger::install(std::sync::Arc::new(crate::services::logger::NoopLogger));

        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!((events[0].level.as_str(), events[0].source.as_str()), ("debug", "sync"));
        assert!(
            events[0].message.contains("9 inline image reference(s)"),
            "{}",
            events[0].message
        );
        assert!(!events[0].message.contains("logo-x1"), "{}", events[0].message);
        assert!(!events[0].message.contains("base64"), "{}", events[0].message);
    }

    #[test]
    fn references_past_the_inlining_cap_stay_links() {
        let _g = crate::services::events::seam_test_lock();
        let html = r#"<img src="cid:a">"#.repeat(40);
        let out = super::replace_cid_reference(&html, "a", &data_uri_of(1024 * 1024));
        assert!(out.len() <= super::MAX_INLINED_BODY_BYTES, "{} bytes", out.len());
        assert!(
            out.starts_with(r#"<img src="data:image/png;base64,"#),
            "the first ones still inline"
        );
        assert!(out.ends_with(r#"<img src="cid:a">"#), "the last ones stay links");
    }

    #[test]
    fn distinct_images_that_fit_under_the_cap_are_all_inlined() {
        let mut html = r#"<img src="cid:a"><img src="cid:b"><img src="cid:c">"#.to_string();
        for cid in ["a", "b", "c"] {
            html = super::replace_cid_reference(&html, cid, &data_uri_of(10 * 1024 * 1024));
        }
        assert!(!html.contains("cid:"), "every image inlined");
    }
    use super::*;

    #[test]
    fn strip_keeps_an_address_written_in_angle_brackets() {
        // Plain-text mail names people as `Name <addr>`. Read as a tag, the
        // address vanished from the search index and from the text Lens
        // extraction sends the model.
        let got = strip_html_for_fts("From: Sam Lee <sam.lee@mail.example>\nSubject: Hi");
        assert_eq!(got, "From: Sam Lee sam.lee@mail.example Subject: Hi");
    }

    #[test]
    fn strip_still_removes_real_tags_around_addresses() {
        let got = strip_html_for_fts(r#"<p>Write to <a href="mailto:ana@site.example">ana@site.example</a></p>"#);
        assert_eq!(got, "Write to ana@site.example");
    }

    #[test]
    fn split_draft_body_keeps_html_and_derives_plain() {
        let html = "<html><head><style>.x{color:red}</style></head><body><div>Hola</div><div>Mundo</div></body></html>";
        let (plain, body_html) = split_draft_body(html);
        // Rich source preserved verbatim for the editor.
        assert_eq!(body_html.as_deref(), Some(html));
        // Plain rendering drops tags + style blocks, so previews aren't HTML soup.
        assert_eq!(plain, "Hola Mundo");
        assert!(!plain.contains('<'));
    }

    #[test]
    fn split_draft_body_leaves_plain_text_alone() {
        let (plain, body_html) = split_draft_body("just plain text");
        assert_eq!(plain, "just plain text");
        assert_eq!(body_html, None);
    }

    #[test]
    fn decodes_named_entities() {
        assert_eq!(
            decode_html_entities("a &amp; b &lt;c&gt; &quot;d&quot;"),
            "a & b <c> \"d\""
        );
    }

    #[test]
    fn decodes_decimal_numeric_entity() {
        // U+1F468 MAN — substack newsletters encode emoji as numeric refs.
        assert_eq!(decode_html_entities("&#128104;"), "👨");
    }

    #[test]
    fn decodes_hex_numeric_entity() {
        assert_eq!(decode_html_entities("&#x1F468;"), "👨");
        assert_eq!(decode_html_entities("&#X1f468;"), "👨");
    }

    #[test]
    fn decodes_decimal_entity_in_running_text() {
        // 8364 = € EURO SIGN
        assert_eq!(decode_html_entities("price: &#8364;10"), "price: €10");
    }

    #[test]
    fn decodes_spanish_accents_and_inverted_marks() {
        assert_eq!(
            decode_html_entities("&iquest;S&iacute;? &iexcl;Canci&oacute;n de caf&eacute;!"),
            "¿Sí? ¡Canción de café!"
        );
    }

    #[test]
    fn decodes_apos_and_the_zero_width_non_joiner() {
        assert_eq!(decode_html_entities("it&apos;s&zwnj;"), "it's\u{200C}");
    }

    #[test]
    fn decodes_text_escaped_twice_only_once() {
        // Gmail sends a literal `&lt;` typed in a message as `&amp;lt;`.
        assert_eq!(
            decode_html_entities("write &amp;lt;b&amp;gt; for bold"),
            "write &lt;b&gt; for bold"
        );
    }

    #[test]
    fn leaves_an_unknown_named_entity_and_a_bare_ampersand_untouched() {
        assert_eq!(decode_html_entities("a &bogus; b & c"), "a &bogus; b & c");
    }

    #[test]
    fn leaves_invalid_numeric_entity_untouched() {
        // Out-of-range code point — char::from_u32 fails, keep literal.
        assert_eq!(decode_html_entities("&#999999999;"), "&#999999999;");
        // No terminating semicolon.
        assert_eq!(decode_html_entities("&#128104 plain"), "&#128104 plain");
        // Non-numeric body.
        assert_eq!(decode_html_entities("&#abc;"), "&#abc;");
    }
}
