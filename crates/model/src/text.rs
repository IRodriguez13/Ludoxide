//! Reading the HTML and addresses Steam's pages are made of. One place, so
//! a name with an accent or an "&" comes out the same on every page.

/// The text between `start` and the next `end`.
pub fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &s[s.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

/// The first `name="value"` in `html`, decoded. Whole names only: `src`
/// doesn't match `data-src`.
pub fn attr(html: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    html.match_indices(&needle)
        .find(|(i, _)| *i == 0 || html[..*i].ends_with(char::is_whitespace))
        .and_then(|(i, _)| between(&html[i..], &needle, "\""))
        .map(decode_entities)
}

/// `&amp;`, `&#39;`, `&#x2019;`… as the characters they stand for. Read once,
/// left to right: `&amp;lt;` is the text `&lt;`, not `<`.
pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // The longest one is `&#x10FFFF;`.
        let end = rest.bytes().take(10).position(|b| b == b';');
        match end.and_then(|e| entity(&rest[1..e]).map(|c| (c, e))) {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let code = match n.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => n.parse(),
        };
        return char::from_u32(code.ok()?);
    }
    Some(match name {
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        "lt" => '<',
        "gt" => '>',
        "nbsp" => ' ',
        "reg" => '®',
        "trade" => '™',
        "copy" => '©',
        _ => return None,
    })
}

/// `html` without its tags, `gap` in place of each. Not decoded.
pub fn without_tags(html: &str, gap: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push_str(gap);
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// The text of `html` on one line, decoded, with `gap` in place of each tag:
/// a space keeps apart what the page puts in boxes of its own.
pub fn one_line(html: &str, gap: &str) -> String {
    decode_entities(&without_tags(html, gap)).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `s` as part of an address.
pub fn percent_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The opposite. A "%" that isn't followed by two digits stays as it is.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let digit = |at: usize| b.get(at).and_then(|d| (*d as char).to_digit(16));
        match (b[i], digit(i + 1), digit(i + 2)) {
            (b'%', Some(hi), Some(lo)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_are_read_once() {
        assert_eq!(decode_entities("Tom&#39;s &amp; Jerry&#8217;s &#x2019; &lt;3 &trade;"), "Tom's & Jerry\u{2019}s \u{2019} <3 ™");
        assert_eq!(decode_entities("&amp;lt;b&amp;gt; &amp;#39;"), "&lt;b&gt; &#39;");
        assert_eq!(decode_entities("R&D &; &#; &#xZZ; &unknown; ñ&é; &"), "R&D &; &#; &#xZZ; &unknown; ñ&é; &");
    }

    #[test]
    fn finds_attributes_by_their_whole_name() {
        let tag = r#"img data-src="no" src="a?b=1&amp;c=2" alt="""#;
        assert_eq!(attr(tag, "src").as_deref(), Some("a?b=1&c=2"));
        assert_eq!(attr(tag, "alt").as_deref(), Some(""));
        assert_eq!(attr(tag, "href"), None);
    }

    #[test]
    fn tags_leave_the_gap_asked_for() {
        assert_eq!(one_line("<b>a</b>   b\n<br>c", " "), "a b c");
        assert_eq!(one_line("Half<i>-</i>Life  2", ""), "Half-Life 2");
    }

    #[test]
    fn addresses_there_and_back() {
        let s = "50% off / ñ&=?";
        assert_eq!(percent_decode(&percent_encode(s)), s);
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz%é%41"), "%zz%éA");
    }
}
