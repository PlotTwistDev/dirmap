//! The models Filescape offers to download: a short list it has tried, each pinned to its
//! publisher's repository (or, for an Experimental build the publisher doesn't make, the
//! repository of the person who made the file, named in `made_by`) at a fixed revision with the file's size and SHA-256, so what arrives
//! is exactly what was tried. Each has a profile that says what it's for, not how good it is:
//! Filescape never ranks models by size or bits.
//!
//! Updated with app releases. Ask AI's "Get a model" screen, Will it run? and the Inspector's
//! "ready-made build" suggestions all read it.

use crate::getmodel::Starter;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    /// Smallest memory use: quick answers on modest computers.
    Lightweight,
    /// The default: a sensible size for most computers.
    Balanced,
    /// Larger: knows more and follows longer instructions, needs more memory.
    Larger,
    /// Unusual formats Filescape has tried but doesn't yet recommend.
    Experimental,
}

impl Profile {
    pub fn label(self) -> &'static str {
        match self {
            Profile::Lightweight => "Lightweight",
            Profile::Balanced => "Balanced",
            Profile::Larger => "Larger",
            Profile::Experimental => "Experimental",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Profile::Lightweight => "Uses the least memory. Quick, short answers on modest computers.",
            Profile::Balanced => "A sensible size for most computers.",
            Profile::Larger => "Knows more and handles longer requests, but needs much more memory and is slower.",
            Profile::Experimental => "An unusual format Filescape has tried but doesn't recommend yet. It may be slow or answer poorly.",
        }
    }
}

pub struct Entry {
    pub profile: Profile,
    /// The model family, as `modelkind::family_key` would give for it, so a model on disk can
    /// be matched with a ready-made build of the same model.
    pub family: &'static str,
    /// Precision, as the library shows it ("Q8_0", "Q4_K_M").
    pub quant: &'static str,
    /// Who made the file, when it isn't the model's publisher. Only Experimental entries have one.
    pub made_by: Option<&'static str>,
    pub file: Starter,
}

/// Qwen 3 1.7B: the starter since Ask AI began.
pub const BALANCED: Entry = Entry { profile: Profile::Balanced, family: "qwen3 1.7b", quant: "Q8_0", made_by: None, file: crate::getmodel::STARTER };

const QWEN_ABOUT: &str = "General-purpose, answers in many languages and can think before it answers.";

/// Sizes and checksums are Hugging Face's LFS records of each file at the pinned commit
/// (looked up 30 Nov 2026). Memory is for 4K tokens of context: weights, cache and working space.
pub static CATALOGUE: &[Entry] = &[
    Entry {
        profile: Profile::Lightweight,
        family: "qwen3 0.6b",
        quant: "Q8_0",
        made_by: None,
        file: Starter {
            name: "Qwen3 0.6B",
            publisher: "Qwen (Alibaba Cloud)",
            file: "Qwen3-0.6B-Q8_0.gguf",
            url: "https://huggingface.co/Qwen/Qwen3-0.6B-GGUF/resolve/23749fefcc72300e3a2ad315e1317431b06b590a/Qwen3-0.6B-Q8_0.gguf",
            page: "https://huggingface.co/Qwen/Qwen3-0.6B-GGUF",
            size: 639_446_688,
            sha256: "9465e63a22add5354d9bb4b99e90117043c7124007664907259bd16d043bb031",
            licence: "Apache 2.0",
            licence_url: "https://huggingface.co/Qwen/Qwen3-0.6B-GGUF/blob/main/LICENSE",
            memory: 1_300_000_000,
            about: "The smallest Qwen 3. Quick on any computer and fine for short questions about files, \
                    but it knows little and makes more mistakes than larger models.",
        },
    },
    BALANCED,
    Entry {
        profile: Profile::Balanced,
        family: "qwen3 4b",
        quant: "Q4_K_M",
        made_by: None,
        file: Starter {
            name: "Qwen3 4B",
            publisher: "Qwen (Alibaba Cloud)",
            file: "Qwen3-4B-Q4_K_M.gguf",
            url: "https://huggingface.co/Qwen/Qwen3-4B-GGUF/resolve/bc640142c66e1fdd12af0bd68f40445458f3869b/Qwen3-4B-Q4_K_M.gguf",
            page: "https://huggingface.co/Qwen/Qwen3-4B-GGUF",
            size: 2_497_280_256,
            sha256: "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
            licence: "Apache 2.0",
            licence_url: "https://huggingface.co/Qwen/Qwen3-4B-GGUF/blob/main/LICENSE",
            memory: 3_400_000_000,
            about: QWEN_ABOUT,
        },
    },
    // Qwen publishes no 2-bit GGUF. Measured 30 Nov 2026 on an M4 Mac with 16 GB: 15 of 16 file
    // tasks, as the 4-bit build; 37% faster on Metal, 31% slower on the processor alone.
    Entry {
        profile: Profile::Experimental,
        family: "qwen3 8b",
        quant: "IQ2_M",
        made_by: Some("bartowski"),
        file: Starter {
            name: "Qwen3 8B",
            publisher: "Qwen (Alibaba Cloud)",
            file: "Qwen_Qwen3-8B-IQ2_M.gguf",
            url: "https://huggingface.co/bartowski/Qwen_Qwen3-8B-GGUF/resolve/0b69f75b7472688e6808490aa2b85efdb81b5ce7/Qwen_Qwen3-8B-IQ2_M.gguf",
            page: "https://huggingface.co/bartowski/Qwen_Qwen3-8B-GGUF",
            size: 3_051_914_784,
            sha256: "38833d850e00f75bac26c0c848f2fde9100a5a21c18aae89cfd8611efca6194b",
            licence: "Apache 2.0",
            licence_url: "https://huggingface.co/Qwen/Qwen3-8B/blob/main/LICENSE",
            memory: 4_000_000_000,
            about: "Qwen3 8B squeezed to about 2 bits per weight, so it needs about 4 GB instead of 6. \
                    It did as well as the 4-bit build on Filescape's file tasks, but that was a short test, \
                    so try it on your own questions in the Lab. It's slower on computers without a graphics chip.",
        },
    },
    Entry {
        profile: Profile::Larger,
        family: "qwen3 8b",
        quant: "Q4_K_M",
        made_by: None,
        file: Starter {
            name: "Qwen3 8B",
            publisher: "Qwen (Alibaba Cloud)",
            file: "Qwen3-8B-Q4_K_M.gguf",
            url: "https://huggingface.co/Qwen/Qwen3-8B-GGUF/resolve/7c41481f57cb95916b40956ab2f0b139b296d974/Qwen3-8B-Q4_K_M.gguf",
            page: "https://huggingface.co/Qwen/Qwen3-8B-GGUF",
            size: 5_027_783_488,
            sha256: "d98cdcbd03e17ce47681435b5150e34c1417f50b5c0019dd560e4882c5745785",
            licence: "Apache 2.0",
            licence_url: "https://huggingface.co/Qwen/Qwen3-8B-GGUF/blob/main/LICENSE",
            memory: 6_000_000_000,
            about: QWEN_ABOUT,
        },
    },
];

/// The entries in the order they're offered: smallest first.
pub fn entries() -> impl Iterator<Item = &'static Entry> {
    CATALOGUE.iter()
}

/// The entry to suggest when nothing is chosen: the largest Balanced one that fits in `usable`
/// bytes, else the smallest. Larger ones are a big download, so they're only ever picked by hand.
pub fn suggested(usable: Option<u64>) -> &'static Entry {
    let smallest = || CATALOGUE.iter().filter(|e| e.profile != Profile::Experimental).min_by_key(|e| e.file.memory);
    usable
        .and_then(|u| CATALOGUE.iter().filter(|e| e.profile == Profile::Balanced && e.file.memory <= u).max_by_key(|e| e.file.memory))
        .or_else(smallest)
        .unwrap_or(&CATALOGUE[0])
}

/// Ready-made builds that would run here in place of a model that can't: the ones that fit in
/// `usable` bytes, the same model first when the catalogue has it.
pub fn instead(family: &str, usable: u64) -> Vec<&'static Entry> {
    let mut v: Vec<&Entry> = CATALOGUE.iter().filter(|e| e.profile != Profile::Experimental && e.file.memory <= usable).collect();
    v.sort_by_key(|e| (e.family != family, std::cmp::Reverse(e.file.memory)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_is_pinned() {
        for e in CATALOGUE {
            let s = &e.file;
            assert!(s.url.starts_with("https://huggingface.co/"), "{}", s.name);
            let rev = s.url.split("/resolve/").nth(1).and_then(|r| r.split('/').next()).unwrap_or("");
            assert_eq!(rev.len(), 40, "{} is pinned to a commit", s.name);
            assert!(s.url.ends_with(s.file), "{}", s.name);
            assert_eq!(s.sha256.len(), 64, "{}", s.name);
            assert!(s.sha256.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{}", s.name);
            assert!(s.memory > s.size, "{} needs more memory than its file", s.name);
            // Only the publisher's own files, except Experimental builds that say who made them.
            assert_eq!(e.made_by.is_some(), e.profile == Profile::Experimental, "{}", s.name);
        }
        // Smallest first, and one file per name.
        assert!(CATALOGUE.windows(2).all(|w| w[0].file.memory <= w[1].file.memory));
        let mut names: Vec<_> = CATALOGUE.iter().map(|e| e.file.file).collect();
        names.dedup();
        assert_eq!(names.len(), CATALOGUE.len());
    }

    #[test]
    fn suggests_what_fits() {
        let small = CATALOGUE.iter().filter(|e| e.profile != Profile::Experimental).min_by_key(|e| e.file.memory).unwrap();
        assert_eq!(suggested(Some(1)).file.file, small.file.file);
        assert_eq!(suggested(None).file.file, small.file.file);
        assert_eq!(suggested(Some(u64::MAX)).profile, Profile::Balanced);
        assert!(std::ptr::eq(suggested(Some(u64::MAX)), &CATALOGUE[CATALOGUE.iter().position(|e| std::ptr::eq(e, suggested(Some(u64::MAX)))).unwrap()]));
        assert!(instead("nothing", 1).is_empty());
    }
}
