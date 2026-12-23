//! The order in which Explorer lists names: 第2章 before 第10章, and Chinese by
//! pinyin on a Chinese Windows.

#[cfg(target_os = "windows")]
mod imp {
    use std::cmp::Ordering;
    use windows::{core::PCWSTR, Win32::UI::Shell::StrCmpLogicalW};

    pub struct Name(Vec<u16>);

    impl Name {
        pub fn new(name: &str) -> Self {
            Self(name.encode_utf16().chain([0]).collect())
        }
    }

    impl Ord for Name {
        fn cmp(&self, other: &Self) -> Ordering {
            // SAFETY: `new` ends both with a zero.
            unsafe { StrCmpLogicalW(PCWSTR(self.0.as_ptr()), PCWSTR(other.0.as_ptr())) }.cmp(&0)
        }
    }

    impl PartialOrd for Name {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    impl PartialEq for Name {
        fn eq(&self, other: &Self) -> bool {
            self.cmp(other).is_eq()
        }
    }

    impl Eq for Name {}
}

#[cfg(not(target_os = "windows"))]
mod imp {
    /// In lowercase, with the length of each number before its digits: that
    /// puts 2 before 10. No pinyin.
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    pub struct Name(String);

    impl Name {
        pub fn new(name: &str) -> Self {
            let name = name.to_lowercase();
            let mut key = String::new();
            let mut rest = name.as_str();
            while let Some(at) = rest.find(|c: char| c.is_ascii_digit()) {
                let (text, number) = rest.split_at(at);
                let end = number.find(|c: char| !c.is_ascii_digit());
                let (digits, after) = number.split_at(end.unwrap_or(number.len()));
                let digits = digits.trim_start_matches('0');
                key.extend([text, "0"]);
                key.push(char::from(digits.len().min(255) as u8));
                key.push_str(digits);
                rest = after;
            }
            Self(key + rest)
        }
    }
}

/// A name, compared as Explorer does.
pub use imp::Name;

#[cfg(test)]
mod tests {
    use super::Name;

    #[test]
    fn numbers_count_and_capitals_do_not() {
        let sorted = |names: &[&str]| {
            let keys: Vec<_> = names.iter().map(|name| Name::new(name)).collect();
            assert!(keys.windows(2).all(|two| two[0] < two[1]), "{names:?}");
        };
        sorted(&["第1章.txt", "第2章.txt", "第10章.txt", "第100章.txt"]);
        sorted(&["file2.txt", "file009.txt", "File10.txt", "FILE11.txt"]);
        sorted(&["1.2", "1.10", "2", "a", "B", "c"]);
        assert!(Name::new("Readme") == Name::new("README"));
    }
}
