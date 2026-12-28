use std::collections::HashMap;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Matcher, Utf32Str};
use unicode_segmentation::UnicodeSegmentation;

struct SearchWord {
    atom: Atom,
    qualified_path: bool,
}

/// Filename hits outrank directory-only hits; larger scores are better.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct MatchScore {
    filename_words: u32,
    filename_score: u32,
    score: u32,
}

/// Literal, case-insensitive fuzzy words, each within a name or folder component.
/// Explicit slash-containing words can match across a path boundary.
#[derive(Default)]
pub struct SampleSearch {
    query: String,
    words: Vec<SearchWord>,
    matcher: Matcher,
    buffer: Vec<char>,
    scores: HashMap<PathBuf, Option<MatchScore>>,
}

impl SampleSearch {
    /// Compile once per changed query and reuse the matcher's scratch storage.
    /// Whitespace-only edits do not invalidate an otherwise identical filter.
    pub fn set_query(&mut self, query: &str) -> bool {
        let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
        if self.query == query {
            return false;
        }
        self.words = query
            .split_whitespace()
            .map(|word| SearchWord {
                atom: Atom::new(
                    word,
                    CaseMatching::Ignore,
                    Normalization::Smart,
                    AtomKind::Fuzzy,
                    false,
                ),
                qualified_path: word.contains('/'),
            })
            .collect();
        self.query = query;
        self.scores.clear();
        true
    }

    pub fn is_empty(&self) -> bool {
        self.query.is_empty()
    }

    pub fn matches(&mut self, path: &Path) -> bool {
        self.score(path).is_some()
    }

    pub fn score(&mut self, path: &Path) -> Option<MatchScore> {
        if self.is_empty() {
            return Some(MatchScore::default());
        }
        if let Some(score) = self.scores.get(path) {
            return *score;
        }
        let score = self.compute_score(path);
        self.scores.insert(path.to_owned(), score);
        score
    }

    pub fn clear_cache(&mut self) {
        self.scores.clear();
    }

    fn compute_score(&mut self, path: &Path) -> Option<MatchScore> {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        let mut result = MatchScore::default();
        for word in &self.words {
            let filename = score_text(&word.atom, &name, &mut self.matcher, &mut self.buffer);
            let score = if let Some(score) = filename {
                result.filename_words += 1;
                result.filename_score = result.filename_score.saturating_add(score as u32);
                Some(score)
            } else if word.qualified_path {
                score_text(
                    &word.atom,
                    &path.to_string_lossy(),
                    &mut self.matcher,
                    &mut self.buffer,
                )
            } else {
                let mut best = None;
                if let Some(parent) = path.parent() {
                    for component in parent.components() {
                        if let Component::Normal(name) = component {
                            best = best.max(score_text(
                                &word.atom,
                                &name.to_string_lossy(),
                                &mut self.matcher,
                                &mut self.buffer,
                            ));
                        }
                    }
                }
                best
            }?;
            result.score = result.score.saturating_add(score as u32);
        }
        Some(result)
    }

    /// UTF-8 byte ranges covering matching graphemes, merged for safe rendering.
    /// Each matching word is highlighted even when other words match a folder.
    pub fn matching_ranges(&mut self, text: &str) -> Vec<Range<usize>> {
        let mut ranges = Vec::new();
        for word in &self.words {
            if word.qualified_path {
                append_ranges(
                    &word.atom,
                    text,
                    0,
                    &mut self.matcher,
                    &mut self.buffer,
                    &mut ranges,
                );
            } else {
                let mut offset = 0;
                for part in text.split('/') {
                    append_ranges(
                        &word.atom,
                        part,
                        offset,
                        &mut self.matcher,
                        &mut self.buffer,
                        &mut ranges,
                    );
                    offset += part.len() + 1;
                }
            }
        }
        ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            if let Some(previous) = merged.last_mut() {
                if range.start <= previous.end {
                    previous.end = previous.end.max(range.end);
                    continue;
                }
            }
            merged.push(range);
        }
        merged
    }
}

fn score_text(
    atom: &Atom,
    text: &str,
    matcher: &mut Matcher,
    buffer: &mut Vec<char>,
) -> Option<u16> {
    atom.score(Utf32Str::new(text, buffer), matcher)
}

fn append_ranges(
    atom: &Atom,
    text: &str,
    offset: usize,
    matcher: &mut Matcher,
    buffer: &mut Vec<char>,
    ranges: &mut Vec<Range<usize>>,
) {
    let mut indices = Vec::new();
    if atom
        .indices(Utf32Str::new(text, buffer), matcher, &mut indices)
        .is_none()
    {
        return;
    }
    indices.sort_unstable();
    for (index, (start, grapheme)) in text.grapheme_indices(true).enumerate() {
        if indices.binary_search(&(index as u32)).is_ok() {
            ranges.push(offset + start..offset + start + grapheme.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(query: &str, path: &str) -> bool {
        let mut search = SampleSearch::default();
        search.set_query(query);
        search.matches(Path::new(path))
    }

    #[test]
    fn empty_and_whitespace_queries_show_every_sample() {
        for query in ["", "  ", "\t\n", "\u{2003}"] {
            assert!(matches(query, "/library/Drums/909_Kick.wav"));
            assert!(matches(query, "/library/Synths/pad.flac"));
        }
    }

    #[test]
    fn finds_non_contiguous_characters_without_case_sensitivity() {
        assert!(matches("kck", "/library/Drums/909_Kick.wav"));
        assert!(matches("KCK", "/library/Drums/909_Kick.wav"));
        assert!(matches("kick", "/library/Drums/909_KICK.WAV"));
        assert!(!matches("kck", "/library/Drums/snare.wav"));
        assert!(!matches("kci", "/library/Drums/kick.wav"));
    }

    #[test]
    fn searches_parent_folders_and_format_as_well_as_filenames() {
        assert!(matches("drms", "/library/Drums/909_Kick.wav"));
        assert!(matches("flc", "/library/Synths/pad.flac"));
        assert!(!matches("drms", "/library/Synths/pad.flac"));
    }

    #[test]
    fn does_not_stitch_unrelated_directory_names_into_a_match() {
        assert!(!matches(
            "snare",
            "/home/gideon/test/audition/samples/Rustwave/Synth_01.wav"
        ));
        assert!(matches(
            "snare",
            "/home/gideon/test/audition/samples/Rustwave/Snare_01.wav"
        ));
    }

    #[test]
    fn every_word_must_match_but_word_order_is_not_significant() {
        let path = "/library/Drums/909_Kick.wav";
        assert!(matches("drms kck", path));
        assert!(matches("kck drms", path));
        assert!(matches("  KCK\t drms\u{2003}wav ", path));
        assert!(!matches("drms snr", path));
    }

    #[test]
    fn punctuation_is_literal_not_search_operator_syntax() {
        let path = "/library/!808/Kick^take$[1].wav";
        assert!(matches("!808", path));
        assert!(matches("^take$", path));
        assert!(matches("[1]", path));
        assert!(!matches("!808", "/library/909/Kick.wav"));
        assert!(!matches("^take$", "/library/808/Kick_take.wav"));
    }

    #[test]
    fn handles_unicode_names_and_unaccented_searches() {
        assert!(matches("cafe", "/library/Café/Écho.wav"));
        assert!(matches("ÉCH", "/library/Café/Écho.wav"));
        assert!(matches("鼓", "/library/太鼓/音.wav"));
        assert!(!matches("笛", "/library/太鼓/音.wav"));
    }

    #[test]
    fn filename_hits_rank_ahead_of_gapped_and_directory_only_matches() {
        let mut search = SampleSearch::default();
        search.set_query("snare");
        let exact = search
            .score(Path::new("/library/Drums/Snare_01.wav"))
            .unwrap();
        let gapped = search
            .score(Path::new("/library/Drums/s_n_a_r_e.wav"))
            .unwrap();
        let folder = search.score(Path::new("/library/Snares/kick.wav")).unwrap();
        assert!(exact > gapped);
        assert!(gapped > folder);
        assert_eq!(search.score(Path::new("/library/Drums/kick.wav")), None);
        search.set_query("kick");
        assert!(search.score(Path::new("/library/Drums/kick.wav")).is_some());
        assert_eq!(search.score(Path::new("/library/Drums/Snare_01.wav")), None);
    }

    #[test]
    fn explicitly_qualified_path_words_can_cross_folder_boundaries() {
        assert!(matches("drms/kck", "/library/Drums/Kick.wav"));
        assert!(!matches("drms/kck", "/library/Synths/Kick.wav"));
    }

    #[test]
    fn highlight_ranges_include_matching_words_and_merge_overlaps() {
        let mut search = SampleSearch::default();
        search.set_query("snare snr");
        assert_eq!(search.matching_ranges("Snare_01.wav"), vec![0..5]);
        search.set_query("kck drms");
        assert_eq!(search.matching_ranges("Kick.wav"), vec![0..1, 2..4]);
        assert!(search.matching_ranges("pad.wav").is_empty());
        search.set_query("snare");
        assert!(
            search
                .matching_ranges("/home/gideon/test/audition/samples/Rustwave")
                .is_empty()
        );
        search.set_query("");
        assert!(search.matching_ranges("Snare.wav").is_empty());
    }

    #[test]
    fn highlight_ranges_follow_utf8_and_combining_character_boundaries() {
        let mut search = SampleSearch::default();
        search.set_query("cafe");
        let text = "🎵 Café.wav";
        let ranges = search.matching_ranges(text);
        assert_eq!(
            ranges
                .iter()
                .map(|range| &text[range.clone()])
                .collect::<Vec<_>>(),
            vec!["Café"]
        );
        let text = "Cafe\u{301}.wav";
        let ranges = search.matching_ranges(text);
        assert_eq!(ranges, vec![0..6]);
        assert_eq!(&text[ranges[0].clone()], "Cafe\u{301}");
    }

    #[test]
    fn query_updates_and_clear_do_not_leak_previous_matches() {
        let mut search = SampleSearch::default();
        let kick = Path::new("/library/Drums/kick.wav");
        let pad = Path::new("/library/Synths/pad.wav");
        assert!(!search.set_query(" "));
        assert!(search.set_query("kck"));
        assert!(!search.set_query(" kck\t"));
        assert!(search.matches(kick));
        assert!(!search.matches(pad));
        assert!(search.set_query("pd"));
        assert!(search.matches(pad));
        assert!(!search.matches(kick));
        assert!(search.set_query(""));
        assert!(search.is_empty());
        assert!(search.matches(kick));
        assert!(search.matches(pad));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_paths_do_not_crash_matching() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        use std::path::PathBuf;

        let path = PathBuf::from(OsString::from_vec(b"/library/\xff/kick.wav".to_vec()));
        let mut search = SampleSearch::default();
        search.set_query("kck");
        assert!(search.matches(&path));
    }
}
