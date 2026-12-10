//! Finds things worth acting on in a notification's text: one-time codes and
//! links. Pure functions, so the rules are easy to test against real-world
//! false positives (parcel numbers, postal codes, dates, phone numbers).

/// Words that mark a message as carrying a code (lowercase; prefixes are enough).
const CODE_WORDS: &[&str] = &[
    "kod", "code", "hasło", "haslo", "pin", "otp", "2fa", "weryfik", "verif", "jednorazow", "passcode", "token",
];

/// A one-time code: 4–8 digits standing alone, or 3+3 digits split by one space
/// or dash ("123 456", "123-456"). Only when the text mentions a code; the first
/// candidate after that word wins, else the last one before it
/// ("G-123456 is your code").
pub fn find_code(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let low: Vec<char> = chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let keyword = CODE_WORDS
        .iter()
        .filter_map(|w| find_chars(&low, w))
        .min()?;

    let cands = candidates(&chars);
    cands
        .iter()
        .find(|(start, _)| *start >= keyword)
        .or_else(|| cands.iter().rev().find(|(start, _)| *start < keyword))
        .map(|(_, code)| code.clone())
}

fn find_chars(hay: &[char], needle: &str) -> Option<usize> {
    let n: Vec<char> = needle.chars().collect();
    (0..hay.len().saturating_sub(n.len() - 1)).find(|&i| hay[i..].starts_with(&n))
}

/// (start index, digits) of every standalone code-shaped number, in order.
fn candidates(c: &[char]) -> Vec<(usize, String)> {
    let digit = |i: usize| c.get(i).is_some_and(|ch| ch.is_ascii_digit());
    // A separator that glues digit groups into a date, time, phone or postal number.
    let glue = |i: usize| c.get(i).is_some_and(|ch| matches!(ch, '-' | '.' | ',' | ':' | '/' | ' '));
    let run_end = |s: usize| (s..).find(|&i| !digit(i)).unwrap_or(c.len());

    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !digit(i) {
            i += 1;
            continue;
        }
        let s = i;
        let e = run_end(s);
        i = e;
        // Part of a longer number on the left: "+48 600", "12.05", "00-950".
        let left_glued = s >= 2 && glue(s - 1) && digit(s - 2);
        if left_glued || (s >= 1 && c[s - 1] == '+') {
            continue;
        }
        // "123 456" / "123-456": exactly two groups of three.
        if e - s == 3 && matches!(c.get(e), Some(' ') | Some('-')) && digit(e + 1) {
            let e2 = run_end(e + 1);
            let right_glued = glue(e2) && digit(e2 + 1);
            if e2 - (e + 1) == 3 && !right_glued {
                let code: String = c[s..e].iter().chain(&c[e + 1..e2]).collect();
                out.push((s, code));
                i = e2;
            }
            continue;
        }
        let right_glued = glue(e) && digit(e + 1);
        if (4..=8).contains(&(e - s)) && !right_glued {
            out.push((s, c[s..e].iter().collect()));
        }
    }
    out
}

/// http(s):// and www. links, at most `max`, trailing punctuation trimmed.
/// Only web links: nothing else is ever opened on the PC.
pub fn find_links(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let lower = text.to_ascii_lowercase(); // ASCII-only lowering keeps byte offsets
    let mut i = 0;
    while i < text.len() && out.len() < max {
        let rest = &lower[i..];
        let start = ["https://", "http://", "www."].iter().find(|p| rest.starts_with(*p));
        let Some(prefix) = start else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let end = text[i..]
            .find(|ch: char| ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'' | '`'))
            .map_or(text.len(), |n| i + n);
        let raw = text[i..end].trim_end_matches(|ch: char| matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}'));
        let url = if *prefix == "www." { format!("https://{raw}") } else { raw.to_string() };
        if link_host(&url).contains('.') && !out.contains(&url) {
            out.push(url);
        }
        i = end.max(i + 1);
    }
    out
}

/// "https://www.Example.com:8080/a?b" -> "example.com".
pub fn link_host(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).unwrap_or(&lower);
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_found() {
        assert_eq!(find_code("Twój kod: 123456"), Some("123456".into()));
        assert_eq!(find_code("Your verification code is 4821. Don't share it."), Some("4821".into()));
        assert_eq!(find_code("G-123456 is your Google verification code."), Some("123456".into()));
        assert_eq!(find_code("Kod BLIK 123 456 ważny 2 min"), Some("123456".into()));
        assert_eq!(find_code("Kod: 987-654"), Some("987654".into()));
        assert_eq!(find_code("Zadzwoń +48 600 700 800, kod 9911"), Some("9911".into()));
        assert_eq!(find_code("PIN 00012345"), Some("00012345".into()));
    }

    #[test]
    fn no_false_codes() {
        // A parcel number and a postal code, no code word.
        assert_eq!(find_code("Paczka 000011112222333344445 ze sklepu, adres 00-950 Warszawa"), None);
        // A code word, but only a date, a time, a too long number and a postal code.
        assert_eq!(find_code("Spotkanie 12.05.2026 o 10:30, kod sali 4B"), None);
        assert_eq!(find_code("Code 1234567890"), None);
        assert_eq!(find_code("kod pocztowy 00-950"), None);
        assert_eq!(find_code("Nowa wiadomość od Kuby: gramy dziś o 2030?"), None);
    }

    #[test]
    fn links_found() {
        assert_eq!(find_links("zobacz https://example.com/a?b=1.", 2), vec!["https://example.com/a?b=1"]);
        assert_eq!(find_links("(link: www.inpost.pl)", 2), vec!["https://www.inpost.pl"]);
        assert_eq!(find_links("a https://x.pl b http://y.com c https://z.org", 2), vec!["https://x.pl", "http://y.com"]);
        assert_eq!(find_links("HTTPS://Example.COM/Path", 2), vec!["HTTPS://Example.COM/Path"]);
        assert_eq!(find_links("żółć https://ąę.pl/ł ok", 2), vec!["https://ąę.pl/ł"]);
    }

    #[test]
    fn no_false_links() {
        assert!(find_links("http://localhost and ftp://a.b and mailto:x@y.z", 2).is_empty());
        assert!(find_links("Paczkomat ABC01M już na nią czeka.", 2).is_empty());
    }

    #[test]
    fn hosts() {
        assert_eq!(link_host("https://www.Example.com:8080/a?b"), "example.com");
        assert_eq!(link_host("http://sub.site.pl#x"), "sub.site.pl");
    }
}
