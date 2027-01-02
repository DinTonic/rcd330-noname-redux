//! Texts in the letters the cluster's fonts have; anything else would be a box.

/// Serbian letters the fonts lack: such a text goes out in Latin.
const SERBIAN: &str = "ЂЈЉЊЋЏђјљњћџ";
const CYRILLIC: &str = "АБВГДЂЕЖЗИЈКЛЉМНЊОПРСТЋУФХЦЧЏШ";
const LATIN: [&str; 30] = [
    "A", "B", "V", "G", "D", "Đ", "E", "Ž", "Z", "I", "J", "K", "L", "Lj", "M", "N", "Nj", "O", "P", "R", "S", "T", "Ć", "U", "F", "H", "C", "Č", "Dž", "Š",
];
/// Of the small font, for the label.
const SMALL: [(&str, &str); 15] = [
    ("ćĉċ", "c"), ("ĆĈĊ", "C"), ("đ", "d"), ("ąă", "a"), ("ĄĂ", "A"), ("ę", "e"), ("Ę", "E"), ("ł", "l"), ("Ł", "L"), ("ńŋ", "n"),
    ("śş", "s"), ("ŚŞ", "S"), ("źż", "z"), ("ŹŻ", "Z"), ("‘’", "'"),
];

fn latin(c: char) -> Option<String> {
    let up = c.to_uppercase().next()?;
    let l = LATIN[CYRILLIC.chars().position(|x| x == up)?];
    Some(if c == up { l.into() } else { l.to_lowercase() })
}

fn has(c: char) -> bool {
    match c {
        '\u{10000}'.. | '\u{E000}'..='\u{F8FF}' | '\u{AD}' => false,
        '!'..='~' | '\u{A1}'..='\u{FF}' | '\u{3000}'..='\u{30FF}' | '\u{FF01}'..='\u{FF5E}' => true,
        _ => c.is_alphanumeric() || "–—‘’‚“”„†•…‰‹›€℃℉™".contains(c),
    }
}

/// Without emoji and other signs, with single spaces.
pub fn plain(s: &str) -> String {
    let serbian = s.chars().any(|c| SERBIAN.contains(c));
    let mut out = String::new();
    for c in s.chars() {
        match c {
            'Ș' => out.push('Ş'),
            'ș' => out.push('ş'),
            'Ț' => out.push('Ţ'),
            'ț' => out.push('ţ'),
            '\u{2010}' | '\u{2011}' => out.push('-'),
            c if c.is_whitespace() || c.is_control() => out.push(' '),
            c => match latin(c).filter(|_| serbian) {
                Some(l) => out.push_str(&l),
                None if has(c) => out.push(c),
                None => {}
            },
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn label(s: &str) -> String {
    plain(s).chars().map(|c| SMALL.iter().find(|x| x.0.contains(c)).map_or(c.to_string(), |x| x.1.into())).collect()
}

/// Whole words, and the ending of German street names.
const SHORT: [(&str, &str); 9] = [
    ("ulica", "ul."), ("bulevar", "bul."), ("avenija", "av."), ("street", "St"), ("road", "Rd"), ("avenue", "Ave"), ("boulevard", "Blvd"), ("straße", "str."), ("strasse", "str."),
];

fn word(w: &str) -> String {
    let low = w.to_lowercase();
    for (long, short) in SHORT {
        if low == long {
            let mut c = short.chars();
            let first = c.next().unwrap_or_default();
            return if w.starts_with(char::is_uppercase) { first.to_uppercase().chain(c).collect() } else { short.into() };
        }
        if long.starts_with("stra") && low.len() == w.len() && low.ends_with(long) {
            return format!("{}{short}", &w[..w.len() - long.len()]);
        }
    }
    w.into()
}

/// A street for `room` letters: the first of several names, usual words shortened. The cluster cuts the rest.
pub fn street(s: &str, room: usize) -> String {
    let s = plain(s);
    if s.chars().count() <= room {
        return s;
    }
    let first = s.split(" / ").next().unwrap_or(&s).split(';').next().unwrap_or(&s);
    first.split(' ').map(word).collect::<Vec<_>>().join(" ").chars().take(35).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters() {
        for (a, b) in [("Šuma i žito Đć", "Šuma i žito Đć"), ("Love ❤️ you 🎵", "Love you"), ("🎵", ""), ("București Ț", "Bucureşti Ţ"), ("Његошева", "Njegoševa"),
            ("Москва", "Москва"), ("a\u{A0}b\tc", "a b c"), ("It’s “x” – y…", "It’s “x” – y…"), ("x\u{F8FF}", "x")] {
            assert_eq!(plain(a), b);
        }
        assert_eq!((label("Mjuzić đak"), label("Łódź’s")), ("Mjuzic dak".into(), "Lódz's".into()));
    }

    #[test]
    fn streets() {
        for (a, b) in [("Ulica kralja Tvrtka", "Ul. kralja Tvrtka"), ("Main Street", "Main Street"), ("Hauptbahnhofstraße", "Hauptbahnhofstr."),
            ("Bulevar Meše Selimovića", "Bul. Meše Selimovića"), ("Long Long Road / A1 / E73", "Long Long Rd")] {
            assert_eq!(street(a, 17), b);
        }
        assert_eq!(street("Main Street", 9), "Main St");
        assert_eq!(street(&"x".repeat(60), 17).len(), 35);
    }
}
