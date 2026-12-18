//! A small password strength estimate: rejects what guessing tools try first and grades the
//! rest by length and variety.

/// How hard a password is to guess.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    /// A common password, a repeated pattern or a keyboard or counting sequence.
    TooEasy,
    Fair,
    Good,
    Strong,
}

// Bases that lists of leaked passwords start with; a few appended characters do not help.
const COMMON_BASES: &[&str] = &[
    "password",
    "passwort",
    "passord",
    "passwd",
    "passw0rd",
    "p@ssw0rd",
    "p@ssword",
    "pass",
    "qwerty",
    "qwertz",
    "azerty",
    "letmein",
    "welcome",
    "iloveyou",
    "admin",
    "administrator",
    "login",
    "secret",
    "changeme",
    "trustno1",
    "monkey",
    "dragon",
    "master",
    "shadow",
    "sunshine",
    "princess",
    "football",
    "baseball",
    "soccer",
    "superman",
    "batman",
    "starwars",
    "whatever",
    "computer",
    "internet",
    "freedom",
    "hello",
    "charlie",
    "michael",
    "jennifer",
    "michelle",
    "jordan",
    "mustang",
    "harley",
    "killer",
    "matrix",
    "pokemon",
    "minecraft",
    "fuckyou",
    "loveyou",
    "lovely",
    "summer",
    "winter",
    "autumn",
    "spring",
    "flower",
    "motdepasse",
    "contrasena",
    "contraseña",
    "senha",
    "wachtwoord",
    "haslo",
    "hasło",
    "lösenord",
    "losenord",
    "jelszo",
    "jelszó",
    "parola",
    "geheim",
    "hallo",
    "soleil",
    "enzim",
    "enzimos",
    "linux",
    "ubuntu",
    "archlinux",
    "root",
    "user",
    "guest",
    "test",
];

// Rows and runs that a pattern-aware guesser walks.
const SEQUENCES: &[&str] = &[
    "abcdefghijklmnopqrstuvwxyz",
    "01234567890",
    "qwertyuiopasdfghjklzxcvbnm",
    "qwertzuiopasdfghjklyxcvbnm",
    "azertyuiopqsdfghjklmwxcvbn",
    "1qaz2wsx3edc4rfv5tgb6yhn7ujm8ik9ol0p",
    "zaq1xsw2cde3vfr4bgt5nhy6mju7",
    "q1w2e3r4t5y6u7i8o9p0",
    "1q2w3e4r5t6y7u8i9o0p",
    "qweasdzxc",
    "asdfjkl",
];

fn is_sequence(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 2 {
        return true;
    }
    let step = |a: char, b: char| b as i64 - a as i64;
    let first = step(chars[0], chars[1]);
    if first.abs() <= 1 && chars.windows(2).all(|pair| step(pair[0], pair[1]) == first) {
        return true;
    }
    let reversed: String = text.chars().rev().collect();
    SEQUENCES.iter().any(|row| {
        let doubled = format!("{row}{row}");
        doubled.contains(text) || doubled.contains(reversed.as_str())
    })
}

// A password made of one short unit repeated, like "abcabcabc" or "aaaaaaaa".
fn is_repetition(chars: &[char]) -> bool {
    (1..=chars.len() / 2).any(|unit| {
        chars.len().is_multiple_of(unit) && chars.chunks(unit).all(|chunk| chunk == &chars[..unit])
    })
}

fn is_too_easy(password: &str) -> bool {
    let lower = password.to_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let distinct = {
        let mut seen = chars.clone();
        seen.sort_unstable();
        seen.dedup();
        seen.len()
    };
    if distinct <= 2 || is_repetition(&chars) || is_sequence(&lower) {
        return true;
    }
    // Strip the digits and symbols people add around a word, then compare the word.
    let core = lower.trim_matches(|c: char| !c.is_alphabetic());
    let core_length = core.chars().count();
    let added = chars.len() - core_length;
    if core.is_empty() {
        // Only digits and symbols: a date, a year or a run of numbers.
        return chars.len() < 12;
    }
    let base = |word: &str| {
        let word_length = word.chars().count();
        core == word
            || (core.starts_with(word) && core_length - word_length <= 2)
            || (core.ends_with(word) && core_length - word_length <= 2)
    };
    added <= 6 && (COMMON_BASES.iter().any(|word| base(word)) || is_sequence(core))
}

/// Estimates how hard `password` is to guess.
#[must_use]
pub fn strength(password: &str) -> Strength {
    if is_too_easy(password) {
        return Strength::TooEasy;
    }
    let length = password.chars().count();
    let classes = [
        password.chars().any(char::is_lowercase),
        password.chars().any(char::is_uppercase),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_alphanumeric()),
    ]
    .into_iter()
    .filter(|&class| class)
    .count();
    match (length, classes) {
        (16.., _) | (12.., 3..) => Strength::Strong,
        (12.., _) | (10.., 3..) => Strength::Good,
        _ => Strength::Fair,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_guessers_try_first_is_too_easy() {
        for password in [
            "password",
            "Password1",
            "password123!",
            "P@ssw0rd2024",
            "12345678",
            "87654321",
            "abcdefgh",
            "qwertyuiop",
            "asdfghjkl",
            "1q2w3e4r5t",
            "aaaaaaaa",
            "abababab",
            "abcabcabc",
            "iloveyou2",
            "letmein!!",
            "19840312",
            "Passwort1",
            "motdepasse",
        ] {
            assert_eq!(strength(password), Strength::TooEasy, "{password}");
        }
    }

    #[test]
    fn longer_and_varied_passwords_grade_higher() {
        assert_eq!(strength("mauve-otter"), Strength::Fair);
        assert_eq!(strength("tram7Lantern"), Strength::Strong);
        assert_eq!(strength("Kettle4Pine"), Strength::Good);
        assert_eq!(strength("correct horse battery"), Strength::Strong);
        assert_eq!(strength("test-only-initial-password"), Strength::Strong);
        // Long strings of digits are not a date or a year.
        assert_eq!(strength("8302941175630"), Strength::Good);
    }
}
