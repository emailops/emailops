//! Sanitization for HTML composed in the rich-text editor before it ships to
//! a provider.
//!
//! We do NOT trust the frontend to produce safe HTML even though the Tiptap
//! editor only emits an allowlisted subset — anyone can hand-craft a payload
//! and call `send_new_email` directly via the Tauri IPC bridge. The backend
//! is the security boundary.
//!
//! The policy here is intentionally narrower than incoming email rendering
//! (`sanitizeEmailHtml` on the frontend): what the compose editor can produce,
//! inline images via `cid:` URIs, and the table/inline-style formatting a
//! draft written in the provider's own client carries, so sending that draft
//! from here does not flatten it.

use ammonia::{Builder, UrlRelative};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

/// Maximum number of distinct stripped tags / attributes / CSS properties
/// reported in a single inspection response.
const MAX_DIAGNOSTIC_ITEMS: usize = 20;

/// HTML tags allowed in outgoing composed messages and signatures.
pub const ALLOWED_TAGS: &[&str] = &[
    "p",
    "br",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "strike",
    "sub",
    "sup",
    "small",
    "font",
    "center",
    "code",
    "pre",
    "blockquote",
    "ul",
    "ol",
    "li",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "a",
    "img",
    "span",
    "div",
    "hr",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "caption",
    "colgroup",
    "col",
];

/// HTML attributes allowed on tags in [`ALLOWED_TAGS`].
pub const ALLOWED_ATTRIBUTES: &[&str] = &[
    "href",
    "src",
    "alt",
    "title",
    "style",
    "align",
    "valign",
    "width",
    "height",
    "bgcolor",
    "color",
    "face",
    "size",
    "border",
    "cellpadding",
    "cellspacing",
    "colspan",
    "rowspan",
    "span",
    "dir",
];

/// Absolute URL schemes allowed in `href` / `src`.
pub const ALLOWED_URL_SCHEMES: &[&str] = &["http", "https", "mailto", "tel", "cid", "data"];

/// Inline-style properties that survive. None of them can take a `url()`, so
/// a kept declaration cannot load or run anything.
const STYLE_PROPERTIES: &[&str] = &[
    "color",
    "background-color",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "text-align",
    "text-decoration",
    "text-indent",
    "text-transform",
    "line-height",
    "letter-spacing",
    "white-space",
    "vertical-align",
    "display",
    "width",
    "min-width",
    "max-width",
    "height",
    "min-height",
    "max-height",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-color",
    "border-style",
    "border-width",
    "border-radius",
    "border-collapse",
    "border-spacing",
    "list-style-type",
];

/// Safe layout values for the CSS `display` property in outgoing mail.
/// Excludes `display: none` so imported drafts and signatures do not introduce
/// invisible `display: none` blocks into the visual editor.
const ALLOWED_DISPLAY_VALUES: &[&str] = &["block", "inline", "inline-block", "table", "table-row", "table-cell"];

/// Elements whose body is raw text / RCDATA in HTML5 (quotes do not prevent
/// the closing tag).
const RAW_TEXT_TAGS: &[&str] = &[
    "script", "style", "title", "textarea", "iframe", "xmp", "noembed", "noframes",
];

/// Document wrapper tags ignored in stripped-tag diagnostics so pasting a full
/// snippet wrapped in `<html><body>...</body></html>` stays actionable.
const IGNORED_WRAPPER_TAGS: &[&str] = &["html", "head", "body"];

/// Output of [`sanitize_outgoing_html_with_diagnostics`]: the sanitized HTML
/// plus sorted, deduplicated lists of disallowed markup removed from it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SanitizedHtmlReport {
    pub html: String,
    pub stripped_tags: Vec<String>,
    pub stripped_attributes: Vec<String>,
    pub stripped_styles: Vec<String>,
    /// Allowed URL-bearing attributes (`href`, `src`) whose values were dropped
    /// because their scheme is disallowed or the URL is relative.
    pub stripped_urls: Vec<String>,
}

/// Remove CSS `/* ... */` comments. Handles `/*/` (not self-closing) and
/// truncates unclosed comments to EOF (matching CSS Syntax Level 3).
fn strip_css_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                break;
            }
            out.push(' ');
        } else if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Split a comment-free inline `style` string into `(declaration, malformed)`
/// pairs following CSS Syntax Level 3 string/paren rules (newlines inside a
/// quoted string end `<bad-string-token>` and mark the declaration malformed).
fn split_css_declarations(input: &str) -> Vec<(&str, bool)> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut quote: Option<u8> = None;
    let mut paren_depth: usize = 0;
    let mut malformed = false;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\n' || b == b'\r' || b == 0x0C {
                quote = None;
                malformed = true;
            } else if b == q {
                quote = None;
            } else if b == b'\\' {
                malformed = true;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'(' => paren_depth = paren_depth.saturating_add(1),
                b')' => {
                    if paren_depth == 0 {
                        malformed = true;
                    } else {
                        paren_depth -= 1;
                    }
                }
                b';' if paren_depth == 0 => {
                    out.push((&input[start..i], malformed));
                    start = i + 1;
                    malformed = false;
                }
                _ => {}
            }
        }
        i += 1;
    }

    if start < bytes.len() {
        if quote.is_some() || paren_depth > 0 {
            malformed = true;
        }
        out.push((&input[start..], malformed));
    }
    out
}

/// Sanitize a single `style` attribute value, returning `(clean_style,
/// stripped_property_names)`. Single source of truth for both
/// [`sanitize_outgoing_html`] and [`sanitize_outgoing_html_with_diagnostics`].
fn sanitize_style_attribute(style: &str) -> (String, Vec<String>) {
    let uncommented = strip_css_comments(style);
    let mut kept = Vec::new();
    let mut stripped = BTreeSet::new();

    for (raw_decl, malformed) in split_css_declarations(&uncommented) {
        let trimmed = raw_decl.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((raw_prop, raw_val)) = trimmed.split_once(':') else {
            continue;
        };
        let prop = raw_prop.trim().to_ascii_lowercase();
        let val = raw_val.trim();
        if prop.is_empty() || val.is_empty() {
            continue;
        }

        let has_control = val.bytes().any(|b| b < 0x20 && b != b'\t' && b != b'\n' && b != b'\r');
        let val_lower = val.to_ascii_lowercase();
        let has_unsafe_token = ["url(", "expression(", "\\", "@", "javascript:"]
            .iter()
            .any(|needle| val_lower.contains(needle));
        let prop_allowed = STYLE_PROPERTIES.contains(&prop.as_str());
        let display_ok = prop != "display" || ALLOWED_DISPLAY_VALUES.contains(&val_lower.as_str());

        if !malformed && !has_control && !has_unsafe_token && prop_allowed && display_ok {
            kept.push(format!("{prop}: {val}"));
        } else if prop
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            stripped.insert(prop);
        }
    }

    (kept.join("; "), stripped.into_iter().collect())
}

/// Decode numeric (`&#58;`, `&#x3a;`) and common named character references in
/// an attribute value so diagnostic URL checks match how HTML5 parsers decode
/// `href` / `src` before checking the scheme.
fn decode_html_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = bytes[i + 1..].iter().position(|&b| b == b';') {
                let entity = &raw[i + 1..i + 1 + semi_rel];
                let decoded = if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    match entity.to_ascii_lowercase().as_str() {
                        "colon" => Some(':'),
                        "amp" => Some('&'),
                        "sol" => Some('/'),
                        "tab" => Some('\t'),
                        "newline" => Some('\n'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        _ => None,
                    }
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    i += semi_rel + 2;
                    continue;
                }
            }
        }
        if let Some(ch) = raw[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Whether `raw` is an absolute URL whose scheme is on [`ALLOWED_URL_SCHEMES`].
fn is_allowed_url(raw: &str) -> bool {
    let decoded = decode_html_entities(raw);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        return true;
    }
    let Some((scheme, _rest)) = trimmed.split_once(':') else {
        return false;
    };
    if scheme.is_empty()
        || !scheme.as_bytes()[0].is_ascii_alphabetic()
        || !scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.')
    {
        return false;
    }
    let lower = scheme.to_ascii_lowercase();
    ALLOWED_URL_SCHEMES.contains(&lower.as_str())
}

fn find_ascii_case_insensitive_end_tag(bytes: &[u8], start: usize, tag: &str) -> usize {
    let tag_bytes = tag.as_bytes();
    let mut i = start;
    while i + 2 + tag_bytes.len() <= bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1] == b'/'
            && bytes[i + 2..i + 2 + tag_bytes.len()].eq_ignore_ascii_case(tag_bytes)
        {
            let after = i + 2 + tag_bytes.len();
            if after >= bytes.len() || matches!(bytes[after], b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | 0x0C) {
                let mut end = after;
                while end < bytes.len() && bytes[end] != b'>' {
                    end += 1;
                }
                return if end < bytes.len() { end + 1 } else { bytes.len() };
            }
        }
        i += 1;
    }
    bytes.len()
}

/// Linear read-only HTML5-aware scanner used ONLY to report stripped tags,
/// disallowed attributes, and disallowed/relative URLs for user feedback.
/// Sanitization itself is always performed by `ammonia`.
fn scan_disallowed_markup(html: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let bytes = html.as_bytes();
    let mut stripped_tags = BTreeSet::new();
    let mut stripped_attributes = BTreeSet::new();
    let mut stripped_urls = BTreeSet::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }

        // Comments: `<!-- ... -->` including abbreviated `<!-->` and `<!--->`.
        if bytes[i..].starts_with(b"<!--") {
            let after = i + 4;
            if after < bytes.len() && bytes[after] == b'>' {
                i = after + 1;
            } else if after + 1 < bytes.len() && bytes[after] == b'-' && bytes[after + 1] == b'>' {
                i = after + 2;
            } else {
                let mut j = after;
                let mut found = bytes.len();
                while j + 2 < bytes.len() {
                    if bytes[j] == b'-' && bytes[j + 1] == b'-' && bytes[j + 2] == b'>' {
                        found = j + 3;
                        break;
                    }
                    j += 1;
                }
                i = found;
            }
            continue;
        }

        // CDATA sections: `<![CDATA[ ... ]]>`.
        if bytes[i..].starts_with(b"<![CDATA[") {
            let mut j = i + 9;
            let mut found = bytes.len();
            while j + 2 < bytes.len() {
                if bytes[j] == b']' && bytes[j + 1] == b']' && bytes[j + 2] == b'>' {
                    found = j + 3;
                    break;
                }
                j += 1;
            }
            i = found;
            continue;
        }

        // Doctype, processing instructions (`<?...>`), bogus comments (`<!...>`),
        // and closing tags (`</...>`).
        if i + 1 < bytes.len() && matches!(bytes[i + 1], b'!' | b'?' | b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'>' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }

        // Opening tag `<tag ...>`.
        if i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_alphabetic() {
            i += 1;
            continue;
        }

        let name_start = i + 1;
        let mut j = name_start;
        while j < bytes.len() && !matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | 0x0C | b'/' | b'>') {
            j += 1;
        }
        let tag = html[name_start..j].to_ascii_lowercase();
        let tag_allowed = ALLOWED_TAGS.contains(&tag.as_str());
        if !tag_allowed && !IGNORED_WRAPPER_TAGS.contains(&tag.as_str()) {
            stripped_tags.insert(tag.clone());
        }

        // Parse attributes up to `>`.
        let mut self_closing = false;
        while j < bytes.len() {
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | 0x0C) {
                j += 1;
            }
            if j >= bytes.len() {
                break;
            }
            if bytes[j] == b'>' {
                j += 1;
                break;
            }
            if bytes[j] == b'/' {
                if j + 1 < bytes.len() && bytes[j + 1] == b'>' {
                    self_closing = true;
                    j += 2;
                    break;
                }
                j += 1;
                continue;
            }

            // Attribute name.
            let attr_start = j;
            while j < bytes.len() && !matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | 0x0C | b'=' | b'/' | b'>') {
                j += 1;
            }
            let attr_name = html[attr_start..j].to_ascii_lowercase();

            // Optional `= value`.
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | 0x0C) {
                j += 1;
            }
            let mut attr_value: Option<&str> = None;
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | 0x0C) {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let q = bytes[j];
                    j += 1;
                    let val_start = j;
                    while j < bytes.len() && bytes[j] != q {
                        j += 1;
                    }
                    attr_value = Some(&html[val_start..j]);
                    if j < bytes.len() {
                        j += 1;
                    }
                } else {
                    // Unquoted value: `/` stays part of the value unless
                    // immediately followed by `>`.
                    let val_start = j;
                    while j < bytes.len() && !matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | 0x0C | b'>') {
                        if bytes[j] == b'/' && j + 1 < bytes.len() && bytes[j + 1] == b'>' {
                            break;
                        }
                        j += 1;
                    }
                    attr_value = Some(&html[val_start..j]);
                }
            }

            if tag_allowed && !attr_name.is_empty() {
                let ignored = (tag == "a" && attr_name == "rel") || attr_name == "data-emailops-signature";
                if !ignored {
                    if !ALLOWED_ATTRIBUTES.contains(&attr_name.as_str()) {
                        stripped_attributes.insert(attr_name);
                    } else if (attr_name == "href" || attr_name == "src")
                        && attr_value.is_some_and(|v| !is_allowed_url(v))
                    {
                        stripped_urls.insert(attr_name);
                    }
                }
            }
        }

        i = if !self_closing && RAW_TEXT_TAGS.contains(&tag.as_str()) {
            find_ascii_case_insensitive_end_tag(bytes, j, &tag)
        } else {
            j
        };
    }

    (
        stripped_tags.into_iter().take(MAX_DIAGNOSTIC_ITEMS).collect(),
        stripped_attributes.into_iter().take(MAX_DIAGNOSTIC_ITEMS).collect(),
        stripped_urls.into_iter().take(MAX_DIAGNOSTIC_ITEMS).collect(),
    )
}

/// Strip every tag / attribute / URL scheme not on the compose allowlist.
///
/// Allowlist rationale:
/// - Formatting: `p`, `br`, `strong`, `em`, `u`, `s`, `code`, `pre`, `blockquote`,
///   `sub`, `sup`, `small`, `font`, `center`
/// - Lists: `ul`, `ol`, `li`
/// - Headings: `h1`-`h6` (Tiptap StarterKit emits these)
/// - Links: `a` with `href` only — schemes restricted to `http`, `https`, `mailto`
/// - Images: `img` with `src` / `alt` / `title` — `src` may be `cid:<id>` for
///   inline pasted images, plus `http`/`https`/`data` for compatibility
/// - Tables: `table`, `thead`, `tbody`, `tfoot`, `tr`, `th`, `td`, `caption`,
///   `colgroup`, `col` with their layout attributes
/// - Inline `style`, reduced to [`STYLE_PROPERTIES`] (and [`ALLOWED_DISPLAY_VALUES`]
///   for `display`) and to declarations that cannot load or run anything
///   (`expression()`, `url(javascript:)` and the like are dropped)
///
/// `<style>` blocks, relative/protocol-relative URLs, and the `background`
/// attribute stay out: they can fetch a remote resource when the recipient
/// opens the message.
pub fn sanitize_outgoing_html(html: &str) -> String {
    run_outgoing_sanitizer(html, None)
}

/// Sanitize outgoing HTML and also report disallowed tags, attributes, and CSS
/// properties removed from the input.
pub fn sanitize_outgoing_html_with_diagnostics(html: &str) -> SanitizedHtmlReport {
    let stripped_styles_sink = Arc::new(Mutex::new(BTreeSet::new()));
    let clean = run_outgoing_sanitizer(html, Some(Arc::clone(&stripped_styles_sink)));
    let (stripped_tags, stripped_attributes, stripped_urls) = scan_disallowed_markup(html);
    let stripped_styles = stripped_styles_sink
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .take(MAX_DIAGNOSTIC_ITEMS)
        .cloned()
        .collect();
    SanitizedHtmlReport {
        html: clean,
        stripped_tags,
        stripped_attributes,
        stripped_styles,
        stripped_urls,
    }
}

fn run_outgoing_sanitizer(html: &str, stripped_styles_sink: Option<Arc<Mutex<BTreeSet<String>>>>) -> String {
    let tags: HashSet<&str> = HashSet::from_iter(ALLOWED_TAGS.iter().copied());
    let url_schemes: HashSet<&str> = HashSet::from_iter(ALLOWED_URL_SCHEMES.iter().copied());
    let attrs: HashSet<&str> = HashSet::from_iter(ALLOWED_ATTRIBUTES.iter().copied());

    Builder::default()
        .tags(tags)
        .url_schemes(url_schemes)
        .url_relative(UrlRelative::Deny)
        .generic_attributes(attrs)
        .attribute_filter(move |_element, attribute, value| {
            if attribute == "style" {
                let (clean, dropped) = sanitize_style_attribute(value);
                if let Some(sink) = &stripped_styles_sink {
                    if !dropped.is_empty() {
                        let mut set = sink.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        for prop in dropped {
                            set.insert(prop);
                        }
                    }
                }
                if clean.is_empty() {
                    None
                } else {
                    Some(Cow::Owned(clean))
                }
            } else {
                Some(Cow::Borrowed(value))
            }
        })
        .strip_comments(true)
        .link_rel(Some("noopener noreferrer"))
        .clean(html)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_basic_formatting() {
        let out = sanitize_outgoing_html("<p>Hello <strong>world</strong> and <em>peace</em></p>");
        assert!(out.contains("<strong>world</strong>"));
        assert!(out.contains("<em>peace</em>"));
    }

    #[test]
    fn keeps_lists_and_blockquotes() {
        let html = "<ul><li>a</li><li>b</li></ul><blockquote>quoted</blockquote>";
        let out = sanitize_outgoing_html(html);
        assert!(out.contains("<ul>"));
        assert!(out.contains("<li>a</li>"));
        assert!(out.contains("<blockquote>quoted</blockquote>"));
    }

    #[test]
    fn keeps_cid_images_for_inline_pastes() {
        let out = sanitize_outgoing_html(r#"<p>see: <img src="cid:img1" alt="pic"></p>"#);
        assert!(
            out.contains(r#"src="cid:img1""#),
            "cid: src should survive — it's how inline pasted images reference MIME parts; got {out}"
        );
        assert!(out.contains(r#"alt="pic""#));
    }

    #[test]
    fn allows_http_https_data_image_sources() {
        for src in [
            "https://example.com/x.png",
            "http://example.com/x.png",
            "data:image/png;base64,AAAA",
        ] {
            let out = sanitize_outgoing_html(&format!(r#"<img src="{src}">"#));
            assert!(out.contains(src), "expected {src} to survive, got {out}");
        }
    }

    #[test]
    fn strips_script_tag_and_event_handlers() {
        let out = sanitize_outgoing_html(r#"<p onclick="alert(1)">hi</p><script>alert(2)</script>"#);
        assert!(!out.contains("script"));
        assert!(!out.contains("onclick"));
        assert!(!out.contains("alert"));
    }

    #[test]
    fn rejects_javascript_href() {
        let out = sanitize_outgoing_html(r#"<a href="javascript:alert(1)">x</a>"#);
        assert!(
            !out.contains("javascript:"),
            "javascript: scheme must be stripped, got {out}"
        );
    }

    #[test]
    fn rejects_file_and_unknown_schemes() {
        for href in ["file:///etc/passwd", "vbscript:msgbox(1)", "weird:thing"] {
            let out = sanitize_outgoing_html(&format!(r#"<a href="{href}">x</a>"#));
            assert!(!out.contains(href), "scheme should be stripped: {href} → {out}");
        }
    }

    #[test]
    fn keeps_tables_and_their_layout_attributes() {
        let html = r##"<table border="1" cellpadding="4" width="600"><thead><tr><th align="left">Item</th></tr></thead><tbody><tr><td colspan="2" bgcolor="#eeeeee" valign="top">x</td></tr></tbody></table>"##;
        let out = sanitize_outgoing_html(html);
        for kept in [
            "<table",
            "<thead>",
            "<tbody>",
            "<tr>",
            "<th",
            "<td",
            r#"border="1""#,
            r#"cellpadding="4""#,
            r#"width="600""#,
            r#"align="left""#,
            r#"colspan="2""#,
            r##"bgcolor="#eeeeee""##,
            r#"valign="top""#,
        ] {
            assert!(out.contains(kept), "expected {kept} to survive, got {out}");
        }
    }

    #[test]
    fn keeps_safe_inline_styles() {
        let out = sanitize_outgoing_html(
            r##"<p style="color: red; text-align: center; font-size: 14px">x</p><span style="background-color:#ff0">y</span>"##,
        );
        for kept in [
            "color:red",
            "text-align:center",
            "font-size:14px",
            "background-color:#ff0",
        ] {
            assert!(
                out.replace(' ', "").contains(kept),
                "expected {kept} to survive, got {out}"
            );
        }
    }

    #[test]
    fn drops_style_declarations_that_can_load_or_run_something() {
        let out = sanitize_outgoing_html(
            r#"<p style="color:red;background:url(javascript:alert(1));background-image:url(https://example.com/t.png);width:expression(alert(2));position:fixed">x</p>"#,
        );
        assert!(
            out.replace(' ', "").contains("color:red"),
            "safe declaration lost: {out}"
        );
        for gone in ["javascript", "url(", "expression", "position", "example.com"] {
            assert!(!out.contains(gone), "{gone} should be stripped, got {out}");
        }
    }

    #[test]
    fn strips_style_blocks_and_background_attributes() {
        let out = sanitize_outgoing_html(
            r#"<style>p { background: url(https://example.com/a.png) }</style><table><tr><td background="https://example.com/b.png">x</td></tr></table>"#,
        );
        assert!(!out.contains("<style"), "style block should be dropped, got {out}");
        assert!(!out.contains("example.com"), "remote background survived: {out}");
        assert!(out.contains("<td>x</td>"), "cell content should stay, got {out}");
    }

    #[test]
    fn strips_iframes_and_embeds() {
        for html in [
            "<iframe src='https://evil'></iframe>",
            "<object data='https://evil'></object>",
            "<embed src='https://evil'>",
            "<form action='https://evil'><input></form>",
        ] {
            let out = sanitize_outgoing_html(html);
            assert!(!out.contains("evil"), "embedded payload survived: {html} → {out}");
        }
    }

    /// RUSTSEC-2026-0533: mutation XSS needs MathML/SVG plus a raw-text tag on
    /// the allowlist. Neither is on it, so the gadget never reaches the output.
    #[test]
    fn strips_mathml_svg_and_raw_text_tags() {
        let out = sanitize_outgoing_html(
            "<math><mi><svg><style><img src=x onerror=alert(1)></style></svg></mi></math>\
             <svg><foreignObject><math><title>t</title></math></foreignObject></svg>",
        );
        for tag in ["<math", "<mi", "<svg", "<foreignobject", "<style", "<title", "onerror"] {
            assert!(!out.to_ascii_lowercase().contains(tag), "{tag} survived: {out}");
        }
    }

    #[test]
    fn strips_html_comments() {
        let out = sanitize_outgoing_html("<p>hi</p><!-- secret note -->");
        assert!(!out.contains("secret note"));
    }

    #[test]
    fn safe_http_link_gets_rel_noopener() {
        let out = sanitize_outgoing_html(r#"<a href="https://example.com">x</a>"#);
        assert!(out.contains(r#"href="https://example.com""#));
        assert!(out.contains("noopener"), "rel should add noopener, got {out}");
    }

    #[test]
    fn empty_input_returns_empty() {
        assert_eq!(sanitize_outgoing_html(""), "");
    }

    #[test]
    fn keeps_safe_signature_style_properties_and_safe_display_values() {
        let html = r#"<a href="https://example.com" style="display: inline-block; border-radius: 4px; min-width: 24px; min-height: 24px; max-height: 48px; text-transform: uppercase">Go</a>"#;
        let out = sanitize_outgoing_html(html);
        for kept in [
            "display:inline-block",
            "border-radius:4px",
            "min-width:24px",
            "min-height:24px",
            "max-height:48px",
            "text-transform:uppercase",
        ] {
            assert!(
                out.replace(' ', "").contains(kept),
                "expected {kept} to survive, got {out}"
            );
        }
    }

    #[test]
    fn rejects_display_none_and_css_bad_string_or_comment_bypasses() {
        let cases = [
            r#"<p style="display: none; color: red">x</p>"#,
            "<p style=\"font-family: 'a\n; display: none; color: red\">x</p>",
            r#"<p style="/* comment */ display: none; color: /*/ red">x</p>"#,
            r#"<p style="background-image: url(https://tracker.example/p.png)">x</p>"#,
            r#"<p style="/* unclosed comment color: red">x</p>"#,
        ];
        for html in cases {
            let out = sanitize_outgoing_html(html);
            assert!(!out.contains("none"), "display:none survived in {html} -> {out}");
            assert!(!out.contains("tracker.example"), "url survived in {html} -> {out}");
            assert!(
                !out.contains(r#"style="""#),
                "empty style attribute left in {html} -> {out}"
            );
        }
    }

    #[test]
    fn strips_protocol_relative_and_relative_urls() {
        let out = sanitize_outgoing_html(
            r#"<img src="//tracker.example/p.png" alt="t"><a href="/relative/path">r</a><img src="https://example.com/ok.png" alt="ok">"#,
        );
        assert!(!out.contains("tracker.example"), "protocol-relative survived: {out}");
        assert!(!out.contains("/relative/path"), "relative href survived: {out}");
        assert!(out.contains("https://example.com/ok.png"), "https img lost: {out}");
    }

    #[test]
    fn diagnostics_report_stripped_tags_attributes_styles_and_unsafe_urls() {
        let html = r#"<!--> <style>.x { color: red }</style><script>alert(1)</script><p class="sig" onclick="x()" style="color: red; position: fixed; display: none">Hi</p><a href="javascript:alert(1)" rel="noopener noreferrer">bad</a><img src=https://example.com/ok.png width=24>"#;
        let report = sanitize_outgoing_html_with_diagnostics(html);
        assert!(report.stripped_tags.contains(&"style".to_string()), "{report:?}");
        assert!(report.stripped_tags.contains(&"script".to_string()), "{report:?}");
        assert!(report.stripped_attributes.contains(&"class".to_string()), "{report:?}");
        assert!(
            report.stripped_attributes.contains(&"onclick".to_string()),
            "{report:?}"
        );
        assert!(report.stripped_urls.contains(&"href".to_string()), "{report:?}");
        assert!(
            !report.stripped_attributes.contains(&"rel".to_string()),
            "rel on <a> must not be reported as stripped: {report:?}"
        );
        assert!(report.stripped_styles.contains(&"position".to_string()), "{report:?}");
        assert!(report.stripped_styles.contains(&"display".to_string()), "{report:?}");
        assert!(!report.stripped_styles.contains(&"color".to_string()), "{report:?}");
        assert!(report.html.contains("https://example.com/ok.png"), "{report:?}");
    }

    #[test]
    fn allows_tel_links_and_decodes_html_entities_in_url_diagnostics() {
        let html = r#"<p><a href="tel:+34600000000">Call</a> <a href="https&#58;//example.com/">Site</a> <img src="logo.png" alt="L"></p>"#;
        let report = sanitize_outgoing_html_with_diagnostics(html);
        assert!(report.html.contains("tel:+34600000000"), "{report:?}");
        assert!(report.html.contains("https://example.com/"), "{report:?}");
        assert!(!report.stripped_urls.contains(&"href".to_string()), "{report:?}");
        assert!(report.stripped_urls.contains(&"src".to_string()), "{report:?}");
    }
}
