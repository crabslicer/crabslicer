// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Config.cpp

//! Text in profiles: numbers as C++ reads them, and lists of quoted text.

/// How many bytes at the start of a text are a number, of digits with a fraction and an exponent.
fn number_length(text: &str, is_whole: bool) -> usize {
    let bytes = text.as_bytes();
    let digits = |from: usize| bytes[from..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    let sign = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let whole = digits(sign);
    let mut end = sign + whole;

    if is_whole {
        return if whole > 0 { end } else { 0 };
    }

    let mut count = whole;

    if bytes.get(end) == Some(&b'.') {
        let fraction = digits(end + 1);
        count += fraction;
        end += 1 + fraction;
    }

    if count == 0 {
        return 0;
    }

    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits((end + 1 + sign).min(bytes.len()));

        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }

    end
}

/// The number that a text starts with, whatever follows it, and what does.
pub fn leading_number(text: &str) -> Option<(f64, &str)> {
    let text = text.trim_start();
    let (number, rest) = text.split_at(number_length(text, false));

    number.parse().ok().filter(|value: &f64| value.is_finite()).map(|value| (value, rest))
}

pub fn leading_integer(text: &str) -> Option<i32> {
    let text = text.trim_start();

    text[..number_length(text, true)].parse().ok()
}

pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());

    for letter in text.chars() {
        match letter {
            '\r' => escaped.push_str("\\r"),
            '\n' => escaped.push_str("\\n"),
            '\\' | '"' => escaped.extend(['\\', letter]),
            _ => escaped.push(letter),
        }
    }

    escaped
}

fn unescaped(letter: char) -> char {
    match letter {
        'r' => '\r',
        'n' => '\n',
        _ => letter,
    }
}

/// `None` when it ends in the middle of an escape.
pub fn unescape(text: &str) -> Option<String> {
    let mut letters = text.chars();
    let mut plain = String::with_capacity(text.len());

    while let Some(letter) = letters.next() {
        plain.push(if letter == '\\' { unescaped(letters.next()?) } else { letter });
    }

    Some(plain)
}

/// Texts between semicolons, in quotes where they need them.
pub fn escape_list<'a>(texts: impl ExactSizeIterator<Item = &'a str>) -> String {
    let is_single = texts.len() == 1;

    let quoted = texts.map(|text| {
        if text.contains([' ', '\t', ';', '\\', '"', '\r', '\n']) || is_single && text.is_empty() {
            format!("\"{}\"", escape(text))
        } else {
            text.to_owned()
        }
    });

    quoted.collect::<Vec<_>>().join(";")
}

/// `None` when quotes or semicolons are missing.
pub fn unescape_list(text: &str) -> Option<Vec<String>> {
    let is_space = |letter: char| letter == ' ' || letter == '\t';
    let mut texts = Vec::new();

    if text.is_empty() {
        return Some(texts);
    }

    let mut rest = text;

    loop {
        rest = rest.trim_start_matches(is_space);

        // Spaces after the last semicolon are nothing.
        if rest.is_empty() {
            return Some(texts);
        }

        if let Some(quoted) = rest.strip_prefix('"') {
            let mut word = String::new();
            let mut letters = quoted.chars();

            loop {
                match letters.next()? {
                    '"' => break,
                    '\\' => word.push(unescaped(letters.next()?)),
                    letter => word.push(letter),
                }
            }

            texts.push(word);
            rest = letters.as_str();
        } else {
            let end = rest.find(';').unwrap_or(rest.len());
            texts.push(rest[..end].to_owned());
            rest = &rest[end..];
        }

        rest = rest.trim_start_matches(is_space);

        if rest.is_empty() {
            return Some(texts);
        }

        rest = rest.strip_prefix(';')?;

        if rest.is_empty() {
            texts.push(String::new());

            return Some(texts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_end_where_they_stop_being_one() {
        assert_eq!(leading_number(" 12.5%"), Some((12.5, "%")));
        assert_eq!(leading_number("-.5e2x"), Some((-50.0, "x")));
        assert_eq!(leading_number("3e"), Some((3.0, "e")));
        assert_eq!(leading_number("."), None);
        assert_eq!(leading_integer("7.9"), Some(7));
        assert_eq!(leading_integer("x"), None);
    }

    #[test]
    fn lists_of_text_come_back_as_they_were() {
        for texts in [vec!["PLA"], vec![""], vec!["a b", "", "say \"hi\";\n"], vec!["a", ""]] {
            let list = escape_list(texts.iter().copied());

            assert_eq!(unescape_list(&list).unwrap(), texts, "{list}");
        }

        assert_eq!(unescape_list("\"open"), None);
        assert_eq!(unescape_list("\"a\" b"), None);
    }
}
