use crate::facts::Place;

const WORD_START: i64 = 8;
const RUN: i64 = 4;

fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn fold_into(s: &str, match_case: bool, out: &mut String) {
    out.clear();
    out.extend(s.chars().map(|c| if match_case { c } else { fold(c) }));
}

pub struct Query {
    text: String,
    match_case: bool,
    whole_word: bool,
}

impl Query {
    pub fn new(text: &str, match_case: bool, whole_word: bool) -> Self {
        let mut folded = String::new();
        fold_into(text, match_case, &mut folded);
        Self {
            text: folded,
            match_case,
            whole_word,
        }
    }

    pub fn places(&self, text: &str) -> Vec<Place> {
        let mut places = Vec::new();
        let Some(first) = self.text.chars().next() else {
            return places;
        };
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        // `\cite` begins with no letter, so one straight before it doesn't make it part of a longer word.
        let edge = |c| self.whole_word && word(c);
        let (starts, ends) = (edge(Some(first)), edge(self.text.chars().next_back()));
        let mut folded = String::new();
        for (line, source) in (1..).zip(text.split('\n')) {
            fold_into(source, self.match_case, &mut folded);
            let (mut columns, mut from) = (Vec::new(), 0);
            while let Some(at) = folded[from..].find(&self.text) {
                let (start, end) = (from + at, from + at + self.text.len());
                if starts && word(folded[..start].chars().next_back())
                    || ends && word(folded[end..].chars().next())
                {
                    from = start + first.len_utf8();
                    continue;
                }
                if columns.is_empty() {
                    columns = self.columns(source);
                }
                places.push(Place {
                    line,
                    column: columns[start],
                    length: columns[end] - columns[start],
                });
                from = end;
            }
        }
        places
    }

    /// The UTF-16 column each byte of a line's folded text comes from, and that of the line's end.
    fn columns(&self, line: &str) -> Vec<u32> {
        let (mut columns, mut units) = (Vec::with_capacity(line.len() + 1), 0);
        for c in line.chars() {
            let folded = if self.match_case { c } else { fold(c) };
            columns.extend(std::iter::repeat_n(units, folded.len_utf8()));
            units += c.len_utf16() as u32;
        }
        columns.push(units);
        columns
    }
}

pub fn score(query: &str, text: &str) -> Option<i64> {
    // A text scores only if the query is a subsequence of it, which is quicker to rule out first.
    let mut wanted = query.chars().map(fold).peekable();
    for c in text.chars() {
        wanted.next_if_eq(&fold(c));
    }
    if wanted.peek().is_some() {
        return None;
    }
    let text: Vec<char> = text.chars().collect();
    let word_start = |at: usize| {
        at == 0
            || "/-_:. ".contains(text[at - 1])
            || text[at - 1].is_lowercase() && text[at].is_uppercase()
    };
    let mut best: Vec<Option<i64>> = Vec::new();
    for (i, wanted) in query.chars().map(fold).enumerate() {
        let mut earlier = None;
        let mut next = vec![None; text.len()];
        for (at, &c) in text.iter().enumerate() {
            if fold(c) == wanted {
                let bonus = if word_start(at) { WORD_START } else { 0 };
                let before = match i {
                    0 => Some(0),
                    _ => {
                        let run = at.checked_sub(1).and_then(|k| best[k]).map(|s| s + RUN);
                        run.max(earlier)
                    }
                };
                next[at] = before.map(|score| score + bonus);
            }
            if i > 0 {
                earlier = earlier.max(best[at]);
            }
        }
        best = next;
    }
    best.into_iter().flatten().max()
}
